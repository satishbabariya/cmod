//! `cmod emit-cmake`: a CMakeLists.txt that builds the package with CMake.
//!
//! One target per package: the package itself (or every member of a
//! workspace), its path dependencies and its fetched git dependencies.
//! Module interfaces and partitions go in a `CXX_MODULES` file set, which
//! CMake 3.28+ scans and orders; targets link the targets of the
//! dependencies their manifests declare, which also gives them those
//! dependencies' modules and include directories.
//!
//! Git dependencies get targets only as the native build admits them: named
//! in the lockfile and checked out at the locked commit, under the same
//! `[security] signature_policy`.
//!
//! `[[generate]]` tool steps (ADR 0006 section 10) become
//! `add_custom_command`s, and the tools they run executables, with LLVM's
//! `LLVM_TABLEGEN` pattern: a `<TOOL>_EXECUTABLE` cache variable names a
//! tool built for the host, which a cross build needs. A fetched package's
//! tools and steps are exported only with the root's consent, as the build
//! runs them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmod_build::runner;
use cmod_core::cfg::CfgContext;
use cmod_core::config::Config;
use cmod_core::configure::ConfigValue;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::{Manifest, ToolStep};
use cmod_core::shell::Shell;
use cmod_core::types::{BuildType, ModuleUnitKind};
use cmod_workspace::WorkspaceManager;

use super::common::{
    check_vendored, detect_include_dirs, locked_checkout_on_disk, BuildPackages, FeaturePlan,
};
use super::host::HostBuilds;

/// Run `cmod emit-cmake`.
pub fn run(shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = super::common::load_config(&cwd, shell)?;

    let roots: Vec<PathBuf> = if config.manifest.is_workspace() {
        WorkspaceManager::load(&config.root)?
            .members
            .iter()
            .map(|m| m.path.clone())
            .collect()
    } else {
        vec![config.root.clone()]
    };

    // Without a lockfile, no git dependency can be admitted.
    let lockfile = if config.lockfile_path.exists() {
        let lockfile = Lockfile::load(&config.lockfile_path)?;
        super::build::enforce_signature_policy(&config, &lockfile, shell)?;
        Some(lockfile)
    } else {
        None
    };

    let mut graph = PackageGraph::new(&config, lockfile.as_ref())?;
    for root in &roots {
        graph.add(root, Reach::Top, shell)?;
    }

    let content = graph.render(&config);
    let cmake_path = config.root.join("CMakeLists.txt");
    std::fs::write(&cmake_path, &content)?;

    shell.status("Generated", format!("{}", cmake_path.display()));
    shell.verbose("Targets", format!("{} target(s)", graph.packages.len()));
    Ok(())
}

/// One CMake target.
struct Package {
    /// Target name: the package name, made unique and valid.
    target: String,
    dir: PathBuf,
    kind: TargetKind,
    /// Module interfaces and partitions.
    module_units: Vec<PathBuf>,
    /// Implementation units and plain translation units.
    sources: Vec<PathBuf>,
    /// Assembly sources (ADR 0005): `.S`, `.s` and `.asm`.
    assembly: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    extra_flags: Vec<String>,
    /// System libraries and Apple frameworks it and its dependents link
    /// (ADR 0007).
    system_libs: Vec<String>,
    frameworks: Vec<String>,
    /// Definitions and flags it and its dependents compile with (ADR 0008).
    public_defines: Vec<String>,
    public_flags: Vec<String>,
    /// Directories of the packages it depends on.
    deps: Vec<PathBuf>,
    /// Its `[[generate]]` headers, for CMake's `configure_file`.
    generated: Vec<GeneratedHeader>,
    /// Its `[[generate]]` tool steps, for `add_custom_command`.
    steps: Vec<CmakeStep>,
    /// Whether it is a `type = "binary"` package.
    binary: bool,
    /// Whether a step runs it: an executable, whatever reaches it, with a
    /// `<TOOL>_EXECUTABLE` cache variable.
    tool: bool,
    /// Whether only tools' host closures reach it (ADR 0006 section 5):
    /// it is left out of `all`, so a cross build that runs a host tool
    /// from `<TOOL>_EXECUTABLE` never compiles it for the target.
    host_only: bool,
}

/// One `[[generate]]` tool step (ADR 0006) as CMake runs it.
struct CmakeStep {
    /// Its place among the package's `[[generate]]` entries, from 0.
    index: usize,
    step: ToolStep,
    /// Its outputs, normalised, under the generated include directory.
    outputs: Vec<String>,
    /// The directory of the tool's package.
    tool_dir: PathBuf,
    /// The roots `{dep:<name>}` names.
    deps: BTreeMap<String, PathBuf>,
}

/// How the export reaches a package.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// A package or workspace member being exported: it keeps its own
    /// build type.
    Top,
    /// A `[dependencies]` edge: linked in, so a library. `host` when a
    /// tool's host closure reaches it.
    Dependency { host: bool },
    /// A build-dependency a step runs (ADR 0006): an executable.
    Tool,
}

impl Reach {
    /// Whether the package runs at build time: a tool, or in a tool's host
    /// closure.
    fn on_host(self) -> bool {
        matches!(self, Reach::Tool | Reach::Dependency { host: true })
    }
}

/// One `[[generate]]` entry as CMake configures it: the template, the
/// output under the target's generated include directory, and the values
/// of the variables the template uses, from the export's context.
struct GeneratedHeader {
    template: PathBuf,
    output: String,
    values: BTreeMap<String, ConfigValue>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Executable,
    Static,
    Shared,
    /// Headers only: nothing to compile.
    Interface,
}

/// Every package reachable from the roots, keyed by directory, in an order
/// where dependencies come first.
struct PackageGraph<'a> {
    root: &'a Config,
    /// The context every package's `[target.*]` blocks are evaluated in: a
    /// debug build of the root with its default features, for the triple
    /// `cmod build` compiles for (`build_triple`: `--target`, else
    /// `[toolchain] target`, else the host), with each package's own
    /// features from `features`. The dependencies are picked in it as the
    /// build picks them.
    cfg: CfgContext,
    /// The features of every package reached from the root, as `cmod build`
    /// works them out in `cfg`: what its consumers ask for, and its
    /// defaults.
    features: FeaturePlan,
    lockfile: Option<&'a Lockfile>,
    /// The packages the build runs at build time, and the root's consent
    /// to the fetched ones (ADR 0006 section 9): a step or tool is
    /// exported only where the build would run it.
    host: Arc<HostBuilds>,
    packages: Vec<Package>,
    index: HashMap<PathBuf, usize>,
    taken: HashMap<String, usize>,
}

impl<'a> PackageGraph<'a> {
    /// The export of `root`. Its git dependencies are read only at their
    /// locked commits, as the targets are made from them; when a fetched
    /// package would run code at build time without the root's consent,
    /// this fails with the build's consent error.
    fn new(root: &'a Config, lockfile: Option<&'a Lockfile>) -> Result<Self, CmodError> {
        let cfg = super::build::build_cfg_context(root, &[], false);
        let (vendor_dir, deps_dir) = (root.vendor_dir(), root.deps_dir());
        let mut checkout =
            |pkg: &cmod_core::lockfile::LockedPackage| -> Result<Option<PathBuf>, CmodError> {
                Ok(locked_checkout_on_disk(pkg, &vendor_dir, &deps_dir))
            };
        let mut packages = BuildPackages::new(root, &cfg, lockfile, &mut checkout)?;
        let found = super::host::find_build_time(root, &cfg, &packages, lockfile)?;
        let policy = cmod_security::policy::BuildToolsPolicy::from_manifest(
            root.manifest.security.as_ref(),
        )?;
        super::host::check_consent(&found, &policy, lockfile)?;
        packages.add_checkouts(
            super::host::checkouts_to_find(&found, lockfile),
            &mut checkout,
        )?;
        let packages = Arc::new(packages);
        let host = HostBuilds::new(root, &cfg, packages.clone(), lockfile)?;
        host.check_consent()?;
        let features = FeaturePlan::new(root, &cfg, &packages)?;
        Ok(PackageGraph {
            root,
            cfg,
            features,
            lockfile,
            host: Arc::new(host),
            packages: Vec::new(),
            index: HashMap::new(),
            taken: HashMap::new(),
        })
    }

    /// Add the package in `dir` and, first, everything it depends on, and
    /// the tools its steps run. `reach` says how the export reaches it: a
    /// package being exported keeps its own build type; dependencies are
    /// linked in, so they are libraries; tools are executables.
    fn add(&mut self, dir: &Path, reach: Reach, shell: &Shell) -> Result<(), CmodError> {
        let dir = real_path(dir);
        match self.index.get(&dir) {
            Some(&usize::MAX) => {
                return Err(CmodError::CircularDependency {
                    cycle: format!("{} (path dependencies)", dir.display()),
                })
            }
            Some(&slot) => {
                if reach.on_host() {
                    if let Ok(config) = Config::load_package(&dir) {
                        self.host
                            .check_may_run(&config.manifest.package.name, &dir, true)?;
                    }
                }
                if reach == Reach::Tool {
                    self.make_tool(slot)?;
                }
                if !reach.on_host() {
                    self.mark_target_side(slot);
                }
                return Ok(());
            }
            None => {}
        }
        // Reserve the slot so a dependency cycle stops here.
        self.index.insert(dir.clone(), usize::MAX);

        // Without its own manifest, `Config::load` would find an enclosing
        // one: such a directory provides headers only.
        let config = if dir.join("cmod.toml").is_file() {
            Some(Config::load(&dir)?)
        } else {
            None
        };

        // Code that runs at build time is exported only where the build
        // would run it: a local package, or a fetched one the root
        // consents to (ADR 0006 section 9).
        if let Some(ref config) = config {
            let name = &config.manifest.package.name;
            if reach.on_host() {
                self.host.check_may_run(name, &dir, true)?;
            }
            // A step in any block counts, matching or not (ADR 0006,
            // Amendment 1, section 3).
            if !config.manifest.all_tool_steps().is_empty() {
                self.host.check_may_run(name, &dir, false)?;
            }
        }

        let mut deps = Vec::new();
        if let Some(ref config) = config {
            // The dependencies of the context's target, as `cmod build`
            // picks them: `[dependencies]` and the matching target blocks.
            let used = config.manifest.dependencies_for(&self.cfg);
            for (name, dep) in &used {
                let dep_dir = match dep.path() {
                    Some(path) => Some(dir.join(path)),
                    None => self.admitted_checkout(name, shell),
                };
                if let Some(dep_dir) = dep_dir {
                    let host = reach.on_host();
                    self.add(&dep_dir, Reach::Dependency { host }, shell)?;
                    deps.push(real_path(&dep_dir));
                }
            }
        }
        let steps = match config.as_ref() {
            Some(config) => self.tool_steps(config, &dir, shell)?,
            None => Vec::new(),
        };

        if let Some(config) = config
            .as_ref()
            .filter(|c| c.manifest.has_target_build_blocks())
        {
            shell.warn(format!(
                "{}: [target.*.build] blocks are written as they apply to this host's \
                 debug build ({}); CMake gets no conditions for them",
                config.manifest.package.name,
                self.cfg.triple()
            ));
        }
        if let Some(config) = config
            .as_ref()
            .filter(|c| c.manifest.has_target_generate_blocks())
        {
            shell.warn(format!(
                "{}: [[target.*.generate]] blocks are written as they apply to this host's \
                 debug build ({}); CMake gets no conditions for them",
                config.manifest.package.name,
                self.cfg.triple()
            ));
        }
        if let Some(config) = config.as_ref().filter(|c| {
            c.manifest.has_generate() && c.manifest.target.values().any(|t| t.configure.is_some())
        }) {
            shell.warn(format!(
                "{}: [[generate]] headers are configured with the [configure] values of this \
                 host's debug build ({}); CMake gets no conditions for the \
                 [target.*.configure] blocks",
                config.manifest.package.name,
                self.cfg.triple()
            ));
        }
        let package = self.describe(&dir, config.as_ref(), reach, deps, steps)?;
        let slot = self.packages.len();
        self.packages.push(package);
        self.index.insert(dir, slot);
        Ok(())
    }

    /// The package in `slot`, already added from a tool's host closure, is
    /// also reached from the target side: it and everything it links are
    /// built for the target too.
    fn mark_target_side(&mut self, slot: usize) {
        let mut pending = vec![slot];
        while let Some(slot) = pending.pop() {
            let package = &mut self.packages[slot];
            if !package.host_only {
                continue;
            }
            package.host_only = false;
            for dep in &package.deps {
                if let Some(&dep_slot) = self.index.get(dep) {
                    if dep_slot != usize::MAX {
                        pending.push(dep_slot);
                    }
                }
            }
        }
    }

    /// The package in `slot`, already added, is also a tool: an executable,
    /// which it must be able to be.
    fn make_tool(&mut self, slot: usize) -> Result<(), CmodError> {
        let package = &mut self.packages[slot];
        if !package.binary {
            return Err(not_a_binary(&package.dir));
        }
        if package.kind == TargetKind::Static {
            package.kind = TargetKind::Executable;
        }
        package.tool = true;
        Ok(())
    }

    /// The `[[generate]]` tool steps of the package `config` (in `dir`),
    /// with the tools they run added to the export as executables
    /// (ADR 0006 section 10). A git build-dependency must be checked out at
    /// its locked commit, as the build would leave it.
    fn tool_steps(
        &mut self,
        config: &Config,
        dir: &Path,
        shell: &Shell,
    ) -> Result<Vec<CmakeStep>, CmodError> {
        let manifest = &config.manifest.with_effective_generate(&self.cfg)?;
        let steps: Vec<(usize, ToolStep)> =
            manifest.tool_steps().map(|(i, s)| (i, s.clone())).collect();
        if steps.is_empty() {
            return Ok(Vec::new());
        }
        let mut tools: BTreeMap<String, PathBuf> = BTreeMap::new();
        for (_, step) in &steps {
            if tools.contains_key(&step.tool) {
                continue;
            }
            let tool_dir = self
                .host
                .tool_dir(manifest, dir, &step.tool)?
                .ok_or_else(|| {
                    CmodError::Other(format!(
                        "{}: the build-dependency `{}` is not checked out at the locked \
                         commit; run `cmod build` first",
                        manifest.package.name, step.tool
                    ))
                })?;
            self.add(&tool_dir, Reach::Tool, shell)?;
            tools.insert(step.tool.clone(), real_path(&tool_dir));
        }
        let deps = super::build::step_dep_roots(manifest, dir, &steps, &self.host)?;
        Ok(steps
            .into_iter()
            .map(|(index, step)| CmakeStep {
                index,
                outputs: manifest.generate[index].normalized_outputs(),
                tool_dir: tools[&step.tool].clone(),
                step,
                deps: deps.clone(),
            })
            .collect())
    }

    /// The checkout of git dependency `name`, as the native build admits
    /// it: in the lockfile and on disk at the locked commit (or vendored).
    fn admitted_checkout(&self, name: &str, shell: &Shell) -> Option<PathBuf> {
        let Some(lockfile) = self.lockfile else {
            shell.warn(format!(
                "{}: no lockfile, so it has no target; run `cmod build` first",
                name
            ));
            return None;
        };
        let Some(pkg) = lockfile.packages.iter().find(|p| p.name == name) else {
            shell.warn(format!(
                "{}: not in the lockfile, so it has no target; run `cmod resolve` first",
                name
            ));
            return None;
        };
        let checkout = locked_checkout_on_disk(pkg, &self.root.vendor_dir(), &self.root.deps_dir());
        if let Err(e) = check_vendored(pkg, &self.root.vendor_dir(), &self.root.deps_dir()) {
            shell.warn(format!("{}: {}; it has no target", name, e));
        } else if checkout.is_none() {
            shell.warn(format!(
                "{}: not checked out at the locked commit, so it has no target; \
                 run `cmod build` first",
                name
            ));
        }
        checkout
    }

    fn describe(
        &mut self,
        dir: &Path,
        config: Option<&Config>,
        reach: Reach,
        deps: Vec<PathBuf>,
        steps: Vec<CmakeStep>,
    ) -> Result<Package, CmodError> {
        let name = config
            .map(|c| c.manifest.package.name.clone())
            .unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "dep".to_string())
            });
        let target = self.unique_target(&name);
        let tool = reach == Reach::Tool;

        let Some(config) = config else {
            if tool {
                return Err(not_a_binary(dir));
            }
            let include_dirs = ["include", "inc"]
                .iter()
                .map(|d| dir.join(d))
                .filter(|d| d.is_dir())
                .collect();
            return Ok(Package {
                target,
                dir: dir.to_path_buf(),
                kind: TargetKind::Interface,
                module_units: Vec::new(),
                sources: Vec::new(),
                assembly: Vec::new(),
                include_dirs,
                extra_flags: Vec::new(),
                system_libs: Vec::new(),
                frameworks: Vec::new(),
                public_defines: Vec::new(),
                public_flags: Vec::new(),
                deps,
                generated: Vec::new(),
                steps,
                binary: false,
                tool: false,
                host_only: reach.on_host(),
            });
        };

        let cfg = self.cfg.with_features(
            self.features
                .features_of(dir, &config.manifest.package.name, &config.manifest)
                .unwrap_or_else(|| config.manifest.activated_features(&[], true)),
        );
        let build = config.manifest.effective_build(&cfg)?;
        let found = runner::discover_build_sources(&config.root, &build)?;
        let mut module_units = Vec::new();
        let mut sources = Vec::new();
        for source in runner::filter_included_sources(&found) {
            match runner::classify_source(&source)? {
                ModuleUnitKind::InterfaceUnit | ModuleUnitKind::PartitionUnit => {
                    module_units.push(source)
                }
                ModuleUnitKind::ImplementationUnit | ModuleUnitKind::LegacyUnit => {
                    sources.push(source)
                }
            }
        }

        // The assembly of the export's context, as `cmod build` lists it.
        let compiler = self
            .cfg
            .compiler()
            .cloned()
            .unwrap_or(cmod_core::types::Compiler::Clang);
        let assembly =
            super::common::package_assembly(&config.root, &config.manifest, &build, &compiler)?;

        let build_type = build.build_type.unwrap_or_default();
        let binary = build_type == BuildType::Binary;
        if tool && !binary {
            return Err(not_a_binary(dir));
        }
        let kind = if module_units.is_empty() && sources.is_empty() && assembly.is_empty() {
            TargetKind::Interface
        } else {
            match build_type {
                BuildType::SharedLib => TargetKind::Shared,
                BuildType::Binary if reach == Reach::Top || tool => TargetKind::Executable,
                _ => TargetKind::Static,
            }
        };

        let link = super::common::link_libs(&build);
        Ok(Package {
            target,
            dir: dir.to_path_buf(),
            kind,
            module_units,
            sources,
            assembly,
            include_dirs: detect_include_dirs(dir, &build),
            extra_flags: build.extra_flags.clone(),
            system_libs: link.system_libs,
            frameworks: link.frameworks,
            public_defines: build.public_defines.clone(),
            public_flags: build.public_flags.clone(),
            deps,
            generated: generated_headers(config, &cfg)?,
            steps,
            binary,
            tool,
            host_only: reach.on_host(),
        })
    }

    /// `name` as a CMake target name, unlike any target before it.
    fn unique_target(&mut self, name: &str) -> String {
        let mut base: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_.+-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        // Never the spelling of a system library's link item (ADR 0007,
        // [`cmake_system_lib`]): CMake would link the target in its place.
        if base.starts_with('-') {
            base.insert(0, '_');
        }
        if base.to_ascii_lowercase().ends_with(".lib") {
            let dot = base.len() - 4;
            base.replace_range(dot..dot + 1, "_");
        }
        let count = self.taken.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base
        } else {
            format!("{}_{}", base, count)
        }
    }

    fn render(&self, config: &Config) -> String {
        let manifest: &Manifest = &config.manifest;
        // A standard is a number (`20`, `23`); anything else gets the default.
        let cxx_standard = manifest
            .toolchain
            .as_ref()
            .and_then(|tc| tc.cxx_standard.clone())
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or_else(|| "20".to_string());
        let languages = Languages::of(&self.packages);
        let mut out = String::new();
        out.push_str("# Generated by cmod emit-cmake: do not edit manually.\n");
        out.push_str("# Needs CMake 3.28+ and a generator that supports C++20 modules (Ninja).\n");
        out.push_str("cmake_minimum_required(VERSION 3.28)\n");
        out.push_str(&format!(
            "project({} VERSION {} LANGUAGES {})\n\n",
            cmake_quote(&manifest.package.name),
            cmake_version(&manifest.package.version),
            languages.names().join(" ")
        ));
        out.push_str(&format!("set(CMAKE_CXX_STANDARD {})\n", cxx_standard));
        out.push_str("set(CMAKE_CXX_STANDARD_REQUIRED ON)\n");
        // cmod compiles C with `-std=c17`, which defines __STRICT_ANSI__;
        // CMake's default, gnu17, makes glibc declare more (ADR 0005).
        if languages.c {
            out.push_str("set(CMAKE_C_STANDARD 17)\n");
            out.push_str("set(CMAKE_C_STANDARD_REQUIRED ON)\n");
            out.push_str("set(CMAKE_C_EXTENSIONS OFF)\n");
        }
        // Static libraries linked into a shared one need PIC too.
        if self.packages.iter().any(|p| p.kind == TargetKind::Shared) {
            out.push_str("set(CMAKE_POSITION_INDEPENDENT_CODE ON)\n");
        }
        // Full BMIs, as `cmod build` makes with `--precompile`. CMake's
        // one-pass compiles get reduced BMIs from newer Clangs, and Clang 23
        // crashes importing some of those with libc++.
        out.push_str(concat!(
            "\n# Full BMIs, as `cmod build` makes.\n",
            "if(CMAKE_CXX_COMPILER_ID MATCHES \"Clang\")\n",
            "  include(CheckCXXCompilerFlag)\n",
            "  check_cxx_compiler_flag(-fno-modules-reduced-bmi CMOD_FULL_BMI)\n",
            "  if(CMOD_FULL_BMI)\n",
        ));
        // A C++ option: C and assembly units must not get it.
        out.push_str(if languages.only_cxx() {
            "    add_compile_options(-fno-modules-reduced-bmi)\n"
        } else {
            "    add_compile_options($<$<COMPILE_LANGUAGE:CXX>:-fno-modules-reduced-bmi>)\n"
        });
        out.push_str("  endif()\nendif()\n");
        // For a Linux target, Clang reports the -O and -D that CMake passes
        // to a `.s` unit as unused, an error under -Werror (ADR 0005).
        if languages.plain_s {
            out.push_str(concat!(
                "\n# Clang reports -O and -D as unused for .s files.\n",
                "add_compile_options(",
                "$<$<COMPILE_LANG_AND_ID:ASM,Clang,AppleClang>:-Wno-unused-command-line-argument>)\n",
            ));
        }

        let targets: BTreeMap<&Path, &str> = self
            .packages
            .iter()
            .map(|p| (p.dir.as_path(), p.target.as_str()))
            .collect();
        // Each tool's cache variable, `<STEM>_EXECUTABLE`, by its directory.
        let mut stems: BTreeMap<&Path, String> = BTreeMap::new();
        let mut taken = BTreeSet::new();
        for p in self.packages.iter().filter(|p| p.tool) {
            let base = cmake_variable_stem(&p.target);
            let mut stem = base.clone();
            let mut n = 1;
            while !taken.insert(stem.clone()) {
                n += 1;
                stem = format!("{}_{}", base, n);
            }
            stems.insert(p.dir.as_path(), stem);
        }
        let targets = Targets {
            names: targets,
            stems,
        };
        for package in &self.packages {
            out.push('\n');
            self.render_package(&mut out, package, &targets);
        }
        out
    }

    fn render_package(&self, out: &mut String, p: &Package, targets: &Targets<'_>) {
        let rel = |path: &Path| cmake_path(path, &self.root.root);
        out.push_str(&format!("# {}\n", comment_text(&rel(&p.dir))));
        let (decl, visibility) = match p.kind {
            TargetKind::Executable => (format!("add_executable({})", p.target), "PRIVATE"),
            TargetKind::Static => (format!("add_library({} STATIC)", p.target), "PUBLIC"),
            TargetKind::Shared => (format!("add_library({} SHARED)", p.target), "PUBLIC"),
            TargetKind::Interface => (format!("add_library({} INTERFACE)", p.target), "INTERFACE"),
        };
        out.push_str(&decl);
        out.push('\n');

        // Generated headers: CMake's own configure_file, which cmod's
        // renderer matches, into the build tree. In a block, so one
        // package's variables never reach another's templates.
        let gen_dir = format!(
            "${{CMAKE_CURRENT_BINARY_DIR}}/cmod-gen/{}/include",
            p.target
        );
        if !p.generated.is_empty() {
            out.push_str("block(SCOPE_FOR VARIABLES)\n");
            for header in &p.generated {
                for (name, value) in &header.values {
                    out.push_str(&format!(
                        "  set({} \"{}\")\n",
                        name,
                        cmake_escape(&value.to_text())
                    ));
                }
                out.push_str(&format!(
                    "  configure_file({} \"{}/{}\")\n",
                    rel(&header.template),
                    gen_dir,
                    cmake_escape(&header.output)
                ));
            }
            out.push_str("endblock()\n");
        }
        // Tool steps: custom commands into the same directory.
        if !p.steps.is_empty() {
            self.render_steps(out, p, &gen_dir, targets);
        }

        if !p.module_units.is_empty() || !p.sources.is_empty() || !p.assembly.is_empty() {
            out.push_str(&format!("target_sources({}\n", p.target));
            if !p.module_units.is_empty() {
                out.push_str(&format!(
                    "  {} FILE_SET CXX_MODULES BASE_DIRS {} FILES\n",
                    visibility,
                    rel(&p.dir)
                ));
                for unit in &p.module_units {
                    out.push_str(&format!("    {}\n", rel(unit)));
                }
            }
            if !p.sources.is_empty() || !p.assembly.is_empty() {
                out.push_str("  PRIVATE\n");
                for source in p.sources.iter().chain(&p.assembly) {
                    out.push_str(&format!("    {}\n", rel(source)));
                }
            }
            out.push_str(")\n");
        }

        // The generated headers' directory first, as in `cmod build`.
        let dirs: Vec<String> = (!p.generated.is_empty() || !p.steps.is_empty())
            .then(|| format!("\"{}\"", gen_dir))
            .into_iter()
            .chain(p.include_dirs.iter().map(|d| rel(d)))
            .collect();
        if !dirs.is_empty() {
            out.push_str(&format!(
                "target_include_directories({} {} {})\n",
                p.target,
                visibility,
                dirs.join(" ")
            ));
        }
        if !p.extra_flags.is_empty() && p.kind != TargetKind::Interface {
            // With MASM units, the flags are cl options that ml64 must not
            // get: they apply to C and C++ only.
            let masm = p
                .assembly
                .iter()
                .any(|f| f.extension().and_then(|e| e.to_str()) == Some("asm"));
            out.push_str(&format!(
                "target_compile_options({} PRIVATE {})\n",
                p.target,
                p.extra_flags
                    .iter()
                    .map(|f| if masm {
                        c_and_cxx_only(f)
                    } else {
                        cmake_quote(f)
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        // A tool is run, never linked.
        let deps: Vec<&str> = p
            .deps
            .iter()
            .filter(|d| !targets.stems.contains_key(d.as_path()))
            .filter_map(|d| targets.names.get(d.as_path()).copied())
            .collect();
        let link = if p.kind == TargetKind::Interface {
            "INTERFACE"
        } else {
            "PUBLIC"
        };
        if !deps.is_empty() {
            out.push_str(&format!(
                "target_link_libraries({} {} {})\n",
                p.target,
                link,
                deps.join(" ")
            ));
        }
        // ADR 0007: passed on to dependents, as cmod does. The names were
        // checked when the manifest loaded: no quoting is needed.
        if !p.system_libs.is_empty() {
            out.push_str(&format!(
                "target_link_libraries({} {} {})\n",
                p.target,
                link,
                p.system_libs
                    .iter()
                    .map(|name| cmake_system_lib(name))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        if !p.frameworks.is_empty() {
            out.push_str(&format!(
                "if(APPLE)\n  target_link_libraries({} {} {})\nendif()\n",
                p.target,
                link,
                p.frameworks
                    .iter()
                    .map(|f| format!("\"$<LINK_LIBRARY:FRAMEWORK,{}>\"", f))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        // ADR 0008: passed on to dependents, as cmod does. A flag goes only
        // to the compilers cmod gives it.
        if !p.public_defines.is_empty() {
            out.push_str(&format!(
                "target_compile_definitions({} {} {})\n",
                p.target,
                link,
                p.public_defines
                    .iter()
                    .map(|d| cmake_quote(d))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        let flags: Vec<String> = p
            .public_flags
            .iter()
            .filter_map(|f| cmod_core::manifest::public_flag(f))
            .map(cmake_public_flag)
            .collect();
        if !flags.is_empty() {
            out.push_str(&format!(
                "target_compile_options({} {} {})\n",
                p.target,
                link,
                flags.join(" ")
            ));
        }
        match targets.stems.get(p.dir.as_path()) {
            Some(stem) => render_tool(out, &p.target, stem),
            // Built only when a tool built here links it.
            None if p.host_only && p.kind != TargetKind::Interface => out.push_str(&format!(
                "set_target_properties({} PROPERTIES EXCLUDE_FROM_ALL ON)\n",
                p.target
            )),
            None => {}
        }
    }

    /// The `add_custom_command` of each tool step of `p`, whose generated
    /// include directory is `gen_dir`, and a target that makes `p` (and so
    /// whatever links it) build after the outputs exist (ADR 0006 section
    /// 10). A step runs its tool with no shell (`VERBATIM`), every path
    /// absolute, as `cmod build` runs it: `{root}` and inputs under the
    /// source tree are `${CMAKE_CURRENT_SOURCE_DIR}`-relative, outputs and
    /// `{gen}` are in the generated include directory, and a
    /// `depfile = true` step's `{depfile}` is CMake's `DEPFILE`.
    fn render_steps(&self, out: &mut String, p: &Package, gen_dir: &str, targets: &Targets<'_>) {
        let quoted = |text: &str| format!("\"{}\"", text);
        let steps_dir = format!("${{CMAKE_CURRENT_BINARY_DIR}}/cmod-gen/{}/steps", p.target);
        let mut all_outputs = Vec::new();
        for s in &p.steps {
            let stem = targets
                .stems
                .get(s.tool_dir.as_path())
                .map(String::as_str)
                .unwrap_or_default();
            let outputs: Vec<String> = s
                .outputs
                .iter()
                .map(|o| format!("{}/{}", gen_dir, cmake_escape(o)))
                .collect();
            let inputs: Vec<String> = s
                .step
                .inputs
                .iter()
                .map(|i| self.cmake_abs(&step_input(i, &p.dir, &s.deps)))
                .collect();
            let depfile = format!("{}/{}.d", steps_dir, s.index + 1);
            let mut dirs = BTreeSet::new();
            for o in &s.outputs {
                let parent = o.rsplit_once('/').map(|(d, _)| d);
                dirs.insert(match parent {
                    Some(d) => format!("{}/{}", gen_dir, cmake_escape(d)),
                    None => gen_dir.to_string(),
                });
            }
            if s.step.depfile {
                dirs.insert(steps_dir.clone());
            }
            let mut args = Vec::new();
            for arg in &s.step.args {
                match arg.as_str() {
                    "{inputs}" => args.extend(inputs.iter().map(|i| quoted(i))),
                    "{outputs}" => args.extend(outputs.iter().map(|o| quoted(o))),
                    _ => {
                        // The literal text escaped; each placeholder a CMake
                        // path, whose variable references stay live.
                        let expanded =
                            cmod_core::manifest::expand_placeholders(&cmake_literal(arg), |name| {
                                Ok(match name {
                                    "input" => inputs.first().cloned().unwrap_or_default(),
                                    "output" => outputs.first().cloned().unwrap_or_default(),
                                    "depfile" => depfile.clone(),
                                    "root" => self.cmake_abs(&p.dir),
                                    "gen" => gen_dir.to_string(),
                                    other => {
                                        match other.strip_prefix("dep:").and_then(|d| s.deps.get(d))
                                        {
                                            Some(dir) => self.cmake_abs(dir),
                                            None => format!("{{{}}}", other),
                                        }
                                    }
                                })
                            })
                            .unwrap_or_else(|_| cmake_literal(arg));
                        args.push(quoted(&expanded));
                    }
                }
            }

            out.push_str("add_custom_command(\n");
            out.push_str(&format!(
                "  OUTPUT {}\n",
                outputs
                    .iter()
                    .map(|o| quoted(o))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            out.push_str(&format!(
                "  COMMAND \"${{CMAKE_COMMAND}}\" -E make_directory {}\n",
                dirs.iter().map(|d| quoted(d)).collect::<Vec<_>>().join(" ")
            ));
            let mut command = vec![format!("\"${{_CMOD_{}_COMMAND}}\"", stem)];
            command.extend(args);
            out.push_str(&format!("  COMMAND {}\n", command.join(" ")));
            let mut depends: Vec<String> = inputs.iter().map(|i| quoted(i)).collect();
            depends.push(format!("\"${{_CMOD_{}_DEPENDS}}\"", stem));
            out.push_str(&format!("  DEPENDS {}\n", depends.join(" ")));
            if s.step.depfile {
                out.push_str(&format!("  DEPFILE {}\n", quoted(&depfile)));
            }
            out.push_str(&format!(
                "  COMMENT \"{}\"\n",
                cmake_escape(&format!(
                    "{}: {} with {}",
                    p.target,
                    s.step.label(s.index),
                    s.step.tool
                ))
            ));
            out.push_str("  VERBATIM)\n");
            all_outputs.extend(outputs);
        }
        let steps_target = format!("cmod_steps_{}", p.target);
        out.push_str(&format!(
            "add_custom_target({} DEPENDS {})\n",
            steps_target,
            all_outputs
                .iter()
                .map(|o| quoted(o))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        out.push_str(&format!(
            "add_dependencies({} {})\n",
            p.target, steps_target
        ));
    }

    /// `path` for the inside of a CMake quoted argument, absolute: under
    /// the exported root, `${CMAKE_CURRENT_SOURCE_DIR}`-relative, so the
    /// tree can move; elsewhere as it is, with forward slashes.
    fn cmake_abs(&self, path: &Path) -> String {
        let root = real_path(&self.root.root);
        let path = real_path(path);
        let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
        match path.strip_prefix(&root) {
            Ok(rest) if rest.as_os_str().is_empty() => "${CMAKE_CURRENT_SOURCE_DIR}".to_string(),
            Ok(rest) => format!(
                "${{CMAKE_CURRENT_SOURCE_DIR}}/{}",
                cmake_escape(&slashes(rest))
            ),
            Err(_) => cmake_escape(&slashes(&path)),
        }
    }
}

/// The target names of an export, by package directory, and the
/// `<STEM>_EXECUTABLE` stem of each tool.
struct Targets<'p> {
    names: BTreeMap<&'p Path, &'p str>,
    stems: BTreeMap<&'p Path, String>,
}

/// The file the declared input `input` of a step of the package in `root`
/// names: relative to `root`, or under `{dep:<name>}`.
fn step_input(input: &str, root: &Path, deps: &BTreeMap<String, PathBuf>) -> PathBuf {
    match input
        .strip_prefix("{dep:")
        .and_then(|r| r.split_once('}'))
        .and_then(|(name, rel)| Some((deps.get(name)?, rel)))
    {
        Some((dir, rel)) => dir.join(rel.trim_start_matches('/')),
        None => root.join(input),
    }
}

/// The stem of a tool target's cache variable: upper-cased, each
/// character that cannot be in an identifier `_` (`mkinc` is
/// `MKINC_EXECUTABLE`, `llvm-tblgen` is `LLVM_TBLGEN_EXECUTABLE`).
fn cmake_variable_stem(target: &str) -> String {
    target
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// LLVM's `LLVM_TABLEGEN` pattern for the tool `target` (ADR 0006 section
/// 10): the cache variable `<stem>_EXECUTABLE` names a tool built for the
/// host. When it is set, steps run it and the tool's own target is left
/// out of `all`; when it is empty in a cross build, configuring fails
/// naming it; otherwise steps run the target's executable and depend on it.
fn render_tool(out: &mut String, target: &str, stem: &str) {
    let var = format!("{}_EXECUTABLE", stem);
    let (command, depends) = (
        format!("_CMOD_{}_COMMAND", stem),
        format!("_CMOD_{}_DEPENDS", stem),
    );
    let name = cmake_escape(target);
    out.push_str(&format!(
        "set({var} \"\" CACHE FILEPATH \"{name} built for the host, for the [[generate]] steps \
         that run it; empty builds the {name} target\")\n"
    ));
    out.push_str(&format!("if({var})\n"));
    out.push_str(&format!("  set({command} \"${{{var}}}\")\n"));
    out.push_str(&format!("  set({depends} \"${{{var}}}\")\n"));
    out.push_str(&format!(
        "  set_target_properties({target} PROPERTIES EXCLUDE_FROM_ALL ON)\n"
    ));
    out.push_str("elseif(CMAKE_CROSSCOMPILING)\n");
    out.push_str(&format!(
        "  message(FATAL_ERROR \"{name} runs at build time, and this build is \
         cross-compiling: set {var} to a {name} built for the host\")\n"
    ));
    out.push_str("else()\n");
    out.push_str(&format!("  set({command} \"$<TARGET_FILE:{target}>\")\n"));
    out.push_str(&format!("  set({depends} {target})\n"));
    out.push_str("endif()\n");
}

/// The languages the exported packages need besides C++.
#[derive(Default)]
struct Languages {
    /// A `.c` unit.
    c: bool,
    /// A `.S` or `.s` unit.
    asm: bool,
    /// A `.s` unit, which Clang does not preprocess for Linux.
    plain_s: bool,
    /// A `.asm` unit.
    masm: bool,
}

impl Languages {
    fn of(packages: &[Package]) -> Self {
        let mut languages = Languages::default();
        let files = packages
            .iter()
            .flat_map(|p| p.sources.iter().chain(&p.assembly));
        for file in files {
            match file.extension().and_then(|e| e.to_str()) {
                Some("c") => languages.c = true,
                Some("S") => languages.asm = true,
                Some("s") => {
                    languages.asm = true;
                    languages.plain_s = true;
                }
                Some("asm") => languages.masm = true,
                _ => {}
            }
        }
        languages
    }

    fn only_cxx(&self) -> bool {
        !(self.c || self.asm || self.masm)
    }

    /// `project()`'s `LANGUAGES`.
    fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.c {
            names.push("C");
        }
        names.push("CXX");
        if self.asm {
            names.push("ASM");
        }
        if self.masm {
            names.push("ASM_MASM");
        }
        names
    }
}

/// `flag` for C and C++ units only, as one quoted CMake argument:
/// `"$<$<COMPILE_LANGUAGE:C,CXX>:flag>"`, with what would end the
/// argument or the generator expression escaped.
/// A `public_flags` entry (ADR 0008) for CMake: as it is when every
/// compiler gets it, else inside `$<CXX_COMPILER_ID:...>` for those that do.
fn cmake_public_flag(flag: &cmod_core::manifest::PublicFlag) -> String {
    use cmod_core::types::Compiler;
    let ids: Vec<&str> = flag
        .compilers
        .iter()
        .map(|c| match c {
            Compiler::Clang => "Clang,AppleClang",
            Compiler::Gcc => "GNU",
            Compiler::Msvc => "MSVC",
        })
        .collect();
    if flag.compilers.len() == 3 {
        cmake_quote(flag.flag)
    } else {
        format!("\"$<$<CXX_COMPILER_ID:{}>:{}>\"", ids.join(","), flag.flag)
    }
}

fn c_and_cxx_only(flag: &str) -> String {
    let text = flag
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('>', "$<ANGLE-R>")
        .replace(',', "$<COMMA>")
        .replace(';', "$<SEMICOLON>");
    format!("\"$<$<COMPILE_LANGUAGE:C,CXX>:{}>\"", text)
}

/// `path` as CMake should see it: relative to the generated file's
/// directory when inside it, with forward slashes.
fn cmake_path(path: &Path, root: &Path) -> String {
    let root = real_path(root);
    let path = real_path(path);
    let shown = path.strip_prefix(&root).unwrap_or(&path);
    let text = shown.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        ".".to_string()
    } else {
        cmake_quote(&text)
    }
}

/// The `target_link_libraries` item for the system library `name` (ADR
/// 0007): spelled out as the linker gets it from `cmod build`, `<name>.lib`
/// for MSVC and `-l<name>` otherwise, because a bare name that is also a
/// target's (a package named `z` and `system_libs = ["z"]`) links the
/// target instead. A name that already ends in `.lib` is as it is for MSVC.
fn cmake_system_lib(name: &str) -> String {
    let msvc = if name.to_ascii_lowercase().ends_with(".lib") {
        name.to_string()
    } else {
        format!("{}.lib", name)
    };
    format!("\"$<IF:$<BOOL:${{MSVC}}>,{},-l{}>\"", msvc, name)
}

/// `path` resolved, as the export compares and writes it: without
/// Windows' verbatim prefix (`\\?\`), which CMake does not read (#194).
/// A path that does not exist is kept as it is.
fn real_path(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(real) => super::host::plain(&real),
        Err(_) => path.to_path_buf(),
    }
}

/// `text` safe to follow `#`: a line break would end the comment, and what
/// follows would run as CMake.
fn comment_text(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// The `[[generate]]` entries of the package `config`, rendered by cmod in
/// `cfg` first: a template cmod cannot render (a missing variable, a
/// syntax cmod rejects) is an error here too, rather than a header CMake
/// fills with empty values. Each keeps the values of the variables its
/// template uses, which the CMake file sets before `configure_file`.
fn generated_headers(config: &Config, cfg: &CfgContext) -> Result<Vec<GeneratedHeader>, CmodError> {
    if !config.manifest.has_generate() {
        return Ok(Vec::new());
    }
    let vars = config.manifest.effective_configure(cfg)?;
    let mut headers = Vec::new();
    for entry in &config.manifest.with_effective_generate(cfg)?.templates() {
        let template = config.root.join(&entry.template);
        let failed = |reason: String| CmodError::BuildFailed {
            reason: format!(
                "{}: cannot generate `{}` from {}: {}",
                config.manifest.package.name,
                entry.output,
                template.display(),
                reason
            ),
        };
        let text = std::fs::read_to_string(&template).map_err(|e| failed(e.to_string()))?;
        cmod_core::configure::render(&text, &vars).map_err(|e| failed(e.to_string()))?;
        let values = cmod_core::configure::referenced_variables(&text)
            .into_iter()
            .filter_map(|name| Some((name.clone(), vars.get(&name)?.clone())))
            .collect();
        headers.push(GeneratedHeader {
            template,
            output: entry.normalized_output(),
            values,
        });
    }
    Ok(headers)
}

/// `text` for the inside of a CMake quoted argument: nothing in it is
/// expanded or ends the argument.
fn cmake_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// `text` escaped as [`cmake_escape`] does, for an argument of
/// `add_custom_command`, whose arguments CMake evaluates as generator
/// expressions after reading them: `\$` stops a variable reference, but
/// the `$<` it leaves would start a generator expression. `$<1:$>` gives
/// the `$` instead, so `$<CONFIG>` reaches the tool as written (#192).
fn cmake_literal(text: &str) -> String {
    cmake_escape(text).replace("\\$<", "\\$<1:\\$><")
}

/// Quote `arg` when CMake would split or expand it.
fn cmake_quote(arg: &str) -> String {
    if arg
        .chars()
        .any(|c| c.is_whitespace() || "\"#;()$\\".contains(c))
    {
        format!(
            "\"{}\"",
            arg.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
        )
    } else {
        arg.to_string()
    }
}

/// CMake's `project(VERSION)` takes only numbers: `0.1.0-alpha.2` becomes
/// `0.1.0`.
fn cmake_version(version: &str) -> String {
    let numeric: Vec<&str> = version
        .split(['-', '+'])
        .next()
        .unwrap_or("0")
        .split('.')
        .take_while(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .take(4)
        .collect();
    if numeric.is_empty() {
        "0".to_string()
    } else {
        numeric.join(".")
    }
}

/// The error for a build-dependency in `dir` that a step runs and that is
/// not a `type = "binary"` package, as `cmod build` says it.
fn not_a_binary(dir: &Path) -> CmodError {
    CmodError::BuildFailed {
        reason: format!(
            "{}: a [[generate]] step runs this package as a tool, and only a `type = \
             \"binary\"` package can be a tool (ADR 0006)",
            dir.join("cmod.toml").display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cmake_version() {
        assert_eq!(cmake_version("0.1.0"), "0.1.0");
        assert_eq!(cmake_version("0.1.0-alpha.8"), "0.1.0");
        assert_eq!(cmake_version("1.2+build"), "1.2");
        assert_eq!(cmake_version("v1"), "0");
    }

    fn write_package(dir: &Path, name: &str, deps: &str) {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [build]\ntype = \"static-lib\"\n\n[dependencies]\n{deps}"
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("src/lib.cppm"),
            format!("export module local.{name};\n"),
        )
        .unwrap();
    }

    #[test]
    fn test_path_dependency_cycle_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_package(&tmp.path().join("a"), "a", "b = { path = \"../b\" }\n");
        write_package(&tmp.path().join("b"), "b", "a = { path = \"../a\" }\n");
        let config = Config::load(&tmp.path().join("a")).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None).unwrap();
        let result = graph.add(&tmp.path().join("a"), Reach::Top, &shell);
        assert!(
            matches!(result, Err(CmodError::CircularDependency { .. })),
            "{:?}",
            result.err()
        );
    }

    #[test]
    fn test_unlocked_git_dependency_gets_no_target() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("root");
        write_package(&root, "root", "\"github.com/x/y\" = \"^1.0\"\n");
        // A checkout is on disk, but no lockfile admits it.
        write_package(&root.join("build/deps/github.com_x_y"), "y", "");
        let config = Config::load(&root).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None).unwrap();
        graph.add(&root, Reach::Top, &shell).unwrap();
        assert_eq!(graph.packages.len(), 1);
        assert!(!graph.render(&config).contains("add_library(y"));
    }

    #[test]
    fn test_generated_headers_use_configure_file_in_a_block() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("abi");
        write_package(&root, "abi", "");
        let manifest = std::fs::read_to_string(root.join("cmod.toml")).unwrap();
        std::fs::write(
            root.join("cmod.toml"),
            manifest.replace(
                "[dependencies]",
                "include_dirs = [\"include\"]\n\n\
                 [configure]\nCHECKS = false\nNAME = \"a \\\"q\\\" $x\"\nUNUSED = 1\n\n\
                 [target.'cfg(profile = \"debug\")'.configure]\nCHECKS = true\n\n\
                 [[generate]]\ntemplate = \"include/abi.h.cmake\"\noutput = \"cfg/abi.h\"\n\n\
                 [dependencies]",
            ),
        )
        .unwrap();
        std::fs::create_dir_all(root.join("include")).unwrap();
        std::fs::write(
            root.join("include/abi.h.cmake"),
            "#cmakedefine01 CHECKS\n#define NAME \"${NAME}\"\n",
        )
        .unwrap();
        let config = Config::load(&root).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None).unwrap();
        graph.add(&root, Reach::Top, &shell).unwrap();
        let text = graph.render(&config);
        let expected = concat!(
            "block(SCOPE_FOR VARIABLES)\n",
            "  set(CHECKS \"1\")\n",
            "  set(NAME \"a \\\"q\\\" \\$x\")\n",
            "  configure_file(include/abi.h.cmake ",
            "\"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/abi/include/cfg/abi.h\")\n",
            "endblock()\n",
        );
        assert!(text.contains(expected), "{text}");
        assert!(
            text.contains(
                "target_include_directories(abi PUBLIC \
                 \"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/abi/include\" include)"
            ),
            "{text}"
        );
        assert!(!text.contains("UNUSED"), "{text}");
    }

    #[test]
    fn test_generated_header_with_undefined_variable_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("abi");
        write_package(&root, "abi", "");
        let manifest = std::fs::read_to_string(root.join("cmod.toml")).unwrap();
        std::fs::write(
            root.join("cmod.toml"),
            manifest.replace(
                "[dependencies]",
                "[[generate]]\ntemplate = \"t.h.in\"\noutput = \"t.h\"\n\n[dependencies]",
            ),
        )
        .unwrap();
        std::fs::write(root.join("t.h.in"), "@MISSING@\n").unwrap();
        let config = Config::load(&root).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None).unwrap();
        let err = graph
            .add(&root, Reach::Top, &shell)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("abi: cannot generate `t.h`")
                && err.contains("template uses undefined variable: MISSING"),
            "{err}"
        );
    }

    /// A package of C and assembly sources, with `tables` appended.
    fn render_mixed(files: &[&str], tables: &str) -> String {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("mixed");
        std::fs::create_dir_all(root.join("src")).unwrap();
        for file in files {
            std::fs::write(root.join("src").join(file), "").unwrap();
        }
        std::fs::write(
            root.join("cmod.toml"),
            format!("[package]\nname = \"mixed\"\nversion = \"0.1.0\"\n\n{tables}"),
        )
        .unwrap();
        let config = Config::load(&root).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None).unwrap();
        graph.add(&root, Reach::Top, &shell).unwrap();
        graph.render(&config)
    }

    /// ADR 0005, section 5: C and assembly sources get their languages,
    /// the C standard cmod uses, and C++-only module options.
    #[test]
    fn test_c_and_assembly_languages() {
        let text = render_mixed(
            &["main.c", "f.S", "g.s"],
            "[build]\ntype = \"binary\"\nassembly = [\"*.S\", \"*.s\"]\nextra_flags = [\"-Werror\"]\n",
        );
        for line in [
            "project(mixed VERSION 0.1.0 LANGUAGES C CXX ASM)\n",
            "set(CMAKE_C_STANDARD 17)\nset(CMAKE_C_STANDARD_REQUIRED ON)\n\
             set(CMAKE_C_EXTENSIONS OFF)\n",
            "    add_compile_options($<$<COMPILE_LANGUAGE:CXX>:-fno-modules-reduced-bmi>)\n",
            "add_compile_options($<$<COMPILE_LANG_AND_ID:ASM,Clang,AppleClang>:\
             -Wno-unused-command-line-argument>)\n",
            "  PRIVATE\n    src/main.c\n    src/f.S\n    src/g.s\n",
            "target_compile_options(mixed PRIVATE -Werror)\n",
        ] {
            assert!(text.contains(line), "{line}\n---\n{text}");
        }

        // C++ alone: as before.
        let text = render_mixed(&["main.cpp"], "[build]\ntype = \"binary\"\n");
        assert!(text.contains("LANGUAGES CXX)\n"), "{text}");
        assert!(!text.contains("CMAKE_C_STANDARD"), "{text}");
        assert!(text.contains("    add_compile_options(-fno-modules-reduced-bmi)\n"));
    }

    /// MASM units: ASM_MASM, and the package's cl options kept away from ml64.
    #[test]
    fn test_masm_units_keep_cl_options_from_ml64() {
        let text = render_mixed(
            &["main.cpp", "f.asm"],
            "[toolchain]\ncompiler = \"msvc\"\n\n[build]\ntype = \"binary\"\n\
             assembly = [\"f.asm\"]\nextra_flags = [\"/W4\", \"-DNAME=a b\"]\n",
        );
        assert!(text.contains("LANGUAGES CXX ASM_MASM)"), "{text}");
        assert!(
            text.contains(
                "target_compile_options(mixed PRIVATE \"$<$<COMPILE_LANGUAGE:C,CXX>:/W4>\" \
                 \"$<$<COMPILE_LANGUAGE:C,CXX>:-DNAME=a b>\")"
            ),
            "{text}"
        );
        assert_eq!(
            c_and_cxx_only("-DX=a,b>c;$d"),
            "\"$<$<COMPILE_LANGUAGE:C,CXX>:-DX=a$<COMMA>b$<ANGLE-R>c$<SEMICOLON>\\$d>\""
        );
    }

    #[test]
    fn test_comment_text_stays_one_line() {
        assert_eq!(
            comment_text("libs/x\nmessage(FATAL_ERROR boom)"),
            "libs/x?message(FATAL_ERROR boom)"
        );
        assert_eq!(comment_text("libs/dep"), "libs/dep");
    }

    #[test]
    fn test_cmake_quote() {
        assert_eq!(cmake_quote("-Wall"), "-Wall");
        assert_eq!(cmake_quote("-DNAME=a b"), "\"-DNAME=a b\"");
        assert_eq!(cmake_quote("$x"), "\"\\$x\"");
    }

    // --- ADR 0006: tool steps ---

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// The export of the package in `root`.
    fn export(root: &Path) -> Result<String, CmodError> {
        let config = Config::load(root).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        let mut graph = PackageGraph::new(&config, None)?;
        graph.add(root, Reach::Top, &shell)?;
        Ok(graph.render(&config))
    }

    /// ADR 0006 section 10 and acceptance 8: the export of `calc` (the
    /// fixture), whole. `mkinc`, which calc does not link, is an
    /// executable with LLVM's `LLVM_TABLEGEN` pattern; the step is a
    /// custom command into calc's generated include directory, which calc
    /// gets, and calc builds after it.
    #[test]
    fn test_tool_step_export_of_calc() {
        let tmp = tempfile::TempDir::new().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators");
        copy_dir(&fixtures.join("mkinc"), &tmp.path().join("mkinc"));
        copy_dir(&fixtures.join("calc"), &tmp.path().join("calc"));
        // mkinc is outside the exported tree, so the export names it by
        // its absolute path: on Windows a drive path, never a verbatim one
        // (#194), which CMake cannot read.
        let mkinc = super::super::host::plain(&tmp.path().join("mkinc").canonicalize().unwrap());
        let raw = export(&tmp.path().join("calc")).unwrap();
        assert!(!raw.contains("//?/") && !raw.contains(r"\\?\"), "{raw}");
        let text = raw.replace(&mkinc.to_string_lossy().replace('\\', "/"), "<MKINC>");
        let expected = concat!(
            "# Generated by cmod emit-cmake: do not edit manually.\n",
            "# Needs CMake 3.28+ and a generator that supports C++20 modules (Ninja).\n",
            "cmake_minimum_required(VERSION 3.28)\n",
            "project(calc VERSION 0.1.0 LANGUAGES CXX)\n",
            "\n",
            "set(CMAKE_CXX_STANDARD 20)\n",
            "set(CMAKE_CXX_STANDARD_REQUIRED ON)\n",
            "\n",
            "# Full BMIs, as `cmod build` makes.\n",
            "if(CMAKE_CXX_COMPILER_ID MATCHES \"Clang\")\n",
            "  include(CheckCXXCompilerFlag)\n",
            "  check_cxx_compiler_flag(-fno-modules-reduced-bmi CMOD_FULL_BMI)\n",
            "  if(CMOD_FULL_BMI)\n",
            "    add_compile_options(-fno-modules-reduced-bmi)\n",
            "  endif()\n",
            "endif()\n",
            "\n",
            "# <MKINC>\n",
            "add_executable(mkinc)\n",
            "target_sources(mkinc\n",
            "  PRIVATE\n",
            "    <MKINC>/src/main.cpp\n",
            ")\n",
            "set(MKINC_EXECUTABLE \"\" CACHE FILEPATH \"mkinc built for the host, for the ",
            "[[generate]] steps that run it; empty builds the mkinc target\")\n",
            "if(MKINC_EXECUTABLE)\n",
            "  set(_CMOD_MKINC_COMMAND \"${MKINC_EXECUTABLE}\")\n",
            "  set(_CMOD_MKINC_DEPENDS \"${MKINC_EXECUTABLE}\")\n",
            "  set_target_properties(mkinc PROPERTIES EXCLUDE_FROM_ALL ON)\n",
            "elseif(CMAKE_CROSSCOMPILING)\n",
            "  message(FATAL_ERROR \"mkinc runs at build time, and this build is ",
            "cross-compiling: set MKINC_EXECUTABLE to a mkinc built for the host\")\n",
            "else()\n",
            "  set(_CMOD_MKINC_COMMAND \"$<TARGET_FILE:mkinc>\")\n",
            "  set(_CMOD_MKINC_DEPENDS mkinc)\n",
            "endif()\n",
            "\n",
            "# .\n",
            "add_executable(calc)\n",
            "add_custom_command(\n",
            "  OUTPUT \"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/calc/include/calc/ops.inc\"\n",
            "  COMMAND \"${CMAKE_COMMAND}\" -E make_directory ",
            "\"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/calc/include/calc\"\n",
            "  COMMAND \"${_CMOD_MKINC_COMMAND}\" \"${CMAKE_CURRENT_SOURCE_DIR}/ops.def\" ",
            "\"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/calc/include/calc/ops.inc\"\n",
            "  DEPENDS \"${CMAKE_CURRENT_SOURCE_DIR}/ops.def\" \"${_CMOD_MKINC_DEPENDS}\"\n",
            "  COMMENT \"calc: [[generate]] step 1 (`calc/ops.inc`) with mkinc\"\n",
            "  VERBATIM)\n",
            "add_custom_target(cmod_steps_calc DEPENDS ",
            "\"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/calc/include/calc/ops.inc\")\n",
            "add_dependencies(calc cmod_steps_calc)\n",
            "target_sources(calc\n",
            "  PRIVATE\n",
            "    src/main.cpp\n",
            ")\n",
            "target_include_directories(calc PRIVATE ",
            "\"${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/calc/include\")\n",
        );
        assert_eq!(text, expected);
    }

    /// A path dependency outside the exported tree is named by its
    /// absolute path, with forward slashes and, on Windows, as a drive
    /// path rather than a verbatim one (#194); the root's own sources stay
    /// relative.
    #[test]
    fn test_out_of_tree_path_dependency_has_a_plain_absolute_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("app");
        let dep = tmp.path().join("dep");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::create_dir_all(dep.join("src")).unwrap();
        std::fs::write(
            app.join("cmod.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"binary\"\n\n\
             [dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
        std::fs::write(
            dep.join("cmod.toml"),
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"static-lib\"\n",
        )
        .unwrap();
        std::fs::write(dep.join("src/dep.cpp"), "int dep() { return 1; }\n").unwrap();

        let text = export(&app).unwrap();
        assert!(!text.contains("//?/") && !text.contains(r"\\?\"), "{text}");
        let dep_dir = super::super::host::plain(&dep.canonicalize().unwrap());
        let dep_source = format!(
            "{}/src/dep.cpp",
            dep_dir.to_string_lossy().replace('\\', "/")
        );
        assert!(text.contains(&format!("    {}\n", dep_source)), "{text}");
        assert!(text.contains("    src/main.cpp\n"), "{text}");
    }

    /// ADR 0007: a package's system libraries and frameworks are linked
    /// `PUBLIC` (`INTERFACE` for a header-only one), the frameworks on
    /// Apple platforms only.
    #[test]
    fn test_public_defines_and_flags_are_passed_on() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("app");
        let hdr = tmp.path().join("hdr");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::create_dir_all(hdr.join("include")).unwrap();
        std::fs::write(
            app.join("cmod.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"binary\"\npublic_defines = [\"APP=1\"]\n\n\
             [dependencies]\nhdr = { path = \"../hdr\" }\n",
        )
        .unwrap();
        std::fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
        std::fs::write(
            hdr.join("cmod.toml"),
            "[package]\nname = \"hdr\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n\
             public_defines = [\"HDR_ON\", \"HDR_NAME=\\\"x\\\"\"]\npublic_flags = [\"/utf-8\"]\n",
        )
        .unwrap();

        let text = export(&app).unwrap();
        assert!(
            text.contains(
                "target_compile_definitions(hdr INTERFACE HDR_ON \"HDR_NAME=\\\"x\\\"\")\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "target_compile_options(hdr INTERFACE \"$<$<CXX_COMPILER_ID:MSVC>:/utf-8>\")\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("target_compile_definitions(app PUBLIC APP=1)\n"),
            "{text}"
        );
    }

    #[test]
    fn test_system_libs_and_frameworks_are_linked_publicly() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("app");
        let hdr = tmp.path().join("hdr");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::create_dir_all(hdr.join("include")).unwrap();
        std::fs::write(
            app.join("cmod.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"binary\"\nsystem_libs = [\"m\", \"dl\"]\n\
             frameworks = [\"CoreFoundation\", \"Security\"]\n\n\
             [dependencies]\nhdr = { path = \"../hdr\" }\n",
        )
        .unwrap();
        std::fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
        std::fs::write(
            hdr.join("cmod.toml"),
            "[package]\nname = \"hdr\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n\
             system_libs = [\"pthread\", \"hdr\"]\n",
        )
        .unwrap();

        let text = export(&app).unwrap();
        // `hdr` is also the package's own target: spelled out, the system
        // library cannot be taken for it.
        assert!(
            text.contains(
                "target_link_libraries(hdr INTERFACE \"$<IF:$<BOOL:${MSVC}>,pthread.lib,-lpthread>\" \
                 \"$<IF:$<BOOL:${MSVC}>,hdr.lib,-lhdr>\")\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "target_link_libraries(app PUBLIC \"$<IF:$<BOOL:${MSVC}>,m.lib,-lm>\" \
                 \"$<IF:$<BOOL:${MSVC}>,dl.lib,-ldl>\")\n"
            ),
            "{text}"
        );
        // A target is never named like a library's link item: a
        // dependency directory `hdr.lib` without a manifest is the target
        // `hdr_lib`, so `hdr.lib` under MSVC still names the system library.
        let tmp2 = tempfile::TempDir::new().unwrap();
        let app2 = tmp2.path().join("app");
        std::fs::create_dir_all(app2.join("src")).unwrap();
        std::fs::create_dir_all(tmp2.path().join("hdr.lib/include")).unwrap();
        std::fs::write(
            app2.join("cmod.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"binary\"\nsystem_libs = [\"hdr\"]\n\n\
             [dependencies]\nhdrlib = { path = \"../hdr.lib\" }\n",
        )
        .unwrap();
        std::fs::write(app2.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
        let text2 = export(&app2).unwrap();
        assert!(
            text2.contains("add_library(hdr_lib INTERFACE)\n"),
            "{text2}"
        );
        assert!(!text2.contains("add_library(hdr.lib"), "{text2}");
        assert!(
            text2.contains("target_link_libraries(app PUBLIC hdr_lib)\n"),
            "{text2}"
        );
        assert!(
            text2.contains(
                "target_link_libraries(app PUBLIC \"$<IF:$<BOOL:${MSVC}>,hdr.lib,-lhdr>\")\n"
            ),
            "{text2}"
        );
        assert_eq!(
            cmake_system_lib("Bcrypt.LIB"),
            "\"$<IF:$<BOOL:${MSVC}>,Bcrypt.LIB,-lBcrypt.LIB>\""
        );
        assert!(
            text.contains(
                "if(APPLE)\n  target_link_libraries(app PUBLIC \
                 \"$<LINK_LIBRARY:FRAMEWORK,CoreFoundation>\" \
                 \"$<LINK_LIBRARY:FRAMEWORK,Security>\")\nendif()\n"
            ),
            "{text}"
        );
    }

    /// Every placeholder becomes a CMake path: `{root}` and inputs under
    /// the source tree `${CMAKE_CURRENT_SOURCE_DIR}`-relative, `{dep:..}`
    /// likewise, outputs and `{gen}` in the generated include directory,
    /// `{depfile}` CMake's `DEPFILE`; `{inputs}` is one argument per
    /// input, literal text is escaped and `{{`/`}}` are braces. A tool
    /// named `llvm-tblgen` has `LLVM_TBLGEN_EXECUTABLE`, and a tool used by
    /// two steps is one target.
    #[test]
    fn test_tool_step_placeholders_become_cmake_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("ir");
        let td = root.join("third_party/td");
        let tool = root.join("tools/tblgen");
        std::fs::create_dir_all(root.join("include")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(td.join("include")).unwrap();
        std::fs::create_dir_all(tool.join("src")).unwrap();
        std::fs::write(root.join("include/a.td"), "").unwrap();
        std::fs::write(td.join("x.td"), "").unwrap();
        std::fs::write(root.join("src/ir.cpp"), "int ir() { return 0; }\n").unwrap();
        std::fs::write(tool.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
        std::fs::write(
            tool.join("cmod.toml"),
            "[package]\nname = \"llvm-tblgen\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"binary\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("cmod.toml"),
            concat!(
                "[package]\nname = \"ir\"\nversion = \"0.1.0\"\n\n",
                "[build]\ntype = \"static-lib\"\n\n",
                "[dependencies]\ntd = { path = \"third_party/td\" }\n\n",
                "[build-dependencies]\nllvm-tblgen = { path = \"tools/tblgen\" }\n\n",
                "[[generate]]\ntool = \"llvm-tblgen\"\n",
                "args = [\"-I\", \"{root}/include\", \"-I{dep:td}/include\", \"{inputs}\", ",
                "\"-o\", \"{output}\", \"-d\", \"{depfile}\", \"--gen={gen}\", \"{{lit}}\", ",
                "\"a b$c\", \"x$<CONFIG>\"]\n",
                "inputs = [\"include/a.td\", \"{dep:td}/x.td\"]\n",
                "outputs = [\"llvm/IR/a.inc\"]\ndepfile = true\n\n",
                "[[generate]]\ntool = \"llvm-tblgen\"\nargs = [\"{outputs}\"]\n",
                "outputs = [\"b.inc\", \"c.inc\"]\n",
            ),
        )
        .unwrap();
        let text = export(&root).unwrap();
        let (src, gen) = (
            "${CMAKE_CURRENT_SOURCE_DIR}",
            "${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/ir",
        );
        for line in [
            "add_executable(llvm-tblgen)\n".to_string(),
            "set(LLVM_TBLGEN_EXECUTABLE \"\" CACHE FILEPATH ".to_string(),
            "  set(_CMOD_LLVM_TBLGEN_COMMAND \"$<TARGET_FILE:llvm-tblgen>\")\n".to_string(),
            format!(
                "  COMMAND \"${{CMAKE_COMMAND}}\" -E make_directory \
                 \"{gen}/include/llvm/IR\" \"{gen}/steps\"\n"
            ),
            format!(
                "  COMMAND \"${{_CMOD_LLVM_TBLGEN_COMMAND}}\" \"-I\" \"{src}/include\" \
                 \"-I{src}/third_party/td/include\" \"{src}/include/a.td\" \
                 \"{src}/third_party/td/x.td\" \"-o\" \"{gen}/include/llvm/IR/a.inc\" \
                 \"-d\" \"{gen}/steps/1.d\" \"--gen={gen}/include\" \"{{lit}}\" \"a b\\$c\" \
                 \"x\\$<1:\\$><CONFIG>\"\n"
            ),
            format!(
                "  DEPENDS \"{src}/include/a.td\" \"{src}/third_party/td/x.td\" \
                 \"${{_CMOD_LLVM_TBLGEN_DEPENDS}}\"\n"
            ),
            format!("  DEPFILE \"{gen}/steps/1.d\"\n"),
            format!(
                "  OUTPUT \"{gen}/include/b.inc\" \"{gen}/include/c.inc\"\n  COMMAND \
                 \"${{CMAKE_COMMAND}}\" -E make_directory \"{gen}/include\"\n  COMMAND \
                 \"${{_CMOD_LLVM_TBLGEN_COMMAND}}\" \"{gen}/include/b.inc\" \
                 \"{gen}/include/c.inc\"\n  DEPENDS \"${{_CMOD_LLVM_TBLGEN_DEPENDS}}\"\n"
            ),
            format!(
                "add_custom_target(cmod_steps_ir DEPENDS \"{gen}/include/llvm/IR/a.inc\" \
                 \"{gen}/include/b.inc\" \"{gen}/include/c.inc\")\n"
            ),
            "add_dependencies(ir cmod_steps_ir)\n".to_string(),
            format!("target_include_directories(ir PUBLIC \"{gen}/include\" include)\n"),
        ] {
            assert!(text.contains(&line), "{line}\n---\n{text}");
        }
        assert_eq!(text.matches("add_executable(llvm-tblgen)").count(), 1);
        assert!(!text.contains("target_link_libraries(ir PUBLIC td llvm-tblgen"));
    }

    /// Write a `type = "binary"` package `name` in `dir` with
    /// `[dependencies]` `deps`.
    fn write_tool(dir: &Path, name: &str, deps: &str) {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [build]\ntype = \"binary\"\n\n[dependencies]\n{deps}"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
    }

    /// Give the package in `dir` a step that runs `tool` (in `../<tool>`).
    fn add_step(dir: &Path, tool: &str) {
        let manifest = std::fs::read_to_string(dir.join("cmod.toml")).unwrap();
        std::fs::write(
            dir.join("cmod.toml"),
            format!(
                "{manifest}\n[build-dependencies]\n{tool} = {{ path = \"../{tool}\" }}\n\n\
                 [[generate]]\ntool = \"{tool}\"\nargs = [\"{{output}}\"]\noutputs = [\"t.h\"]\n"
            ),
        )
        .unwrap();
    }

    /// A library only a tool's host closure reaches (LLVM's tblgen links
    /// Support) is left out of `all`: with `<TOOL>_EXECUTABLE` set, a cross
    /// build must not compile it for the target. Built natively, the tool
    /// still pulls it in through `target_link_libraries`.
    #[test]
    fn test_a_tools_own_libraries_are_left_out_of_all() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_package(&tmp.path().join("mklib"), "mklib", "");
        write_tool(
            &tmp.path().join("mkinc"),
            "mkinc",
            "mklib = { path = \"../mklib\" }\n",
        );
        let calc = tmp.path().join("calc");
        write_package(&calc, "calc", "");
        add_step(&calc, "mkinc");
        let text = export(&calc).unwrap();
        assert!(
            text.contains("set_target_properties(mklib PROPERTIES EXCLUDE_FROM_ALL ON)\n"),
            "{text}"
        );
        assert!(
            text.contains("target_link_libraries(mkinc PUBLIC mklib)\n"),
            "{text}"
        );
        assert!(
            !text.contains("set_target_properties(calc PROPERTIES EXCLUDE_FROM_ALL"),
            "{text}"
        );
    }

    /// A library a tool reaches first and the target side reaches later
    /// (`a`'s tool links `z`, which `app` also links) is built for the
    /// target, and so is everything it links; a library only the tool
    /// links stays out of `all`.
    #[test]
    fn test_a_library_the_target_also_links_stays_in_all() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_package(&tmp.path().join("zz"), "zz", "");
        write_package(&tmp.path().join("z"), "z", "zz = { path = \"../zz\" }\n");
        write_package(&tmp.path().join("h"), "h", "");
        write_tool(
            &tmp.path().join("t"),
            "t",
            "h = { path = \"../h\" }\nz = { path = \"../z\" }\n",
        );
        let a = tmp.path().join("a");
        write_package(&a, "a", "");
        add_step(&a, "t");
        let app = tmp.path().join("app");
        write_package(
            &app,
            "app",
            "a = { path = \"../a\" }\nz = { path = \"../z\" }\n",
        );
        let text = export(&app).unwrap();
        assert!(
            text.contains("set_target_properties(h PROPERTIES EXCLUDE_FROM_ALL ON)\n"),
            "{text}"
        );
        for name in ["app", "a", "z", "zz"] {
            assert!(
                !text.contains(&format!(
                    "set_target_properties({name} PROPERTIES EXCLUDE_FROM_ALL"
                )),
                "{name}\n---\n{text}"
            );
        }
    }

    /// A step's tool must be a binary, as `cmod build` says.
    #[test]
    fn test_a_tool_that_is_not_a_binary_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_package(&tmp.path().join("mkinc"), "mkinc", "");
        let calc = tmp.path().join("calc");
        write_package(&calc, "calc", "");
        let manifest = std::fs::read_to_string(calc.join("cmod.toml")).unwrap();
        std::fs::write(
            calc.join("cmod.toml"),
            format!(
                "{manifest}\n[build-dependencies]\nmkinc = {{ path = \"../mkinc\" }}\n\n\
                 [[generate]]\ntool = \"mkinc\"\nargs = [\"{{output}}\"]\noutputs = [\"t.h\"]\n"
            ),
        )
        .unwrap();
        let err = export(&calc).unwrap_err().to_string();
        assert!(
            err.contains("only a `type = \"binary\"` package can be a tool"),
            "{err}"
        );
    }
}
