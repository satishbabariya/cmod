//! The modules the open project can import: its own, and those its
//! dependencies' sources declare.
//!
//! A dependency's modules are named by its sources, not by its key in
//! `cmod.toml`: `github.com/cmod-ecosystem/maths` provides `sm.vec`. The
//! index reads them from where a build finds the package: a path
//! dependency's directory, `vendor/` or `build/deps/`. It fetches nothing.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cmod_build::runner;
use cmod_core::cfg::CfgContext;
use cmod_core::config::{find_dep_on_disk, Config};
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::{Dependency, Manifest};
use cmod_core::types::{check_dependency_name, ModuleUnitKind, ToolchainSpec};
use cmod_resolver::resolver::path_dependency_dir;
use cmod_workspace::workspace::{enclosing_workspace, WorkspaceManager};

/// How old a scan may be before a completion, or an import the index does
/// not know, makes it scan again: a build started elsewhere may have
/// fetched a dependency since.
const MAX_AGE: Duration = Duration::from_secs(2);

/// Scanning takes at most about one part in this many of the time: a scan
/// that took long is kept longer than [`MAX_AGE`].
const SCAN_SHARE: u32 = 20;

/// Information about a known module.
#[derive(Debug, Clone)]
pub struct ModuleInfo {
    /// Module name.
    pub name: String,
    /// Module description.
    pub description: Option<String>,
    /// Whether the open package, or a member of the open workspace,
    /// declares it.
    pub is_local: bool,
    /// Whether completion offers it: a local module, or one of a dependency
    /// the project declares itself. A dependency's own dependencies can be
    /// imported too, but are not offered.
    pub offered: bool,
    /// Its partitions.
    pub partitions: Vec<String>,
    /// Root file path for go-to-definition.
    pub root_path: Option<PathBuf>,
    /// Version of the package that declares it.
    pub version: Option<String>,
    /// Repository URL.
    pub repository: Option<String>,
}

/// What the index knows about an imported name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// A package the project uses declares it.
    Found,
    /// Every package the project uses was read, and none declares it.
    Missing,
    /// Not found, but a dependency is not on disk yet, or a manifest could
    /// not be read: it may be there.
    Undecided,
}

/// The modules of the open project, scanned from disk and kept until they
/// may have changed.
#[derive(Debug, Default)]
pub struct ModuleIndex {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    root: Option<PathBuf>,
    scan: Scan,
    /// When the scan ended and how long it took; `None` when it must run
    /// again before it is used.
    scanned: Option<(Instant, Duration)>,
}

/// What one scan found.
#[derive(Debug, Default)]
struct Scan {
    modules: Vec<ModuleInfo>,
    /// Whether every package the project uses could be read.
    complete: bool,
}

impl ModuleIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the project root: the directory the editor opened.
    pub fn set_root(&self, root: PathBuf) {
        let mut state = self.lock();
        state.root = Some(root);
        state.scanned = None;
    }

    /// The project root, when one is set.
    pub fn root(&self) -> Option<PathBuf> {
        self.lock().root.clone()
    }

    /// Scan again before the index is next used: a file was saved.
    pub fn invalidate(&self) {
        self.lock().scanned = None;
    }

    /// What the index knows about module `name`, or `name:partition`.
    pub fn lookup(&self, name: &str) -> Lookup {
        let mut state = self.fresh();
        let found = state.scan.lookup(name);
        if found != Lookup::Found && state.is_old() {
            state.rescan();
            return state.scan.lookup(name);
        }
        found
    }

    /// The module `name`.
    pub fn find(&self, name: &str) -> Option<ModuleInfo> {
        self.fresh().scan.find(name).cloned()
    }

    /// The modules completion offers.
    pub fn offered(&self) -> Vec<ModuleInfo> {
        let mut state = self.fresh();
        if state.is_old() {
            state.rescan();
        }
        let offered = state.scan.modules.iter().filter(|m| m.offered);
        offered.cloned().collect()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state, scanned at least once since the root or a file changed.
    fn fresh(&self) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        if state.scanned.is_none() {
            state.rescan();
        }
        state
    }
}

impl State {
    fn is_old(&self) -> bool {
        match self.scanned {
            Some((at, took)) => at.elapsed() > MAX_AGE.max(took * SCAN_SHARE),
            None => true,
        }
    }

    fn rescan(&mut self) {
        let start = Instant::now();
        self.scan = self.root.as_deref().map(Scan::run).unwrap_or_default();
        self.scanned = Some((Instant::now(), start.elapsed()));
    }
}

/// A package the scan has yet to read.
struct Package {
    dir: PathBuf,
    manifest: Manifest,
    /// The checkout it is in, for a git package: its path dependencies must
    /// stay inside it.
    checkout: Option<PathBuf>,
    /// Its name as a dependency; `None` for the project's own packages.
    dependency: Option<String>,
    offered: bool,
}

impl Scan {
    fn find(&self, name: &str) -> Option<&ModuleInfo> {
        self.modules.iter().find(|m| m.name == name)
    }

    fn lookup(&self, name: &str) -> Lookup {
        let found = match name.split_once(':') {
            Some((module, partition)) => self
                .find(module)
                .is_some_and(|m| m.partitions.iter().any(|p| p == partition)),
            None => self.find(name).is_some(),
        };
        match (found, self.complete) {
            (true, _) => Lookup::Found,
            (false, true) => Lookup::Missing,
            (false, false) => Lookup::Undecided,
        }
    }

    /// Read the modules of the project in `root`: the package, or the
    /// workspace's root and every member, and of every package they use.
    fn run(root: &Path) -> Self {
        let mut scan = Scan {
            modules: Vec::new(),
            complete: true,
        };
        let Some((config, roots)) = project(root) else {
            scan.complete = false;
            return scan;
        };
        let lockfile = Lockfile::load(&config.lockfile_path).ok();
        let host = CfgContext::platform(&ToolchainSpec::host_target());

        let mut seen: HashSet<PathBuf> = roots.iter().map(|(_, dir)| canonical(dir)).collect();
        // Breadth first: what the project declares itself comes before what
        // its dependencies use.
        let mut queue: VecDeque<Package> = roots
            .into_iter()
            .map(|(manifest, dir)| Package {
                dir,
                manifest,
                checkout: None,
                dependency: None,
                offered: true,
            })
            .collect();

        while let Some(package) = queue.pop_front() {
            scan.add_package(&package, lockfile.as_ref());

            let is_root = package.dependency.is_none();
            let used = package.manifest.dependencies_for(&host);
            let mut declared = package.manifest.all_dependencies();
            if is_root {
                // A dependency's own tests are not built
                declared.extend(package.manifest.dev_dependencies.clone());
            }
            for (name, dep) in &declared {
                let dir = dependency_dir(&config, &package, name, dep);
                let read = dir
                    .as_ref()
                    .and_then(|dir| Manifest::load(&dir.join("cmod.toml")).ok());
                let (Some(dir), Some(manifest)) = (dir, read) else {
                    // Another platform's dependency is never fetched, nor is
                    // an optional one that is off: nothing is missing.
                    let other_platform = !used.contains_key(name)
                        && !package.manifest.dev_dependencies.contains_key(name);
                    let off = matches!(dep, Dependency::Detailed(d) if d.optional)
                        && lockfile
                            .as_ref()
                            .is_some_and(|lock| lock.find_package(name).is_none());
                    if !other_platform && !off {
                        scan.complete = false;
                    }
                    continue;
                };
                if !seen.insert(canonical(&dir)) {
                    continue;
                }
                let checkout = match dep.path() {
                    Some(_) => package.checkout.clone(),
                    None => Some(dir.clone()),
                };
                queue.push_back(Package {
                    dir,
                    manifest,
                    checkout,
                    dependency: Some(name.clone()),
                    offered: is_root,
                });
            }
        }
        scan
    }

    /// Add the modules `package` declares.
    fn add_package(&mut self, package: &Package, lockfile: Option<&Lockfile>) {
        let Package { dir, manifest, .. } = package;
        let locked = package
            .dependency
            .as_deref()
            .and_then(|name| lockfile?.find_package(name));
        let description = match &package.dependency {
            Some(name) => Some(format!("from {name}")),
            None => manifest.package.description.clone(),
        };
        let info = |name: String, description: Option<String>, root_path: PathBuf| ModuleInfo {
            name,
            description,
            is_local: package.dependency.is_none(),
            offered: package.offered,
            partitions: Vec::new(),
            root_path: Some(root_path),
            version: Some(match locked {
                Some(locked) => locked.version.clone(),
                None => manifest.package.version.clone(),
            }),
            repository: locked.and_then(|locked| locked.repo.clone()),
        };

        let first = self.modules.len();
        // The project's own module, as its manifest names it: known before
        // its file is written.
        if let (Some(module), None) = (&manifest.module, &package.dependency) {
            if self.find(&module.name).is_none() {
                let root_path = dir.join(&module.root);
                self.modules
                    .push(info(module.name.clone(), description.clone(), root_path));
            }
        }

        // Every platform's and feature's files: which of them a build
        // compiles depends on its flags.
        let Ok(sources) = runner::discover_all_sources(dir, manifest) else {
            self.complete = false;
            return;
        };
        let mut partitions = Vec::new();
        for source in sources {
            let Some(name) = declared_module(&source) else {
                continue;
            };
            if let Some((module, partition)) = name.split_once(':') {
                partitions.push((module.trim().to_string(), partition.trim().to_string()));
            } else if self.find(&name).is_none() {
                let description = package.dependency.as_ref().and(description.clone());
                self.modules.push(info(name, description, source));
            }
        }
        for (module, partition) in partitions {
            let declared = self.modules[first..].iter_mut().find(|m| m.name == module);
            if let Some(module) = declared {
                if !module.partitions.contains(&partition) {
                    module.partitions.push(partition);
                }
            }
        }
    }
}

/// The module interface or partition `source` declares; `None` for a file
/// that only implements a module.
fn declared_module(source: &Path) -> Option<String> {
    let content = String::from_utf8_lossy(&std::fs::read(source).ok()?).into_owned();
    let name = module_name(&content)?;
    let implements = !name.contains(':')
        && runner::classify_source(source)
            .is_ok_and(|kind| kind == ModuleUnitKind::ImplementationUnit);
    (!implements).then_some(name)
}

/// The module, or `module:partition`, that `content` declares or
/// implements.
pub fn module_name(content: &str) -> Option<String> {
    let declared = runner::extract_module_name_from_content(content).ok()??;
    // `export module foo; // about foo` declares foo
    let name = declared.split(';').next().unwrap_or_default().trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The project in `root`: its configuration, with a workspace member using
/// its workspace's lockfile and checkouts as every `cmod` command does
/// (#275), and its packages, each with its directory. `None` when a
/// manifest cannot be read.
fn project(root: &Path) -> Option<(Config, Vec<(Manifest, PathBuf)>)> {
    let mut config = Config::load_package(root).ok()?;
    let own = (config.manifest.clone(), root.to_path_buf());
    if config.manifest.is_workspace() {
        let members = WorkspaceManager::load(root).ok()?.members;
        let members = members
            .into_iter()
            .filter(|m| m.path != root)
            .map(|m| (m.manifest, m.path));
        return Some((config, std::iter::once(own).chain(members).collect()));
    }
    let Some(workspace) = enclosing_workspace(&config).ok()? else {
        return Some((config, vec![own]));
    };
    // The workspace's view of the member has its `workspace = true`
    // dependencies filled in
    let dir = canonical(root);
    let member = WorkspaceManager::load(&workspace.root)
        .ok()?
        .members
        .into_iter()
        .find(|m| canonical(&m.path) == dir)
        .map(|m| (m.manifest, root.to_path_buf()));
    config.join_workspace(workspace.root);
    Some((config, vec![member.unwrap_or(own)]))
}

/// Where the dependency `name` that `package` declares is on disk, if it is.
fn dependency_dir(
    config: &Config,
    package: &Package,
    name: &str,
    dep: &Dependency,
) -> Option<PathBuf> {
    check_dependency_name(name).ok()?;
    if let Some(path) = dep.path() {
        return path_dependency_dir(package.checkout.as_deref(), &package.dir, name, path).ok();
    }
    find_dep_on_disk(&config.vendor_dir(), &config.deps_dir(), name).or_else(|| {
        // A path dependency with its own lockfile keeps its own checkouts
        let (vendor, deps) = (package.dir.join("vendor"), package.dir.join("build/deps"));
        find_dep_on_disk(&vendor, &deps, name)
    })
}

fn canonical(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, files: &[(&str, &str)]) {
        for (path, content) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    /// The `cmod.toml` of package `name` with `rest` after its `[package]`.
    fn manifest(name: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{rest}")
    }

    fn index(root: &Path) -> ModuleIndex {
        let index = ModuleIndex::new();
        index.set_root(root.to_path_buf());
        index
    }

    fn offered(index: &ModuleIndex) -> Vec<String> {
        index.offered().into_iter().map(|m| m.name).collect()
    }

    fn lock(version: &str) -> String {
        format!(
            "version = 1\n\n[[package]]\nname = \"fmt\"\nversion = \"{version}\"\n\
             source = \"git\"\nrepo = \"https://github.com/fmtlib/fmt\"\n\
             commit = \"0123456789abcdef0123456789abcdef01234567\"\n"
        )
    }

    const FMT: &str =
        "[dependencies]\nfmt = { git = \"https://github.com/fmtlib/fmt\", version = \"^11\" }\n";

    /// Opened in a workspace member, a dependency's modules come from the
    /// workspace's checkouts, with the version and repository its
    /// `cmod.lock` has, not those of a lockfile left in the member by an
    /// earlier cmod (#275).
    #[test]
    fn test_member_dependencies_come_from_the_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            &[
                (
                    "cmod.toml",
                    &manifest("ws", "[workspace]\nmembers = [\"app\", \"lib\"]\n"),
                ),
                ("cmod.lock", &lock("11.0.2")),
                ("build/deps/fmt/cmod.toml", &manifest("fmt", "")),
                ("build/deps/fmt/src/fmt.cppm", "export module fmt.core;\n"),
                ("app/cmod.toml", &manifest("app", FMT)),
                ("app/cmod.lock", &lock("9.1.0")),
                ("lib/cmod.toml", &manifest("lib", "")),
                ("lib/src/lib.cppm", "export module lib;\n"),
            ],
        );

        let app = index(&root.join("app"));
        let fmt = app.find("fmt.core").expect("fmt.core is known");
        assert_eq!(fmt.version.as_deref(), Some("11.0.2"));
        assert_eq!(
            fmt.repository.as_deref(),
            Some("https://github.com/fmtlib/fmt")
        );
        assert!(!fmt.is_local);
        assert_eq!(app.lookup("fmt"), Lookup::Missing, "a key is not a module");
        assert_eq!(app.lookup("lib"), Lookup::Missing, "app does not use lib");

        // Opened at the root, every member's modules are the project's
        let ws = index(root);
        assert_eq!(offered(&ws), ["lib", "fmt.core"]);
        assert!(ws.find("lib").unwrap().is_local);

        // A package outside a workspace keeps its own lockfile
        std::fs::remove_file(root.join("cmod.toml")).unwrap();
        std::fs::rename(root.join("build"), root.join("app/build")).unwrap();
        let alone = index(&root.join("app"));
        let fmt = alone.find("fmt.core").unwrap();
        assert_eq!(fmt.version.as_deref(), Some("9.1.0"));
    }

    /// A dependency's own dependencies can be imported, but are not
    /// offered; what it cannot be read for leaves every answer open.
    #[test]
    fn test_dependencies_of_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            &[
                (
                    "app/cmod.toml",
                    &manifest("app", "[dependencies]\nmid = { path = \"../mid\" }\n"),
                ),
                (
                    "mid/cmod.toml",
                    &manifest("mid", "[dependencies]\nleaf = { path = \"../leaf\" }\n"),
                ),
                ("mid/src/mid.cppm", "export module mid;\n"),
                ("leaf/cmod.toml", &manifest("leaf", "")),
                ("leaf/src/leaf.cppm", "export module leaf;\n"),
            ],
        );
        let app = index(&root.join("app"));
        assert_eq!(offered(&app), ["mid"]);
        assert_eq!(app.lookup("leaf"), Lookup::Found);
        assert_eq!(app.lookup("other"), Lookup::Missing);

        std::fs::remove_dir_all(root.join("leaf")).unwrap();
        app.invalidate();
        assert_eq!(app.lookup("leaf"), Lookup::Undecided);
        assert_eq!(app.lookup("mid"), Lookup::Found);
    }

    /// A dependency that a build here never fetches leaves nothing open:
    /// another platform's, or an optional one that is off.
    #[test]
    fn test_dependencies_not_used_here_are_not_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let unused = "[dependencies]\nopt = { git = \"https://github.com/acme/opt\", version = \
                      \"^1\", optional = true }\n\n[target.'cfg(target_os = \"none\")'.dependencies]\n\
                      far = { git = \"https://github.com/acme/far\", version = \"^1\" }\n";
        write(
            root,
            &[
                ("cmod.toml", &manifest("app", unused)),
                ("cmod.lock", "version = 1\n"),
            ],
        );
        assert_eq!(index(root).lookup("other"), Lookup::Missing);

        // Before anything is resolved, the optional one may be on
        std::fs::remove_file(root.join("cmod.lock")).unwrap();
        assert_eq!(index(root).lookup("other"), Lookup::Undecided);
    }

    /// Without a readable `cmod.toml` nothing is said about an import.
    #[test]
    fn test_no_manifest_is_undecided() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(index(tmp.path()).lookup("any"), Lookup::Undecided);
        assert_eq!(ModuleIndex::new().lookup("any"), Lookup::Undecided);
    }

    /// A file that implements a module does not declare it, a comment after
    /// a declaration is not part of its name, and a partition is found
    /// whichever file comes first.
    #[test]
    fn test_declared_modules() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            &[
                ("cmod.toml", &manifest("app", "")),
                ("src/a_part.cppm", "export module calc:part;\n"),
                ("src/b_impl.cpp", "module calc;\n"),
                ("src/calc.cppm", "export module calc; // the API\n"),
                ("src/orphan.cpp", "module orphan;\n"),
            ],
        );
        let app = index(root);
        let calc = app.find("calc").unwrap();
        assert_eq!(calc.root_path, Some(root.join("src/calc.cppm")));
        assert_eq!(calc.partitions, ["part"]);
        assert_eq!(app.lookup("calc:part"), Lookup::Found);
        assert_eq!(app.lookup("calc:other"), Lookup::Missing);
        assert_eq!(app.lookup("orphan"), Lookup::Missing);
    }

    /// A miss scans again once the last scan is old, so a dependency a
    /// build in a terminal fetched is found without saving a file.
    #[test]
    fn test_a_miss_scans_again() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, &[("cmod.toml", &manifest("app", FMT))]);
        let app = index(root);
        assert_eq!(app.lookup("fmt.core"), Lookup::Undecided);
        write(
            root,
            &[
                ("build/deps/fmt/cmod.toml", &manifest("fmt", "")),
                ("build/deps/fmt/src/fmt.cppm", "export module fmt.core;\n"),
            ],
        );
        let old = Instant::now().checked_sub(MAX_AGE * 2).unwrap();
        app.lock().scanned = Some((old, Duration::ZERO));
        assert_eq!(app.lookup("fmt.core"), Lookup::Found);
    }
}
