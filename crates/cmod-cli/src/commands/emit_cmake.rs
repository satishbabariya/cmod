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

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use cmod_build::runner;
use cmod_core::cfg::CfgContext;
use cmod_core::config::Config;
use cmod_core::configure::ConfigValue;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::Manifest;
use cmod_core::shell::Shell;
use cmod_core::types::{BuildType, ModuleUnitKind};
use cmod_workspace::WorkspaceManager;

use super::common::{detect_include_dirs, locked_checkout_on_disk, BuildPackages, FeaturePlan};

/// Run `cmod emit-cmake`.
pub fn run(shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = Config::load(&cwd)?;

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
        graph.add(root, true, shell)?;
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
    /// Directories of the packages it depends on.
    deps: Vec<PathBuf>,
    /// Its `[[generate]]` headers, for CMake's `configure_file`.
    generated: Vec<GeneratedHeader>,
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
    packages: Vec<Package>,
    index: HashMap<PathBuf, usize>,
    taken: HashMap<String, usize>,
}

impl<'a> PackageGraph<'a> {
    fn new(root: &'a Config, lockfile: Option<&'a Lockfile>) -> Result<Self, CmodError> {
        let cfg = super::build::build_cfg_context(root, &[], false);
        let packages = BuildPackages::on_disk(root, &cfg, lockfile)?;
        let features = FeaturePlan::new(root, &cfg, &packages)?;
        Ok(PackageGraph {
            root,
            cfg,
            features,
            lockfile,
            packages: Vec::new(),
            index: HashMap::new(),
            taken: HashMap::new(),
        })
    }

    /// Add the package in `dir` and, first, everything it depends on.
    /// `top` marks the package or workspace member being exported, which
    /// keeps its own build type; dependencies are linked in, so they are
    /// libraries.
    fn add(&mut self, dir: &Path, top: bool, shell: &Shell) -> Result<(), CmodError> {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        match self.index.get(&dir) {
            Some(&usize::MAX) => {
                return Err(CmodError::CircularDependency {
                    cycle: format!("{} (path dependencies)", dir.display()),
                })
            }
            Some(_) => return Ok(()),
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

        // A tool step cannot be exported yet (ADR 0006): turning the tool
        // into a library, or dropping the step, would export a tree that
        // does not build.
        if let Some(ref config) = config {
            reject_tool_steps(&config.manifest)?;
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
                    self.add(&dep_dir, false, shell)?;
                    deps.push(dep_dir.canonicalize().unwrap_or(dep_dir));
                }
            }
        }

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
        if let Some(config) = config.as_ref().filter(|c| {
            !c.manifest.generate.is_empty()
                && c.manifest.target.values().any(|t| t.configure.is_some())
        }) {
            shell.warn(format!(
                "{}: [[generate]] headers are configured with the [configure] values of this \
                 host's debug build ({}); CMake gets no conditions for the \
                 [target.*.configure] blocks",
                config.manifest.package.name,
                self.cfg.triple()
            ));
        }
        let package = self.describe(&dir, config.as_ref(), top, deps)?;
        let slot = self.packages.len();
        self.packages.push(package);
        self.index.insert(dir, slot);
        Ok(())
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
        let checkout =
            locked_checkout_on_disk(pkg, &self.root.root.join("vendor"), &self.root.deps_dir());
        if checkout.is_none() {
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
        top: bool,
        deps: Vec<PathBuf>,
    ) -> Result<Package, CmodError> {
        let name = config
            .map(|c| c.manifest.package.name.clone())
            .unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "dep".to_string())
            });
        let target = self.unique_target(&name);

        let Some(config) = config else {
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
                deps,
                generated: Vec::new(),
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
        let kind = if module_units.is_empty() && sources.is_empty() && assembly.is_empty() {
            TargetKind::Interface
        } else {
            match build_type {
                BuildType::SharedLib => TargetKind::Shared,
                BuildType::Binary if top => TargetKind::Executable,
                _ => TargetKind::Static,
            }
        };

        Ok(Package {
            target,
            dir: dir.to_path_buf(),
            kind,
            module_units,
            sources,
            assembly,
            include_dirs: detect_include_dirs(dir, &build),
            extra_flags: build.extra_flags.clone(),
            deps,
            generated: generated_headers(config, &cfg)?,
        })
    }

    /// `name` as a CMake target name, unlike any target before it.
    fn unique_target(&mut self, name: &str) -> String {
        let base: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_.+-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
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
        for package in &self.packages {
            out.push('\n');
            self.render_package(&mut out, package, &targets);
        }
        out
    }

    fn render_package(&self, out: &mut String, p: &Package, targets: &BTreeMap<&Path, &str>) {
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
        let dirs: Vec<String> = (!p.generated.is_empty())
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
        let deps: Vec<&str> = p
            .deps
            .iter()
            .filter_map(|d| targets.get(d.as_path()).copied())
            .collect();
        if !deps.is_empty() {
            let link = if p.kind == TargetKind::Interface {
                "INTERFACE"
            } else {
                "PUBLIC"
            };
            out.push_str(&format!(
                "target_link_libraries({} {} {})\n",
                p.target,
                link,
                deps.join(" ")
            ));
        }
    }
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
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let shown = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .strip_prefix(&root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf());
    let text = shown.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        ".".to_string()
    } else {
        cmake_quote(&text)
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
    if config.manifest.generate.is_empty() {
        return Ok(Vec::new());
    }
    let vars = config.manifest.effective_configure(cfg)?;
    let mut headers = Vec::new();
    for entry in &config.manifest.templates() {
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

/// The error for the first `[[generate]]` step of `manifest` that runs a
/// tool, if it has one: `cmod build` runs them (ADR 0006), and this version
/// cannot export them to CMake yet.
fn reject_tool_steps(manifest: &cmod_core::manifest::Manifest) -> Result<(), CmodError> {
    match manifest.tool_steps().next() {
        None => Ok(()),
        Some((index, step)) => Err(CmodError::Other(format!(
            "{}: {} runs the tool `{}`: `cmod emit-cmake` cannot export [[generate]] steps \
             with `tool` yet (ADR 0006); `cmod build` runs them",
            manifest.package.name,
            step.label(index),
            step.tool
        ))),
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
        let result = graph.add(&tmp.path().join("a"), true, &shell);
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
        graph.add(&root, true, &shell).unwrap();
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
        graph.add(&root, true, &shell).unwrap();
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
        let err = graph.add(&root, true, &shell).unwrap_err().to_string();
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
        graph.add(&root, true, &shell).unwrap();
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
}
