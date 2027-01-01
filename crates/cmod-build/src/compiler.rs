use std::path::{Path, PathBuf};
use std::process::Command;

use cmod_core::error::CmodError;
use cmod_core::types::{Artifact, OptimizationLevel, Profile};

use crate::depfile;

/// A command from [`CompilerBackend::scan_command`].
pub struct ScanCommand {
    pub command: Command,
    /// The file the P1689 JSON is written to, or `None` for stdout.
    pub p1689_file: Option<PathBuf>,
}

/// Abstraction over a C++ compiler backend.
///
/// Implemented by [`ClangBackend`] (reference), [`GccBackend`], and
/// [`MsvcBackend`].
pub trait CompilerBackend: Send + Sync {
    /// The command that scans `source` for the modules it imports, run with
    /// the flags this backend compiles with, so include paths and macros
    /// decide which `import`s count. It writes P1689 JSON and lists the
    /// headers it read in `depfile` (Make syntax). `as_module` marks a module
    /// interface or partition whose extension does not say so.
    ///
    /// `None` when this backend has no such scanner; imports then come from
    /// the source text.
    fn scan_command(&self, source: &Path, depfile: &Path, as_module: bool) -> Option<ScanCommand> {
        let _ = (source, depfile, as_module);
        None
    }

    /// The arguments that run the scanner of [`CompilerBackend::scan_command`]
    /// to check it is there: `--version`, which `cl` does not take (it runs
    /// with none, printing its banner).
    fn scan_probe_args(&self) -> &'static [&'static str] {
        &["--version"]
    }

    /// The commands that build `unit`, in the order they run: what
    /// [`CompilerBackend::compile`] runs, and what `compile_commands.json`
    /// lists (the first command, the one that reads the source). Building
    /// them has no side effects.
    ///
    /// Fails for a unit this backend cannot build: a `.asm` file under
    /// Clang or GCC, a `.S` or `.s` file under MSVC, or MSVC without
    /// `ml64.exe` next to `cl.exe` (ADR 0005).
    fn unit_commands(&self, unit: &CompileUnit<'_>) -> Result<Vec<UnitCommand>, CmodError>;

    /// Build `unit`: prepare its side files (remove a stale dependency
    /// file, write GCC's module mapper), then run
    /// [`CompilerBackend::unit_commands`] as they are.
    fn compile(&self, unit: &CompileUnit<'_>) -> Result<(), CmodError>;

    /// Link object files into a final artifact. An executable or a shared
    /// library also links `libs` after every input (ADR 0007); a static
    /// library ignores them.
    fn link(
        &self,
        objects: &[&Path],
        output: &Path,
        artifact: &Artifact,
        libs: &LinkLibs,
    ) -> Result<(), CmodError>;

    /// Which compiler family this backend drives.
    fn kind(&self) -> cmod_core::types::Compiler;

    /// Path to the compiler executable (for compile_commands.json).
    fn compiler_path(&self) -> &Path;

    /// Detected compiler version string (e.g. `"18.1.8"`). Seeds cache keys.
    fn version(&self) -> String;

    /// The configured C++ standard (e.g. `"20"`).
    fn cxx_standard(&self) -> &str;

    /// The configured target triple, if any.
    fn target(&self) -> Option<&str>;

    /// The triple this compiler builds for when it is given none: the
    /// host's, for a native toolchain (ADR 0006). Clang's
    /// `-print-target-triple` and GCC's `-dumpmachine`, without the
    /// configured target; for MSVC, the `Host<arch>` directory `cl.exe` is
    /// in ([`crate::host::msvc_cl_arches`]). `None` when the compiler
    /// cannot be asked or does not say.
    fn default_triple(&self) -> Option<String> {
        None
    }

    /// Flags common to all compilations (compile_commands.json, diagnostics).
    fn common_flags(&self) -> Vec<String>;

    /// Deterministic description of every configuration input that affects
    /// codegen. Hashed into incremental-build state and cache keys.
    fn fingerprint(&self) -> String;

    /// What the keys of a unit compiled from `source` hash besides
    /// [`CompilerBackend::fingerprint`]: its incremental-build record and
    /// its cache key. Set when this backend now compiles such a unit
    /// differently from an earlier cmod with the same fingerprint, so an
    /// object that earlier compile left is not reused. `None`, which leaves
    /// the keys as they were, for every other unit.
    fn key_salt(&self, source: &Path) -> Option<&'static str> {
        let _ = source;
        None
    }

    /// File extension of this compiler's BMI artifacts (without the dot).
    /// Clang emits `.pcm`, MSVC `.ifc`, GCC `.gcm`. `BuildPlan::from_graph`
    /// consumes this to shape interface/partition output paths.
    fn bmi_extension(&self) -> &'static str {
        "pcm"
    }

    /// Build the command that compiles and links one test binary in a single
    /// driver call (`cmod test`). May write side files next to
    /// `test.output`, such as GCC's module mapper.
    fn test_binary_command(&self, test: &TestBinary<'_>) -> Result<Command, CmodError> {
        Err(CmodError::TestFailed {
            reason: format!(
                "cannot build {}: `cmod test` does not support compiler = \"{}\" yet",
                test.source.display(),
                self.kind()
            ),
        })
    }

    /// Flags that instrument code for `cmod test --coverage`
    /// ([`coverage_flags`]), or `None` when cmod cannot produce a coverage
    /// report for this backend.
    fn coverage_flags(&self) -> Option<Vec<String>> {
        coverage_flags(&self.kind())
    }

    /// Headers the last successful compile of `source` into `obj_output`
    /// read, from the dependency file the compile wrote next to the object.
    /// `None` when there is no such file (it was compiled elsewhere, or the
    /// compiler did not write one): callers must then treat the header set
    /// as unknown, never as empty.
    fn included_headers(&self, source: &Path, obj_output: &Path) -> Option<Vec<PathBuf>> {
        let content = std::fs::read_to_string(depfile::depfile_path(obj_output, "d")).ok()?;
        let cwd = std::env::current_dir().ok()?;
        Some(depfile::header_list(
            source,
            depfile::parse_make_depfile(&content),
            &cwd,
        ))
    }
}

/// `/sourceDependencies <obj>.json`: MSVC's list of the files a compile read.
fn msvc_source_dependencies_args(obj_output: &Path) -> [String; 2] {
    [
        "/sourceDependencies".to_string(),
        depfile::depfile_path(obj_output, "json")
            .display()
            .to_string(),
    ]
}

/// `-MD -MF <obj>.d` for Clang and GCC.
fn depfile_args(obj_output: &Path) -> [String; 3] {
    [
        "-MD".to_string(),
        "-MF".to_string(),
        depfile::depfile_path(obj_output, "d").display().to_string(),
    ]
}

/// [`depfile_args`] for a compile about to run: removes the depfile an
/// earlier compile left first, so a compile that writes none can never
/// report stale headers.
fn make_depfile_args(obj_output: &Path) -> [String; 3] {
    remove_depfile(obj_output);
    depfile_args(obj_output)
}

/// Remove the depfile an earlier compile of `obj_output` left.
fn remove_depfile(obj_output: &Path) {
    let _ = std::fs::remove_file(depfile::depfile_path(obj_output, "d"));
}

/// The language of an assembly source (ADR 0005), from its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AsmLanguage {
    /// `.S` (preprocessed) or `.s`, assembled by the C compiler driver.
    /// Shown as `"asm"`.
    Asm,
    /// `.asm`, MASM, assembled by MSVC's `ml64`. Shown as `"masm"`.
    Masm,
}

impl AsmLanguage {
    /// The language of `path`, or `None` when it is not an assembly source.
    pub fn of(path: &Path) -> Option<Self> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("S" | "s") => Some(AsmLanguage::Asm),
            Some("asm") => Some(AsmLanguage::Masm),
            _ => None,
        }
    }
}

/// What one build step compiles.
#[derive(Debug, Clone, Copy)]
pub enum UnitKind<'a> {
    /// A module interface or partition, which also writes `bmi`.
    Interface { bmi: &'a Path },
    /// A module implementation unit, or a C or C++ unit that is not a
    /// module.
    Implementation,
    /// An assembly source (ADR 0005).
    Assembly,
}

/// One unit for [`CompilerBackend::unit_commands`] and
/// [`CompilerBackend::compile`].
#[derive(Debug, Clone, Copy)]
pub struct CompileUnit<'a> {
    pub source: &'a Path,
    pub kind: UnitKind<'a>,
    /// The object file it writes.
    pub obj: &'a Path,
    /// BMIs it may import, as `(module name, BMI path)`, passed in this
    /// order.
    pub bmis: &'a [(&'a str, &'a Path)],
}

/// One command of a unit's build: a program and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl UnitCommand {
    fn new(program: &Path, args: Vec<String>) -> Self {
        UnitCommand {
            program: program.to_path_buf(),
            args,
        }
    }

    /// The whole command line, program first, as `compile_commands.json`
    /// writes it.
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.program.display().to_string())
            .chain(self.args.iter().cloned())
            .collect()
    }

    /// A [`Command`] that runs it.
    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        command
    }
}

/// `flags` less those `drop` matches. `-Xclang`, `-Xassembler` and
/// `-Xpreprocessor` go together with the token after them when `drop`
/// matches that token, so the option never applies to whatever follows.
fn filter_flags(flags: &[String], drop: impl Fn(&str) -> bool) -> Vec<String> {
    let mut kept = Vec::with_capacity(flags.len());
    let mut i = 0;
    while i < flags.len() {
        let flag = &flags[i];
        let pairs = matches!(flag.as_str(), "-Xclang" | "-Xassembler" | "-Xpreprocessor");
        if pairs && i + 1 < flags.len() {
            if !drop(&flags[i + 1]) {
                kept.extend([flag.clone(), flags[i + 1].clone()]);
            }
            i += 2;
            continue;
        }
        if !drop(flag) {
            kept.push(flag.clone());
        }
        i += 1;
    }
    kept
}

/// Whether `source` is a C unit (`.c`), which Clang and GCC compile as C.
fn is_c_source(source: &Path) -> bool {
    source.extension().and_then(|e| e.to_str()) == Some("c")
}

/// The flags of a C unit under Clang and GCC: the C++ standard and module
/// options go, which covers GCC's `-fmodules-ts` (`-std=c17 -x c` follow).
fn c_flags(flags: &[String]) -> Vec<String> {
    filter_flags(flags, |f| {
        f.starts_with("-std=c++") || f.starts_with("-fmodule")
    })
}

/// The flags of an assembly unit under Clang and GCC (ADR 0005): those of
/// a C unit less any `-std=`, `-stdlib=` and module option (`-fmodule*`,
/// which covers GCC's `-fmodules-ts`).
fn asm_flags(flags: &[String]) -> Vec<String> {
    filter_flags(flags, |f| {
        f.starts_with("-std=") || f.starts_with("-stdlib=") || f.starts_with("-fmodule")
    })
}

/// The include directories and defines among `flags`, for ml64: entries of
/// the forms `-I<dir>`, `/I<dir>`, `-D<def>` and `/D<def>`, which is how
/// cmod writes its own (generated and `include_dirs` directories,
/// `include/`, dependencies, `CMOD_FEATURE_*`). Every other entry is a cl
/// option, which ml64 is not given: the third list.
pub fn masm_flags(flags: &[String]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut includes, mut defines, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for flag in flags {
        let value = |prefix: char| {
            flag.strip_prefix('-')
                .or_else(|| flag.strip_prefix('/'))
                .and_then(|f| f.strip_prefix(prefix))
                .filter(|v| !v.is_empty())
        };
        if let Some(dir) = value('I') {
            includes.push(dir.to_string());
        } else if let Some(def) = value('D') {
            defines.push(def.to_string());
        } else {
            others.push(flag.clone());
        }
    }
    (includes, defines, others)
}

/// The error for a unit a backend cannot assemble.
fn cannot_assemble(source: &Path, compiler: &str, why: &str) -> CmodError {
    CmodError::BuildFailed {
        reason: format!(
            "cannot assemble {} with {}: {}",
            source.display(),
            compiler,
            why
        ),
    }
}

/// Run `command` for `source`, failing with `what` and the program's
/// output when it fails.
fn run_unit_command(command: &UnitCommand, what: impl FnOnce() -> String) -> Result<(), CmodError> {
    let status = command
        .command()
        .status()
        .map_err(|e| CmodError::BuildFailed {
            reason: format!("failed to run {}: {}", command.program.display(), e),
        })?;
    if !status.success() {
        return Err(CmodError::BuildFailed { reason: what() });
    }
    Ok(())
}

/// One test binary for [`CompilerBackend::test_binary_command`].
pub struct TestBinary<'a> {
    /// The test source file.
    pub source: &'a Path,
    /// Where the linked test executable goes.
    pub output: &'a Path,
    /// BMIs the test may import, as `(module name, BMI path)`.
    pub bmis: &'a [(String, PathBuf)],
    /// Flags passed through as-is, in order: include dirs, test framework,
    /// `[test] extra_flags`, sanitizers, coverage.
    pub flags: &'a [String],
    /// Objects and archives linked into the test.
    pub objects: &'a [PathBuf],
    /// System libraries and frameworks linked after them (ADR 0007).
    pub libs: &'a LinkLibs,
}

/// The system libraries and Apple frameworks a link adds after its inputs
/// (ADR 0007): a package's own `system_libs` and `frameworks`, then its
/// dependencies', each name once, where it first appears. The names were
/// checked when the manifests loaded
/// ([`cmod_core::manifest::check_link_name`]), so none is an option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkLibs {
    pub system_libs: Vec<String>,
    pub frameworks: Vec<String>,
}

impl LinkLibs {
    /// The lists of a package's `[build]` (its effective build), each name
    /// once.
    pub fn new(system_libs: &[String], frameworks: &[String]) -> Self {
        let mut libs = LinkLibs::default();
        libs.merge(&LinkLibs {
            system_libs: system_libs.to_vec(),
            frameworks: frameworks.to_vec(),
        });
        libs
    }

    /// Add `other`'s names after these, skipping those already here.
    pub fn merge(&mut self, other: &LinkLibs) {
        for name in &other.system_libs {
            if !self.system_libs.contains(name) {
                self.system_libs.push(name.clone());
            }
        }
        for name in &other.frameworks {
            if !self.frameworks.contains(name) {
                self.frameworks.push(name.clone());
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.system_libs.is_empty() && self.frameworks.is_empty()
    }

    /// link.exe's arguments: `<name>.lib` for each library (a name that
    /// already ends in `.lib` as it is). Frameworks never apply.
    pub fn msvc_args(&self) -> Vec<String> {
        self.system_libs
            .iter()
            .map(|name| {
                if name.to_ascii_lowercase().ends_with(".lib") {
                    name.clone()
                } else {
                    format!("{}.lib", name)
                }
            })
            .collect()
    }
}

/// Whether `target` (the host when `None`) is an Apple platform, whose
/// links take `-framework` (ADR 0007): its triple's vendor is `apple`.
pub fn targets_apple(target: Option<&str>) -> bool {
    match target {
        Some(triple) => triple.split('-').nth(1) == Some("apple"),
        None => cfg!(target_vendor = "apple"),
    }
}

/// LTO mode for link-time optimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LtoMode {
    /// ThinLTO — faster link times, good optimization.
    #[default]
    Thin,
    /// Full LTO — slower but maximum optimization.
    Full,
}

/// Compiler-agnostic configuration for constructing a backend.
///
/// Carries every knob that affects codegen so backends can be built through
/// [`make_backend`] without poking concrete fields afterwards.
#[derive(Debug, Clone, Default)]
pub struct BackendConfig {
    /// C++ standard (e.g., "20", "23").
    pub cxx_standard: String,
    /// Build profile.
    pub profile: Profile,
    /// Standard library (e.g., "libc++", "libstdc++").
    pub stdlib: Option<String>,
    /// Sysroot path for cross-compilation.
    pub sysroot: Option<PathBuf>,
    /// Target triple.
    pub target: Option<String>,
    /// Additional flags (includes, defines, user extra_flags).
    pub extra_flags: Vec<String>,
    /// Enable LTO.
    pub lto: bool,
    /// LTO mode.
    pub lto_mode: LtoMode,
    /// Explicit optimization level (overrides profile-based defaults).
    pub optimization: Option<OptimizationLevel>,
    /// The compiler driver, instead of `CXX` (or the family's driver on
    /// `PATH`): `HOST_CXX` for a host build (ADR 0006 section 5). Not part
    /// of [`CompilerBackend::fingerprint`]; the incremental record hashes
    /// the driver's path and version, and cache keys its version.
    pub compiler_path: Option<PathBuf>,
    /// Clang's dependency scanner, instead of `SCAN_DEPS` (or the one
    /// beside the driver): `HOST_SCAN_DEPS` for a host build (ADR 0006
    /// section 5). Other families have no separate scanner and ignore it.
    pub scan_deps_path: Option<PathBuf>,
}

/// Flags that instrument code for `cmod test --coverage` with `compiler`, or
/// `None` when cmod cannot produce a coverage report with it.
pub fn coverage_flags(compiler: &cmod_core::types::Compiler) -> Option<Vec<String>> {
    match compiler {
        cmod_core::types::Compiler::Clang => Some(vec![
            "-fprofile-instr-generate".to_string(),
            "-fcoverage-mapping".to_string(),
        ]),
        _ => None,
    }
}

/// Construct a compiler backend for the requested compiler family.
pub fn make_backend(
    kind: cmod_core::types::Compiler,
    config: &BackendConfig,
) -> Result<Box<dyn CompilerBackend>, CmodError> {
    match kind {
        cmod_core::types::Compiler::Clang => Ok(Box::new(ClangBackend::from_config(config))),
        cmod_core::types::Compiler::Gcc => Ok(Box::new(GccBackend::from_config(config))),
        cmod_core::types::Compiler::Msvc => Ok(Box::new(MsvcBackend::from_config(config))),
    }
}

/// Clang/LLVM compiler backend.
pub struct ClangBackend {
    /// Path to the clang++ executable.
    pub clang_path: PathBuf,
    /// Path to clang-scan-deps executable.
    pub scan_deps_path: PathBuf,
    /// C++ standard (e.g., "20", "23").
    pub cxx_standard: String,
    /// Standard library (e.g., "libc++", "libstdc++").
    pub stdlib: Option<String>,
    /// Target triple.
    pub target: Option<String>,
    /// Build profile.
    pub profile: Profile,
    /// Additional flags.
    pub extra_flags: Vec<String>,
    /// Sysroot path for cross-compilation.
    pub sysroot: Option<PathBuf>,
    /// Enable LTO (link-time optimization).
    pub lto: bool,
    /// LTO mode: "thin" (default) or "full".
    pub lto_mode: LtoMode,
    /// Explicit optimization level (overrides profile-based defaults).
    pub optimization: Option<OptimizationLevel>,
}

impl ClangBackend {
    /// Create a new Clang backend with default paths.
    pub fn new(cxx_standard: &str, profile: Profile) -> Self {
        let clang_path = std::env::var_os("CXX")
            .map(PathBuf::from)
            .unwrap_or_else(|| find_executable("clang++"));
        let scan_deps_path = std::env::var_os("SCAN_DEPS")
            .map(PathBuf::from)
            .unwrap_or_else(|| scanner_for(&clang_path));
        ClangBackend {
            clang_path,
            scan_deps_path,
            cxx_standard: cxx_standard.to_string(),
            stdlib: None,
            target: None,
            profile,
            extra_flags: Vec::new(),
            sysroot: None,
            lto: false,
            lto_mode: LtoMode::default(),
            optimization: None,
        }
    }

    /// Create a Clang backend from a full [`BackendConfig`].
    pub fn from_config(config: &BackendConfig) -> Self {
        let mut backend = ClangBackend::new(&config.cxx_standard, config.profile);
        if let Some(driver) = &config.compiler_path {
            // `SCAN_DEPS` goes with `CXX`: another driver gets its own
            // scanner.
            backend.clang_path = driver.clone();
            backend.scan_deps_path = scanner_for(driver);
        }
        if let Some(scanner) = &config.scan_deps_path {
            backend.scan_deps_path = scanner.clone();
        }
        backend.stdlib = config.stdlib.clone();
        backend.sysroot = config.sysroot.clone();
        backend.target = config.target.clone();
        backend.extra_flags = config.extra_flags.clone();
        backend.lto = config.lto;
        backend.lto_mode = config.lto_mode;
        backend.optimization = config.optimization;
        backend
    }

    /// Query the compiler for its version string (e.g. `"18.1.8"`).
    ///
    /// Used to seed the cache key so that PCMs produced by different Clang
    /// majors don't collide in the on-disk cache (PCM format is not
    /// compatible across versions).
    pub fn detect_version(&self) -> String {
        let out = std::process::Command::new(&self.clang_path)
            .arg("--version")
            .output();
        let stdout = match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
            _ => return String::new(),
        };
        // First line is like: "Homebrew clang version 18.1.8" or
        // "Apple clang version 21.0.0 (clang-2100.0.123.102)".
        for token in stdout.split_whitespace() {
            if token.chars().next().is_some_and(|c| c.is_ascii_digit()) && token.contains('.') {
                return token.to_string();
            }
        }
        String::new()
    }

    /// Common flags used for all compilations.
    pub fn common_flags(&self) -> Vec<String> {
        let mut flags = vec![format!("-std=c++{}", self.cxx_standard)];

        if let Some(ref stdlib) = self.stdlib {
            flags.push(format!("-stdlib={}", stdlib));
        }

        if let Some(ref target) = self.target {
            flags.push(format!("--target={}", target));
        }

        if let Some(ref sysroot) = self.sysroot {
            flags.push(format!("--sysroot={}", sysroot.display()));
        }

        // Use explicit optimization level if set, otherwise derive from profile
        match self.optimization {
            Some(OptimizationLevel::Debug) => {
                flags.push("-g".to_string());
                flags.push("-O0".to_string());
            }
            Some(OptimizationLevel::Release) => {
                flags.push("-O2".to_string());
                flags.push("-DNDEBUG".to_string());
            }
            Some(OptimizationLevel::Size) => {
                flags.push("-Os".to_string());
                flags.push("-DNDEBUG".to_string());
            }
            Some(OptimizationLevel::Speed) => {
                flags.push("-O3".to_string());
                flags.push("-DNDEBUG".to_string());
            }
            None => match self.profile {
                Profile::Debug => {
                    flags.push("-g".to_string());
                    flags.push("-O0".to_string());
                }
                Profile::Release => {
                    flags.push("-O2".to_string());
                    flags.push("-DNDEBUG".to_string());
                }
            },
        }

        if self.lto {
            match self.lto_mode {
                LtoMode::Thin => flags.push("-flto=thin".to_string()),
                LtoMode::Full => flags.push("-flto=full".to_string()),
            }
        }

        flags.extend(self.extra_flags.clone());
        flags
    }
}

impl CompilerBackend for ClangBackend {
    fn scan_command(&self, source: &Path, depfile: &Path, as_module: bool) -> Option<ScanCommand> {
        let mut command = Command::new(&self.scan_deps_path);
        command
            .args(["--format=p1689", "--"])
            .arg(&self.clang_path)
            .args(self.common_flags());
        // Interfaces not named `.cppm` compile with `-x c++-module`.
        if as_module {
            command.args(["-x", "c++-module"]);
        }
        command
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(depfile.with_extension("o"))
            .arg("-MD")
            .arg("-MF")
            .arg(depfile);
        Some(ScanCommand {
            command,
            p1689_file: None,
        })
    }

    fn unit_commands(&self, unit: &CompileUnit<'_>) -> Result<Vec<UnitCommand>, CmodError> {
        let fmodule_files = || {
            unit.bmis
                .iter()
                .map(|(name, path)| format!("-fmodule-file={}={}", name, path.display()))
        };
        let source = unit.source.display().to_string();
        let obj = unit.obj.display().to_string();
        match unit.kind {
            UnitKind::Interface { bmi } => {
                // First pass: the BMI. For .cc/.cpp/.cxx files, clang does
                // not detect a module interface, so the language is given
                // with -x c++-module. This pass reads the headers.
                let mut precompile = self.common_flags();
                precompile.extend(fmodule_files());
                if !matches!(
                    unit.source.extension().and_then(|e| e.to_str()),
                    Some("cppm")
                ) {
                    precompile.extend(["-x".to_string(), "c++-module".to_string()]);
                }
                precompile.extend(depfile_args(unit.obj));
                precompile.extend([
                    "--precompile".to_string(),
                    "-o".to_string(),
                    bmi.display().to_string(),
                    source,
                ]);
                // Second pass: BMI to object. Dependency BMIs are still
                // needed for modules that import other modules. This pass
                // does not preprocess: include paths and macros in the
                // common flags go unused, and clang warned about each one
                // for every interface.
                let mut object = self.common_flags();
                object.extend(fmodule_files());
                object.extend([
                    "-Wno-unused-command-line-argument".to_string(),
                    "-c".to_string(),
                    "-o".to_string(),
                    obj,
                    bmi.display().to_string(),
                ]);
                Ok(vec![
                    UnitCommand::new(&self.clang_path, precompile),
                    UnitCommand::new(&self.clang_path, object),
                ])
            }
            UnitKind::Implementation => {
                let mut args = if is_c_source(unit.source) {
                    // Plain C: the C++ standard and module flags go, and the
                    // language is C.
                    let mut args = c_flags(&self.common_flags());
                    args.extend(["-std=c17", "-x", "c"].map(String::from));
                    args
                } else {
                    let mut args = self.common_flags();
                    args.extend(fmodule_files());
                    args
                };
                args.extend(depfile_args(unit.obj));
                args.extend(["-c".to_string(), "-o".to_string(), obj, source]);
                Ok(vec![UnitCommand::new(&self.clang_path, args)])
            }
            UnitKind::Assembly => match AsmLanguage::of(unit.source) {
                Some(AsmLanguage::Asm) => {
                    // Through the driver, with no -x: it picks the language
                    // from the extension, so Darwin keeps preprocessing .s.
                    let mut args = asm_flags(&self.common_flags());
                    // For a Linux target the driver hands a .s straight to
                    // the assembler, which reports -O and each -D as unused:
                    // an error under -Werror (ADR 0005).
                    if unit.source.extension().and_then(|e| e.to_str()) == Some("s") {
                        args.push("-Wno-unused-command-line-argument".to_string());
                    }
                    args.extend(["-c".to_string(), "-o".to_string(), obj, source]);
                    Ok(vec![UnitCommand::new(&self.clang_path, args)])
                }
                Some(AsmLanguage::Masm) => Err(cannot_assemble(
                    unit.source,
                    "clang",
                    "`.asm` files are MASM, which only MSVC's ml64 assembles",
                )),
                None => Err(cannot_assemble(
                    unit.source,
                    "clang",
                    "not an assembly source (.S, .s or .asm)",
                )),
            },
        }
    }

    fn compile(&self, unit: &CompileUnit<'_>) -> Result<(), CmodError> {
        let commands = self.unit_commands(unit)?;
        remove_depfile(unit.obj);
        for (i, command) in commands.iter().enumerate() {
            run_unit_command(command, || match (unit.kind, i) {
                (UnitKind::Interface { .. }, 0) => format!(
                    "failed to compile module interface: {}",
                    unit.source.display()
                ),
                (UnitKind::Interface { bmi }, _) => {
                    format!("failed to compile PCM to object: {}", bmi.display())
                }
                (UnitKind::Assembly, _) => {
                    format!("failed to assemble: {}", unit.source.display())
                }
                (UnitKind::Implementation, _) => {
                    format!("failed to compile: {}", unit.source.display())
                }
            })?;
        }
        Ok(())
    }

    fn kind(&self) -> cmod_core::types::Compiler {
        cmod_core::types::Compiler::Clang
    }

    fn compiler_path(&self) -> &Path {
        &self.clang_path
    }

    fn version(&self) -> String {
        self.detect_version()
    }

    fn cxx_standard(&self) -> &str {
        &self.cxx_standard
    }

    fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    fn default_triple(&self) -> Option<String> {
        crate::host::first_line_of(Command::new(&self.clang_path).arg("-print-target-triple"))
    }

    fn common_flags(&self) -> Vec<String> {
        ClangBackend::common_flags(self)
    }

    fn test_binary_command(&self, test: &TestBinary<'_>) -> Result<Command, CmodError> {
        // What the package's objects and BMIs must agree on with the test
        // (standard, standard library, target, sysroot), not
        // common_flags(): the profile and `[build]` flags do not reach
        // tests. The depfile lets an unchanged test skip its compile.
        let mut cmd = Command::new(&self.clang_path);
        cmd.arg(format!("-std=c++{}", self.cxx_standard));
        if let Some(ref stdlib) = self.stdlib {
            cmd.arg(format!("-stdlib={}", stdlib));
        }
        if let Some(ref target) = self.target {
            cmd.arg(format!("--target={}", target));
        }
        if let Some(ref sysroot) = self.sysroot {
            cmd.arg(format!("--sysroot={}", sysroot.display()));
        }
        cmd.args(
            test.bmis
                .iter()
                .map(|(name, path)| format!("-fmodule-file={}={}", name, path.display())),
        );
        cmd.args(test.flags);
        cmd.args(make_depfile_args(test.output));
        cmd.arg("-o").arg(test.output).arg(test.source);
        cmd.args(link_inputs(
            test.objects,
            test.libs,
            links_archives_in_order(self.target.as_deref()),
            targets_apple(self.target.as_deref()),
        ));
        Ok(cmd)
    }

    fn fingerprint(&self) -> String {
        format!(
            "clang|std={}|stdlib={}|target={}|sysroot={}|profile={:?}|lto={}:{:?}|opt={:?}|flags={}",
            self.cxx_standard,
            self.stdlib.as_deref().unwrap_or(""),
            self.target.as_deref().unwrap_or(""),
            self.sysroot
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            self.profile,
            self.lto,
            self.lto_mode,
            self.optimization,
            self.extra_flags.join(" "),
        )
    }

    fn link(
        &self,
        objects: &[&Path],
        output: &Path,
        artifact: &Artifact,
        libs: &LinkLibs,
    ) -> Result<(), CmodError> {
        let mut cmd = Command::new(&self.clang_path);
        cmd.args(self.common_flags());

        match artifact {
            Artifact::StaticLib { .. } => {
                // Use ar for static libs — filter out .a archives to prevent nesting
                let obj_only: Vec<&&Path> = objects
                    .iter()
                    .filter(|p| p.extension().and_then(|e| e.to_str()) != Some("a"))
                    .collect();
                // Skip ar for header-only packages with no object files
                if obj_only.is_empty() {
                    return Ok(());
                }
                // Remove existing archive to avoid stale objects from prior builds
                let _ = std::fs::remove_file(output);
                let status = Command::new("ar")
                    .arg("rcs")
                    .arg(output)
                    .args(obj_only)
                    .status()
                    .map_err(|e| CmodError::BuildFailed {
                        reason: format!("failed to run ar: {}", e),
                    })?;

                if !status.success() {
                    return Err(CmodError::BuildFailed {
                        reason: "ar failed to create static library".to_string(),
                    });
                }
                return Ok(());
            }
            Artifact::SharedLib { .. } => {
                cmd.arg("-shared");
            }
            _ => {}
        }

        cmd.arg("-o").arg(output);
        cmd.args(link_inputs(
            objects,
            libs,
            links_archives_in_order(self.target.as_deref()),
            targets_apple(self.target.as_deref()),
        ));

        let status = cmd.status().map_err(|e| CmodError::BuildFailed {
            reason: format!("linker failed: {}", e),
        })?;

        if !status.success() {
            return Err(CmodError::BuildFailed {
                reason: "linking failed".to_string(),
            });
        }

        Ok(())
    }
}

/// Whether the linker a GCC-style driver runs for `target` (the host when
/// `None`) reads static archives once, left to right: GNU ld and gold do,
/// so an archive is searched only for symbols the inputs before it left
/// undefined. Apple's ld64 and the MSVC-style linkers search every archive
/// for every undefined symbol, and ld64 does not take `--start-group`.
fn links_archives_in_order(target: Option<&str>) -> bool {
    match target {
        Some(triple) => {
            let triple = triple.to_ascii_lowercase();
            !(triple.contains("apple")
                || triple.contains("darwin")
                || triple.contains("macos")
                || triple.contains("ios")
                || triple.contains("msvc"))
        }
        None => !(cfg!(target_vendor = "apple") || cfg!(target_env = "msvc")),
    }
}

/// A GCC-style driver's link inputs: `objects` in order, then `-l<name>`
/// for each of `libs`' system libraries, then, when `apple`,
/// `-framework <name>` for each framework (ADR 0007).
///
/// When `in_order` (see [`links_archives_in_order`]) and there are two or
/// more static archives and system libraries in all, they are wrapped in
/// `-Wl,--start-group` ... `-Wl,--end-group`, from the first to the last.
/// Dependency archives are collected dependencies first, so without the
/// group GNU ld leaves a symbol undefined that only an earlier archive needs
/// from a later one (#184); a system library that an archive or another
/// system library needs is searched again the same way, whatever order the
/// packages named them in.
fn link_inputs<P: AsRef<Path>>(
    objects: &[P],
    libs: &LinkLibs,
    in_order: bool,
    apple: bool,
) -> Vec<std::ffi::OsString> {
    let items: Vec<(std::ffi::OsString, bool)> = objects
        .iter()
        .map(|p| {
            let p = p.as_ref();
            let archive = p.extension().and_then(|e| e.to_str()) == Some("a");
            (p.as_os_str().to_owned(), archive)
        })
        .chain(
            libs.system_libs
                .iter()
                .map(|name| (format!("-l{}", name).into(), true)),
        )
        .collect();
    let first = items.iter().position(|(_, g)| *g);
    let last = items.iter().rposition(|(_, g)| *g);
    let group = match (first, last) {
        (Some(f), Some(l)) if in_order && items.iter().filter(|(_, g)| *g).count() > 1 => {
            Some((f, l))
        }
        _ => None,
    };
    let mut args = Vec::with_capacity(items.len() + 2);
    for (i, (item, _)) in items.into_iter().enumerate() {
        if group.is_some_and(|(f, _)| f == i) {
            args.push("-Wl,--start-group".into());
        }
        args.push(item);
        if group.is_some_and(|(_, l)| l == i) {
            args.push("-Wl,--end-group".into());
        }
    }
    if apple {
        for name in &libs.frameworks {
            args.push("-framework".into());
            args.push(name.into());
        }
    }
    args
}

/// The modules a P1689 scan result (`clang-scan-deps`, `g++ -fdeps-*`)
/// requires.
pub fn parse_p1689_imports(output: &str) -> Result<Vec<String>, CmodError> {
    // P1689 format: JSON with "rules" array, each rule has "requires" array
    let value: serde_json::Value =
        serde_json::from_str(output).map_err(|e| CmodError::ModuleScanFailed {
            reason: format!("failed to parse scan-deps output: {}", e),
        })?;

    let mut imports = Vec::new();

    if let Some(rules) = value.get("rules").and_then(|v| v.as_array()) {
        for rule in rules {
            if let Some(requires) = rule.get("requires").and_then(|v| v.as_array()) {
                for req in requires {
                    // A header unit (`import <vector>;`) has a lookup
                    // method; the source-text path skips them too.
                    if req.get("lookup-method").is_some() {
                        continue;
                    }
                    if let Some(name) = req.get("logical-name").and_then(|v| v.as_str()) {
                        imports.push(name.to_string());
                    }
                }
            }
        }
    }

    // Also try the "version" 1 format with top-level "requires"
    if imports.is_empty() {
        if let Some(requires) = value.get("requires").and_then(|v| v.as_array()) {
            for req in requires {
                if let Some(name) = req.get("logical-name").and_then(|v| v.as_str()) {
                    imports.push(name.to_string());
                }
            }
        }
    }

    Ok(imports)
}

/// GCC compiler backend (GCC 14+).
///
/// Drives GCC's `-fmodules-ts` module model. CMIs (`.gcm`) are placed at the
/// plan's BMI paths via a module-mapper file written next to the primary
/// output; dependency scanning uses `g++ -fdeps-format=p1689r5`, whose JSON
/// output feeds the same P1689 parser as `clang-scan-deps`.
///
/// Configuration notes:
/// - `[toolchain] stdlib` is ignored — GCC drives libstdc++ only.
/// - `target` is ignored for flag purposes — GCC cross-compiles via prefixed
///   toolchains (set `CXX=aarch64-linux-gnu-g++`), not a `--target` flag.
/// - LTO maps to `-flto` for both modes (ThinLTO is a Clang concept).
pub struct GccBackend {
    /// Path to the g++ executable.
    pub gxx_path: PathBuf,
    config: BackendConfig,
    /// `g++ --version`, once asked for.
    version: std::sync::OnceLock<String>,
}

impl GccBackend {
    /// Create a GCC backend from a full [`BackendConfig`].
    pub fn from_config(config: &BackendConfig) -> Self {
        GccBackend {
            gxx_path: config
                .compiler_path
                .clone()
                .or_else(|| std::env::var_os("CXX").map(PathBuf::from))
                .unwrap_or_else(|| find_executable("g++")),
            config: config.clone(),
            version: std::sync::OnceLock::new(),
        }
    }

    /// Write a module-mapper file next to `primary_output` and return its path.
    fn write_mapper<S: AsRef<str>>(
        &self,
        primary_output: &Path,
        entries: &[(S, PathBuf)],
    ) -> Result<PathBuf, CmodError> {
        let mapper_path = mapper_path(primary_output);
        if let Some(parent) = mapper_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&mapper_path, gcc_module_mapper(entries))?;
        Ok(mapper_path)
    }
}

/// The module mapper of a GCC compile whose primary output is
/// `primary_output`: `<output>.map`.
fn mapper_path(primary_output: &Path) -> PathBuf {
    let mut path = primary_output.as_os_str().to_owned();
    path.push(".map");
    PathBuf::from(path)
}

/// A CMI (`.gcm`), or the module mapper of a compile writing `obj_output`
/// or a CMI (`<output>.map`, see `GccBackend::write_mapper`).
fn is_gcc_build_file(path: &Path, obj_output: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut obj_mapper = obj_output.file_name().unwrap_or_default().to_owned();
    obj_mapper.push(".map");
    name.ends_with(".gcm") || name.ends_with(".gcm.map") || *name == *obj_mapper.to_string_lossy()
}

/// Render module-mapper file content: one `<module-name> <cmi-path>` line
/// per entry.
fn gcc_module_mapper<S: AsRef<str>>(entries: &[(S, PathBuf)]) -> String {
    let mut out = String::new();
    for (name, path) in entries {
        out.push_str(name.as_ref());
        out.push(' ');
        out.push_str(&path.display().to_string());
        out.push('\n');
    }
    out
}

impl CompilerBackend for GccBackend {
    fn scan_command(&self, source: &Path, depfile: &Path, _as_module: bool) -> Option<ScanCommand> {
        // `-fdeps-*` arrived in GCC 14.
        let major: u32 = self.version().split('.').next()?.parse().ok()?;
        if major < 14 {
            return None;
        }
        let p1689 = depfile.with_extension("json");
        let mut command = Command::new(&self.gxx_path);
        command
            .args(self.config_flags())
            .args(["-E", "-x", "c++"])
            .arg(source)
            .arg("-o")
            .arg(depfile.with_extension("ii"))
            .arg("-fdeps-format=p1689r5")
            .arg(format!("-fdeps-file={}", p1689.display()))
            .arg(format!(
                "-fdeps-target={}",
                depfile.with_extension("o").display()
            ))
            .arg("-MD")
            .arg("-MF")
            .arg(depfile);
        Some(ScanCommand {
            command,
            p1689_file: Some(p1689),
        })
    }

    fn unit_commands(&self, unit: &CompileUnit<'_>) -> Result<Vec<UnitCommand>, CmodError> {
        let mut args = match unit.kind {
            UnitKind::Interface { bmi } => {
                let mut args = self.config_flags();
                args.push(format!("-fmodule-mapper={}", mapper_path(bmi).display()));
                args.extend(depfile_args(unit.obj));
                args.extend(["-x".to_string(), "c++".to_string()]);
                args
            }
            // Plain C, as under Clang: g++ alone compiles a `.c` as C++,
            // which rejects valid C and mangles the names of functions
            // that C and assembly define (#174). The package's flags are
            // its C++ units' too, so some are C++-only (`-fno-rtti`,
            // `-Wnon-virtual-dtor`): cc1 warns about each, which `-Werror`
            // makes an error, and Clang does not. GCC 13+'s
            // `-Wno-complain-wrong-lang` silences exactly that warning.
            UnitKind::Implementation if is_c_source(unit.source) => {
                let mut args = c_flags(&self.config_flags());
                args.extend(["-std=c17", "-x", "c", "-Wno-complain-wrong-lang"].map(String::from));
                args.extend(depfile_args(unit.obj));
                args
            }
            UnitKind::Implementation => {
                let mut args = self.config_flags();
                args.push(format!(
                    "-fmodule-mapper={}",
                    mapper_path(unit.obj).display()
                ));
                args.extend(depfile_args(unit.obj));
                args
            }
            // Through the driver, which picks the language from the
            // extension, with the flags of a C unit (ADR 0005).
            UnitKind::Assembly => match AsmLanguage::of(unit.source) {
                Some(AsmLanguage::Asm) => asm_flags(&self.config_flags()),
                Some(AsmLanguage::Masm) => {
                    return Err(cannot_assemble(
                        unit.source,
                        "gcc",
                        "`.asm` files are MASM, which only MSVC's ml64 assembles",
                    ))
                }
                None => {
                    return Err(cannot_assemble(
                        unit.source,
                        "gcc",
                        "not an assembly source (.S, .s or .asm)",
                    ))
                }
            },
        };
        args.extend([
            "-c".to_string(),
            "-o".to_string(),
            unit.obj.display().to_string(),
            unit.source.display().to_string(),
        ]);
        Ok(vec![UnitCommand::new(&self.gxx_path, args)])
    }

    fn compile(&self, unit: &CompileUnit<'_>) -> Result<(), CmodError> {
        let commands = self.unit_commands(unit)?;
        let bmis = || {
            unit.bmis
                .iter()
                .map(|(n, p)| (n.to_string(), p.to_path_buf()))
        };
        match unit.kind {
            UnitKind::Interface { bmi } => {
                // GCC emits the CMI and the object in one pass; the mapper
                // routes the CMI to the plan's path and resolves imported
                // modules' CMIs. The mapper keys on module names as written
                // in source. Map the sanitized file stem and, when
                // recoverable, the real declared module name — GCC accepts
                // multiple mapper lines pointing at the same CMI.
                let module_stem = bmi
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("module")
                    .to_string();
                let mut entries: Vec<(String, PathBuf)> = vec![(module_stem, bmi.to_path_buf())];
                entries.extend(bmis());
                if let Ok(content) = std::fs::read_to_string(unit.source) {
                    if let Ok(Some(real_name)) =
                        crate::runner::extract_module_name_from_content(&content)
                    {
                        entries.push((real_name, bmi.to_path_buf()));
                    }
                }
                self.write_mapper(bmi, &entries)?;
                remove_depfile(unit.obj);
            }
            // A C unit has no module mapper.
            UnitKind::Implementation if is_c_source(unit.source) => remove_depfile(unit.obj),
            UnitKind::Implementation => {
                let entries: Vec<(String, PathBuf)> = bmis().collect();
                self.write_mapper(unit.obj, &entries)?;
                remove_depfile(unit.obj);
            }
            UnitKind::Assembly => {}
        }
        for command in &commands {
            let verb = match unit.kind {
                UnitKind::Assembly => "assemble",
                _ => "compile",
            };
            run_unit_command(command, || {
                format!("g++ failed to {}: {}", verb, unit.source.display())
            })?;
        }
        Ok(())
    }

    fn link(
        &self,
        objects: &[&Path],
        output: &Path,
        artifact: &Artifact,
        libs: &LinkLibs,
    ) -> Result<(), CmodError> {
        match artifact {
            Artifact::StaticLib { .. } => {
                let obj_only: Vec<&&Path> = objects
                    .iter()
                    .filter(|p| p.extension().and_then(|e| e.to_str()) != Some("a"))
                    .collect();
                if obj_only.is_empty() {
                    return Ok(());
                }
                let _ = std::fs::remove_file(output);
                let status = Command::new("ar")
                    .arg("rcs")
                    .arg(output)
                    .args(obj_only)
                    .status()
                    .map_err(|e| CmodError::BuildFailed {
                        reason: format!("failed to run ar: {}", e),
                    })?;
                if !status.success() {
                    return Err(CmodError::BuildFailed {
                        reason: "ar failed to create static library".to_string(),
                    });
                }
                Ok(())
            }
            other => {
                let mut cmd = Command::new(&self.gxx_path);
                cmd.args(self.config_flags());
                if matches!(other, Artifact::SharedLib { .. }) {
                    cmd.arg("-shared");
                }
                cmd.arg("-o").arg(output);
                cmd.args(link_inputs(
                    objects,
                    libs,
                    links_archives_in_order(self.config.target.as_deref()),
                    targets_apple(self.config.target.as_deref()),
                ));
                let status = cmd.status().map_err(|e| CmodError::BuildFailed {
                    reason: format!("linker failed: {}", e),
                })?;
                if !status.success() {
                    return Err(CmodError::BuildFailed {
                        reason: "linking failed".to_string(),
                    });
                }
                Ok(())
            }
        }
    }

    fn kind(&self) -> cmod_core::types::Compiler {
        cmod_core::types::Compiler::Gcc
    }

    fn compiler_path(&self) -> &Path {
        &self.gxx_path
    }

    fn version(&self) -> String {
        self.version
            .get_or_init(|| {
                let out = Command::new(&self.gxx_path).arg("--version").output();
                let stdout = match out {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                    _ => return String::new(),
                };
                stdout
                    .split_whitespace()
                    .find(|t| {
                        t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains('.')
                    })
                    .unwrap_or_default()
                    .to_string()
            })
            .clone()
    }

    fn cxx_standard(&self) -> &str {
        &self.config.cxx_standard
    }

    fn target(&self) -> Option<&str> {
        self.config.target.as_deref()
    }

    fn default_triple(&self) -> Option<String> {
        crate::host::first_line_of(Command::new(&self.gxx_path).arg("-dumpmachine"))
    }

    fn common_flags(&self) -> Vec<String> {
        self.config_flags()
    }

    fn test_binary_command(&self, test: &TestBinary<'_>) -> Result<Command, CmodError> {
        // Compile and link in one call. The mapper resolves the test's
        // imports to the CMIs the build produced.
        let mapper = self.write_mapper(test.output, test.bmis)?;
        let mut cmd = Command::new(&self.gxx_path);
        cmd.args(self.config_flags())
            .arg(format!("-fmodule-mapper={}", mapper.display()))
            .args(test.flags)
            .args(make_depfile_args(test.output))
            .arg("-o")
            .arg(test.output)
            .arg(test.source)
            .args(link_inputs(
                test.objects,
                test.libs,
                links_archives_in_order(self.config.target.as_deref()),
                targets_apple(self.config.target.as_deref()),
            ));
        Ok(cmd)
    }

    fn fingerprint(&self) -> String {
        format!(
            "gcc|std={}|sysroot={}|profile={:?}|lto={}|opt={:?}|flags={}",
            self.config.cxx_standard,
            self.config
                .sysroot
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            self.config.profile,
            self.config.lto,
            self.config.optimization,
            self.config.extra_flags.join(" "),
        )
    }

    fn bmi_extension(&self) -> &'static str {
        "gcm"
    }

    /// A C unit: cmod before #174 compiled it as C++ with the same
    /// fingerprint, and that object must not be reused.
    fn key_salt(&self, source: &Path) -> Option<&'static str> {
        is_c_source(source).then_some("lang=c17")
    }

    /// As for Clang, less the module mapper and the CMIs g++ also lists.
    /// cmod writes the mapper for each compile, just before it starts: its
    /// mtime often falls in the millisecond the compile started, which
    /// marks every header as possibly read mid-change, so nothing was
    /// recorded or cached. Both are already inputs: the CMIs it names are
    /// the imported modules' BMIs.
    fn included_headers(&self, source: &Path, obj_output: &Path) -> Option<Vec<PathBuf>> {
        let content = std::fs::read_to_string(depfile::depfile_path(obj_output, "d")).ok()?;
        let cwd = std::env::current_dir().ok()?;
        let headers = depfile::header_list(source, depfile::parse_make_depfile(&content), &cwd);
        Some(
            headers
                .into_iter()
                .filter(|path| !is_gcc_build_file(path, obj_output))
                .collect(),
        )
    }
}

impl GccBackend {
    /// Flags shared by every g++ invocation.
    fn config_flags(&self) -> Vec<String> {
        let mut flags = vec![
            format!("-std=c++{}", self.config.cxx_standard),
            "-fmodules-ts".to_string(),
        ];
        // stdlib and target deliberately ignored — see type-level docs.
        if let Some(ref sysroot) = self.config.sysroot {
            flags.push(format!("--sysroot={}", sysroot.display()));
        }
        match self.config.optimization {
            Some(OptimizationLevel::Debug) => flags.extend(["-g".into(), "-O0".into()]),
            Some(OptimizationLevel::Release) => flags.extend(["-O2".into(), "-DNDEBUG".into()]),
            Some(OptimizationLevel::Size) => flags.extend(["-Os".into(), "-DNDEBUG".into()]),
            Some(OptimizationLevel::Speed) => flags.extend(["-O3".into(), "-DNDEBUG".into()]),
            None => match self.config.profile {
                Profile::Debug => flags.extend(["-g".into(), "-O0".into()]),
                Profile::Release => flags.extend(["-O2".into(), "-DNDEBUG".into()]),
            },
        }
        if self.config.lto {
            flags.push("-flto".to_string());
        }
        flags.extend(self.config.extra_flags.clone());
        flags
    }
}

/// MSVC compiler backend (VS 2022 17.6+).
///
/// Drives `cl.exe`'s C++20 modules model: `/interface /TP` interface
/// compilation with `/ifcOutput` BMI placement, `/reference name=path.ifc`
/// per dependency, `cl /scanDependencies` P1689 scanning (shared parser
/// with the clang path), `lib.exe`/`link.exe` archiving/linking. Requires
/// the VS developer environment (vcvars) so `cl`/`link`/`lib` resolve.
pub struct MsvcBackend {
    /// Path to cl.exe.
    pub cl_path: PathBuf,
    config: BackendConfig,
}

impl MsvcBackend {
    /// Create an MSVC backend from a full [`BackendConfig`].
    pub fn from_config(config: &BackendConfig) -> Self {
        MsvcBackend {
            cl_path: config
                .compiler_path
                .clone()
                .or_else(|| std::env::var_os("CXX").map(PathBuf::from))
                .unwrap_or_else(|| find_executable("cl")),
            config: config.clone(),
        }
    }

    /// Arguments for compiling a module interface/partition unit.
    /// `/interface /TP` forces interface-unit semantics for any extension
    /// (cmod scaffolds `.cppm`, MSVC convention is `.ixx` — both work).
    pub fn interface_args(
        &self,
        source: &Path,
        ifc_output: &Path,
        obj_output: &Path,
        dep_ifcs: &[(&str, &Path)],
    ) -> Vec<String> {
        let mut args = CompilerBackend::common_flags(self);
        args.push("/c".to_string());
        args.push("/interface".to_string());
        args.push("/TP".to_string());
        args.push("/ifcOutput".to_string());
        args.push(ifc_output.display().to_string());
        args.push(format!("/Fo{}", obj_output.display()));
        args.extend(msvc_source_dependencies_args(obj_output));
        for (name, path) in dep_ifcs {
            args.push("/reference".to_string());
            args.push(format!("{}={}", name, path.display()));
        }
        args.push(source.display().to_string());
        args
    }

    /// Arguments for compiling an implementation or legacy unit.
    pub fn implementation_args(
        &self,
        source: &Path,
        obj_output: &Path,
        dep_ifcs: &[(&str, &Path)],
    ) -> Vec<String> {
        let mut args = CompilerBackend::common_flags(self);
        args.push("/c".to_string());
        args.push(format!("/Fo{}", obj_output.display()));
        args.extend(msvc_source_dependencies_args(obj_output));
        for (name, path) in dep_ifcs {
            args.push("/reference".to_string());
            args.push(format!("{}={}", name, path.display()));
        }
        args.push(source.display().to_string());
        args
    }

    /// Remove the `/sourceDependencies` file an earlier compile of
    /// `obj_output` left, so a compile that writes none reports no headers.
    fn clear_source_dependencies(obj_output: &Path) {
        let _ = std::fs::remove_file(depfile::depfile_path(obj_output, "json"));
    }

    /// The `ml64.exe` that assembles `.asm` sources (ADR 0005): the one
    /// next to `cl.exe`, with no fallback to `PATH`, so it always belongs to
    /// the toolchain that compiles. Fails, saying why and naming the
    /// directory, when it is not there, and for a target that is not
    /// x86-64: x86 MASM (`ml.exe`) and ARM64 (`armasm64.exe`, another
    /// syntax) are not supported.
    pub fn ml64_path(&self) -> Result<PathBuf, String> {
        let fail = |why: String| why;
        if let Some(target) = self.config.target.as_deref() {
            let arch = target.split('-').next().unwrap_or_default();
            if !matches!(arch, "x86_64" | "amd64" | "x64") {
                return Err(fail(format!(
                    "ml64 assembles x86-64 only, and the target is {} (x86 MASM and \
                     ARM64's armasm64 are not supported)",
                    target
                )));
            }
        }
        let Some(dir) = self.cl_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
            return Err(fail(format!(
                "ml64.exe must be next to cl.exe, and cl was found as `{}`, with no \
                 directory (run from a VS developer environment)",
                self.cl_path.display()
            )));
        };
        let ml64 = dir.join("ml64.exe");
        if ml64.is_file() {
            return Ok(ml64);
        }
        let other = if dir.join("ml.exe").is_file() {
            " (it has ml.exe: this is an x86 toolchain, and only x64's ml64 is supported)"
        } else if dir.join("armasm64.exe").is_file() {
            " (it has armasm64.exe: this is an ARM64 toolchain, and only x64's ml64 is supported)"
        } else {
            ""
        };
        Err(fail(format!(
            "ml64.exe is not in {}, next to cl.exe{}",
            dir.display(),
            other
        )))
    }

    /// Arguments of `ml64` for a `.asm` source (ADR 0005):
    /// `/nologo /c [/Zi in debug] /I<dir>... /D<def>... /Fo<obj> /Ta<src>`.
    /// The include directories and defines are those of the package's
    /// flags ([`masm_flags`]); its other flags are cl options.
    pub fn ml64_args(&self, source: &Path, obj_output: &Path) -> Vec<String> {
        let mut args = vec!["/nologo".to_string(), "/c".to_string()];
        if self.config.profile == Profile::Debug {
            args.push("/Zi".to_string());
        }
        let (includes, defines, _) = masm_flags(&self.config.extra_flags);
        args.extend(includes.into_iter().map(|dir| format!("/I{}", dir)));
        args.extend(defines.into_iter().map(|def| format!("/D{}", def)));
        args.push(format!("/Fo{}", obj_output.display()));
        args.push(format!("/Ta{}", source.display()));
        args
    }

    /// The tool (`"link"` or `"lib"`) and arguments that make `artifact`
    /// from `objects`, or `None` for a static library with no objects of
    /// its own. An executable or a DLL gets every input, dependency
    /// archives included, as the Clang and GCC linkers do (#175); link.exe
    /// tells an archive from an object by its contents, so the `lib*.a`
    /// names cmod gives static libraries are fine. A static library
    /// archives only its own objects: archives are never nested.
    pub fn link_args(
        &self,
        objects: &[&Path],
        output: &Path,
        artifact: &Artifact,
        libs: &LinkLibs,
    ) -> Option<(&'static str, Vec<String>)> {
        let out = format!("/OUT:{}", output.display());
        let (tool, mut args, inputs): (_, _, Vec<&&Path>) = match artifact {
            Artifact::StaticLib { .. } => {
                let own: Vec<&&Path> = objects
                    .iter()
                    .filter(|p| {
                        !matches!(
                            p.extension().and_then(|e| e.to_str()),
                            Some("a") | Some("lib")
                        )
                    })
                    .collect();
                if own.is_empty() {
                    return None;
                }
                ("lib", vec!["/nologo".to_string(), out], own)
            }
            Artifact::SharedLib { .. } => (
                "link",
                vec!["/nologo".to_string(), "/DLL".to_string(), out],
                objects.iter().collect(),
            ),
            // A console program, as CMake links one: link.exe infers the
            // subsystem only from a main() in the objects it is given, so a
            // program whose main() is in a library (Catch2's catch_main.cpp)
            // fails with LNK1561 without it.
            _ => (
                "link",
                vec!["/nologo".to_string(), "/SUBSYSTEM:CONSOLE".to_string(), out],
                objects.iter().collect(),
            ),
        };
        args.extend(inputs.iter().map(|p| p.display().to_string()));
        if tool == "link" {
            args.extend(libs.msvc_args());
        }
        Some((tool, args))
    }

    /// Resolve a toolchain sibling of cl.exe (link.exe, lib.exe).
    ///
    /// Bare names are unsafe on PATH under Git Bash/MSYS, where coreutils'
    /// `link` shadows MSVC's linker — prefer the binary next to cl.exe.
    fn sibling_tool(&self, name: &str) -> PathBuf {
        self.cl_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join(format!("{}.exe", name)))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from(name))
    }

    /// Run cl or ml64. Both print their diagnostics to stdout, and errors
    /// in the command line itself (an unknown option) to stderr: the error
    /// carries both.
    fn run_msvc_tool(&self, command: &UnitCommand, what: &Path) -> Result<(), CmodError> {
        let tool = command
            .program
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let output = command
            .command()
            .output()
            .map_err(|e| CmodError::BuildFailed {
                reason: format!(
                    "failed to run {} at {}: {} (MSVC builds need the VS developer \
                     environment — run from a Developer Prompt or after vcvars)",
                    tool,
                    command.program.display(),
                    e
                ),
            })?;
        if !output.status.success() {
            return Err(CmodError::BuildFailed {
                reason: format!(
                    "{} failed to {} {}: {}",
                    tool,
                    if tool.eq_ignore_ascii_case("ml64") {
                        "assemble"
                    } else {
                        "compile"
                    },
                    what.display(),
                    msvc_diagnostics(&output.stdout, &output.stderr),
                ),
            });
        }
        Ok(())
    }
}

/// `args` as a response file for `lib` or `link` (`@file`): one argument a
/// line, quoted as the Microsoft C runtime splits a command line when it
/// holds a space, a tab or a quote, or is empty. ASCII text stays as it is;
/// anything else is written as UTF-16LE with a byte-order mark, the
/// encoding the tools read for a Unicode response file.
fn msvc_response_file(args: &[String]) -> Vec<u8> {
    let text: String = args
        .iter()
        .map(|arg| format!("{}\n", msvc_quote(arg)))
        .collect();
    if text.is_ascii() {
        return text.into_bytes();
    }
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

/// `arg` quoted for the Microsoft C runtime's command-line splitting: as it
/// is when it needs no quotes, else in quotes, with each quote escaped and
/// the backslashes before a quote doubled.
fn msvc_quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        if c == '"' {
            out.push_str(&"\\".repeat(2 * backslashes + 1));
        } else {
            out.push_str(&"\\".repeat(backslashes));
        }
        out.push(c);
        backslashes = 0;
    }
    out.push_str(&"\\".repeat(2 * backslashes));
    out.push('"');
    out
}

/// What an MSVC tool printed: stdout, then stderr, each trimmed.
fn msvc_diagnostics(stdout: &[u8], stderr: &[u8]) -> String {
    [stdout, stderr]
        .iter()
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

impl CompilerBackend for MsvcBackend {
    /// `cl /scanDependencies` (#231): P1689 into a file next to `depfile`
    /// (cl prints the source's name on stdout), and the headers it read
    /// into `depfile` with `/sourceDependencies`, the JSON the compile
    /// writes too. Imports behind `#if` and macros are decided as the
    /// compile decides them. A C source has no modules: not scanned.
    fn scan_command(&self, source: &Path, depfile: &Path, as_module: bool) -> Option<ScanCommand> {
        if is_c_source(source) {
            return None;
        }
        let p1689 = depfile.with_extension("p1689.json");
        let mut command = Command::new(&self.cl_path);
        command.args(self.common_flags());
        // A source of any extension is C++; an interface is scanned as one,
        // as it is compiled (`interface_args`).
        command.arg("/TP");
        let interface = matches!(
            source.extension().and_then(|e| e.to_str()),
            Some("ixx" | "cppm")
        );
        if as_module || interface {
            command.arg("/interface");
        }
        command
            .arg("/scanDependencies")
            .arg(&p1689)
            .arg("/sourceDependencies")
            .arg(depfile)
            .arg(source);
        Some(ScanCommand {
            command,
            p1689_file: Some(p1689),
        })
    }

    fn scan_probe_args(&self) -> &'static [&'static str] {
        &[]
    }

    fn unit_commands(&self, unit: &CompileUnit<'_>) -> Result<Vec<UnitCommand>, CmodError> {
        Ok(vec![match unit.kind {
            UnitKind::Interface { bmi } => UnitCommand::new(
                &self.cl_path,
                self.interface_args(unit.source, bmi, unit.obj, unit.bmis),
            ),
            UnitKind::Implementation => UnitCommand::new(
                &self.cl_path,
                self.implementation_args(unit.source, unit.obj, unit.bmis),
            ),
            UnitKind::Assembly => match AsmLanguage::of(unit.source) {
                Some(AsmLanguage::Masm) => UnitCommand::new(
                    &self
                        .ml64_path()
                        .map_err(|why| cannot_assemble(unit.source, "msvc", &why))?,
                    self.ml64_args(unit.source, unit.obj),
                ),
                Some(AsmLanguage::Asm) => {
                    return Err(cannot_assemble(
                        unit.source,
                        "msvc",
                        "MSVC assembles only `.asm` (MASM) files with ml64; `.S` and `.s` \
                         files are for Clang and GCC",
                    ))
                }
                None => {
                    return Err(cannot_assemble(
                        unit.source,
                        "msvc",
                        "not an assembly source (.S, .s or .asm)",
                    ))
                }
            },
        }])
    }

    fn compile(&self, unit: &CompileUnit<'_>) -> Result<(), CmodError> {
        let commands = self.unit_commands(unit)?;
        let outputs = match unit.kind {
            UnitKind::Interface { bmi } => vec![bmi, unit.obj],
            _ => vec![unit.obj],
        };
        for output in outputs {
            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent)?;
            }
        }
        if !matches!(unit.kind, UnitKind::Assembly) {
            Self::clear_source_dependencies(unit.obj);
        }
        for command in &commands {
            self.run_msvc_tool(command, unit.source)?;
        }
        Ok(())
    }

    fn link(
        &self,
        objects: &[&Path],
        output: &Path,
        artifact: &Artifact,
        libs: &LinkLibs,
    ) -> Result<(), CmodError> {
        let Some((tool, args)) = self.link_args(objects, output, artifact, libs) else {
            return Ok(());
        };
        if tool == "lib" {
            let _ = std::fs::remove_file(output);
        }
        let tool_path = self.sibling_tool(tool);
        // Through a response file, as CMake runs them: a command line on
        // Windows holds at most 32,767 characters, which a library of a few
        // hundred objects under a deep directory passes (os error 206).
        let rsp = PathBuf::from(format!("{}.rsp", output.display()));
        if let Some(parent) = rsp.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&rsp, msvc_response_file(&args))?;
        let out = Command::new(&tool_path)
            .arg(format!("@{}", rsp.display()))
            .output()
            .map_err(|e| CmodError::BuildFailed {
                reason: format!("failed to run {}: {}", tool_path.display(), e),
            })?;
        if !out.status.success() {
            return Err(CmodError::BuildFailed {
                reason: format!(
                    "{} failed to produce {}: {}",
                    tool_path.display(),
                    output.display(),
                    msvc_diagnostics(&out.stdout, &out.stderr),
                ),
            });
        }
        Ok(())
    }

    fn kind(&self) -> cmod_core::types::Compiler {
        cmod_core::types::Compiler::Msvc
    }

    fn compiler_path(&self) -> &Path {
        &self.cl_path
    }

    fn version(&self) -> String {
        // cl.exe prints its version banner to stderr with no arguments.
        let out = Command::new(&self.cl_path).output();
        let banner = match out {
            Ok(o) => String::from_utf8_lossy(&o.stderr).into_owned(),
            _ => return String::new(),
        };
        banner
            .split_whitespace()
            .find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains('.'))
            .unwrap_or_default()
            .to_string()
    }

    fn cxx_standard(&self) -> &str {
        &self.config.cxx_standard
    }

    fn target(&self) -> Option<&str> {
        self.config.target.as_deref()
    }

    fn default_triple(&self) -> Option<String> {
        let (host, _) = crate::host::msvc_cl_arches(&self.cl_path)?;
        crate::host::msvc_arch_triple(&host).map(str::to_string)
    }

    fn common_flags(&self) -> Vec<String> {
        let mut flags = vec![
            format!("/std:c++{}", self.config.cxx_standard),
            "/EHsc".to_string(),
            "/nologo".to_string(),
        ];
        // As the Clang and GCC backends: an optimised build defines NDEBUG,
        // and `[build] optimization` wins over the profile. cl has no -O3;
        // /O2 is its fastest.
        let release = |opt: &str| [opt.to_string(), "/DNDEBUG".to_string()];
        match self.config.optimization {
            Some(OptimizationLevel::Debug) => flags.push("/Od".to_string()),
            Some(OptimizationLevel::Release | OptimizationLevel::Speed) => {
                flags.extend(release("/O2"))
            }
            Some(OptimizationLevel::Size) => flags.extend(release("/O1")),
            None => match self.config.profile {
                Profile::Debug => flags.push("/Od".to_string()),
                Profile::Release => flags.extend(release("/O2")),
            },
        }
        flags.extend(self.config.extra_flags.clone());
        flags
    }

    fn fingerprint(&self) -> String {
        format!(
            "msvc|std={}|target={}|profile={:?}|opt={:?}|flags={}",
            self.config.cxx_standard,
            self.config.target.as_deref().unwrap_or(""),
            self.config.profile,
            self.config.optimization,
            self.config.extra_flags.join(" "),
        )
    }

    fn bmi_extension(&self) -> &'static str {
        "ifc"
    }

    fn included_headers(&self, source: &Path, obj_output: &Path) -> Option<Vec<PathBuf>> {
        let content = std::fs::read_to_string(depfile::depfile_path(obj_output, "json")).ok()?;
        let cwd = std::env::current_dir().ok()?;
        Some(depfile::header_list(
            source,
            depfile::parse_msvc_source_dependencies(&content)?,
            &cwd,
        ))
    }
}

/// Find an executable on PATH, falling back to the name itself.
/// The `clang-scan-deps` that goes with the compiler at `clang`, so the
/// scan sees what the compile will: next to it, named as it is
/// (`clang++-20` → `clang-scan-deps-20`), or next to the binary it links to
/// (Debian's `/usr/bin/clang++` → `/usr/lib/llvm-18/bin/clang`, beside
/// which `clang-scan-deps` is); else the first one on `PATH`.
fn scanner_for(clang: &Path) -> PathBuf {
    let clang = if clang.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        clang.to_path_buf()
    } else {
        match which(&clang.to_string_lossy()) {
            Some(path) => path,
            None => return find_executable("clang-scan-deps"),
        }
    };
    let name = clang
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    // `clang++-20` and `clang-20` → `-20`; a cross-prefixed or renamed
    // compiler gets the plain name.
    let suffix = name
        .strip_prefix("clang++")
        .or_else(|| name.strip_prefix("clang"))
        .filter(|s| s.is_empty() || s.starts_with('-'))
        .unwrap_or_default();
    let mut names = vec![format!("clang-scan-deps{}", suffix)];
    if !suffix.is_empty() {
        names.push("clang-scan-deps".to_string());
    }
    let dirs: Vec<PathBuf> = [
        clang.parent().map(Path::to_path_buf),
        std::fs::canonicalize(&clang)
            .ok()
            .and_then(|real| real.parent().map(Path::to_path_buf)),
    ]
    .into_iter()
    .flatten()
    .collect();
    for dir in &dirs {
        for name in &names {
            if let Some(found) = find_in_dirs(name, std::slice::from_ref(dir)) {
                return found;
            }
        }
    }
    find_executable("clang-scan-deps")
}

fn find_executable(name: &str) -> PathBuf {
    which(name).unwrap_or_else(|| PathBuf::from(name))
}

/// Simple which implementation.
fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .and_then(|dirs| find_in_dirs(name, &dirs))
}

/// Locate `name` (or `name.exe`, the Windows executable form) in `dirs`.
///
/// The `.exe` probe matters beyond Windows-native lookups: without it,
/// `cl` resolves to a bare name, its parent is empty, and MSVC sibling
/// tools (`link.exe`) can't be found — Git Bash then shadows `link` with
/// coreutils' hardlink tool.
fn find_in_dirs(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().find_map(|dir| {
        let plain = dir.join(name);
        if plain.is_file() {
            return Some(plain);
        }
        let exe = dir.join(format!("{}.exe", name));
        if exe.is_file() {
            return Some(exe);
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- archive order (#184) ---

    fn strs(args: &[std::ffi::OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    #[test]
    fn link_inputs_groups_archives_for_gnu_ld() {
        let objects = ["obj/main.o", "deps/b/libb.a", "deps/a/liba.a"].map(Path::new);
        assert_eq!(
            strs(&link_inputs(&objects, &LinkLibs::default(), true, false)),
            [
                "obj/main.o",
                "-Wl,--start-group",
                "deps/b/libb.a",
                "deps/a/liba.a",
                "-Wl,--end-group"
            ]
        );
        assert_eq!(
            strs(&link_inputs(&objects, &LinkLibs::default(), false, false)),
            ["obj/main.o", "deps/b/libb.a", "deps/a/liba.a"]
        );
    }

    /// ADR 0007: for GNU ld, system libraries join the archives' group, so
    /// one needed by an archive, or by another system library, is found
    /// whatever order the packages named them in; with only objects before
    /// them, two libraries form a group of their own, and one stays alone.
    #[test]
    fn link_inputs_groups_system_libraries_with_the_archives() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let libs = LinkLibs::new(&strings(&["inner", "outer"]), &strings(&["CoreFoundation"]));
        let objects = ["obj/main.o", "deps/a/liba.a"].map(Path::new);
        assert_eq!(
            strs(&link_inputs(&objects, &libs, true, false)),
            [
                "obj/main.o",
                "-Wl,--start-group",
                "deps/a/liba.a",
                "-linner",
                "-louter",
                "-Wl,--end-group"
            ]
        );
        let objects_only = ["obj/main.o"].map(Path::new);
        assert_eq!(
            strs(&link_inputs(&objects_only, &libs, true, false)),
            [
                "obj/main.o",
                "-Wl,--start-group",
                "-linner",
                "-louter",
                "-Wl,--end-group"
            ]
        );
        let one = LinkLibs::new(&strings(&["m"]), &[]);
        assert_eq!(
            strs(&link_inputs(&objects_only, &one, true, false)),
            ["obj/main.o", "-lm"]
        );
        // ld64 needs no group; frameworks come last, on Apple only.
        assert_eq!(
            strs(&link_inputs(&objects, &libs, false, true)),
            [
                "obj/main.o",
                "deps/a/liba.a",
                "-linner",
                "-louter",
                "-framework",
                "CoreFoundation"
            ]
        );
    }

    #[test]
    fn link_inputs_leaves_one_archive_alone() {
        let objects = ["obj/main.o", "libb.a", "obj/x.o"].map(Path::new);
        assert_eq!(
            strs(&link_inputs(&objects, &LinkLibs::default(), true, false)),
            ["obj/main.o", "libb.a", "obj/x.o"]
        );
        let none: [&Path; 0] = [];
        assert!(link_inputs(&none, &LinkLibs::default(), true, false).is_empty());
    }

    #[test]
    fn archives_are_grouped_except_for_apple_and_msvc_linkers() {
        for triple in [
            "x86_64-unknown-linux-gnu",
            "aarch64-linux-gnu",
            "x86_64-w64-windows-gnu",
            "x86_64-unknown-freebsd",
        ] {
            assert!(links_archives_in_order(Some(triple)), "{triple}");
        }
        for triple in [
            "arm64-apple-macosx14.0",
            "x86_64-apple-darwin",
            "aarch64-apple-ios",
            "x86_64-pc-windows-msvc",
        ] {
            assert!(!links_archives_in_order(Some(triple)), "{triple}");
        }
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    /// The scanner is the one next to the compiler, named like it.
    #[test]
    fn test_scanner_for_finds_the_compilers_own_scanner() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        touch(&bin.join("clang++-20"));
        touch(&bin.join("clang-scan-deps-20"));
        touch(&bin.join("clang-scan-deps"));
        assert_eq!(
            scanner_for(&bin.join("clang++-20")),
            bin.join("clang-scan-deps-20")
        );
        // An unversioned compiler gets the unversioned scanner.
        touch(&bin.join("clang++"));
        assert_eq!(
            scanner_for(&bin.join("clang++")),
            bin.join("clang-scan-deps")
        );
    }

    /// ADR 0006 section 5: `compiler_path` (`HOST_CXX` for a host build)
    /// is the driver of every family, instead of `CXX`; a Clang driver gets
    /// the scanner beside it. The fingerprint does not name the driver.
    #[test]
    fn test_compiler_path_is_the_driver_of_every_family() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bin = tmp.path().join("host/bin");
        touch(&bin.join("clang++"));
        touch(&bin.join("clang-scan-deps"));
        let plain = BackendConfig {
            cxx_standard: "20".into(),
            target: Some("x86_64-unknown-linux-gnu".into()),
            ..Default::default()
        };
        let host = BackendConfig {
            compiler_path: Some(bin.join("clang++")),
            ..plain.clone()
        };
        let clang = ClangBackend::from_config(&host);
        assert_eq!(clang.clang_path, bin.join("clang++"));
        assert_eq!(clang.scan_deps_path, bin.join("clang-scan-deps"));
        assert_eq!(
            CompilerBackend::fingerprint(&clang),
            CompilerBackend::fingerprint(&ClangBackend::from_config(&plain))
        );
        for kind in [
            cmod_core::types::Compiler::Gcc,
            cmod_core::types::Compiler::Msvc,
        ] {
            let driver = tmp.path().join(format!("{kind}-host"));
            let backend = make_backend(
                kind,
                &BackendConfig {
                    compiler_path: Some(driver.clone()),
                    ..plain.clone()
                },
            )
            .unwrap();
            assert_eq!(backend.compiler_path(), driver.as_path());
        }
    }

    /// `scan_deps_path` (`HOST_SCAN_DEPS` for a host build, ADR 0006) is
    /// the scanner, with or without another driver; without it a driver
    /// gets the scanner beside it, as before. Not part of the fingerprint.
    #[test]
    fn test_scan_deps_path_is_the_scanner() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bin = tmp.path().join("host/bin");
        touch(&bin.join("clang++"));
        touch(&bin.join("clang-scan-deps"));
        let scanner = tmp.path().join("elsewhere/clang-scan-deps-19");
        let plain = BackendConfig {
            cxx_standard: "20".into(),
            ..Default::default()
        };
        let with_driver = BackendConfig {
            compiler_path: Some(bin.join("clang++")),
            scan_deps_path: Some(scanner.clone()),
            ..plain.clone()
        };
        let clang = ClangBackend::from_config(&with_driver);
        assert_eq!(clang.clang_path, bin.join("clang++"));
        assert_eq!(clang.scan_deps_path, scanner);
        assert_eq!(
            CompilerBackend::fingerprint(&clang),
            CompilerBackend::fingerprint(&ClangBackend::from_config(&plain))
        );

        let without_driver = BackendConfig {
            scan_deps_path: Some(scanner.clone()),
            ..plain.clone()
        };
        let clang = ClangBackend::from_config(&without_driver);
        assert_eq!(
            clang.clang_path,
            ClangBackend::from_config(&plain).clang_path
        );
        assert_eq!(clang.scan_deps_path, scanner);

        let driver_only = BackendConfig {
            compiler_path: Some(bin.join("clang++")),
            ..plain.clone()
        };
        assert_eq!(
            ClangBackend::from_config(&driver_only).scan_deps_path,
            bin.join("clang-scan-deps")
        );
        assert_eq!(
            ClangBackend::from_config(&plain).scan_deps_path,
            ClangBackend::new("20", Profile::Debug).scan_deps_path
        );
    }

    /// Debian's `/usr/bin/clang++` links into `/usr/lib/llvm-N/bin`, where
    /// the scanner is.
    #[cfg(unix)]
    #[test]
    fn test_scanner_for_follows_the_compiler_link() {
        let tmp = tempfile::TempDir::new().unwrap();
        let llvm = tmp.path().join("llvm-18/bin");
        touch(&llvm.join("clang"));
        touch(&llvm.join("clang-scan-deps"));
        let usr_bin = tmp.path().join("usr-bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        std::os::unix::fs::symlink(llvm.join("clang"), usr_bin.join("clang++")).unwrap();
        let found = scanner_for(&usr_bin.join("clang++"));
        assert_eq!(
            std::fs::canonicalize(found).unwrap(),
            std::fs::canonicalize(llvm.join("clang-scan-deps")).unwrap()
        );
    }

    /// With no scanner beside the compiler, the one on `PATH` (or the bare
    /// name) is used.
    #[test]
    fn test_scanner_for_falls_back_to_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        touch(&bin.join("clang++"));
        assert_eq!(
            scanner_for(&bin.join("clang++")),
            find_executable("clang-scan-deps")
        );
    }

    // --- MSVC backend (#48 skeleton -> #77 implementation) ---

    #[test]
    fn test_msvc_backend_kind_and_flags() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            extra_flags: vec!["/DFOO=1".to_string()],
            ..Default::default()
        };
        let backend = MsvcBackend::from_config(&cfg);
        assert_eq!(backend.kind(), cmod_core::types::Compiler::Msvc);
        let flags = CompilerBackend::common_flags(&backend);
        assert!(flags.contains(&"/std:c++20".to_string()));
        assert!(flags.contains(&"/EHsc".to_string()));
        assert!(flags.contains(&"/DFOO=1".to_string()));
        assert!(flags.contains(&"/Od".to_string()));
        assert!(!flags.contains(&"/DNDEBUG".to_string()));
    }

    /// #231: MSVC scans with `cl /scanDependencies`, with the compile's
    /// flags, the P1689 in a file beside the depfile and the headers in
    /// the depfile (`/sourceDependencies`); interfaces with `/interface`;
    /// a C source is not scanned. The probe runs `cl` with no arguments.
    #[test]
    fn test_msvc_scans_with_scan_dependencies() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            extra_flags: vec!["/Iinc".to_string()],
            ..Default::default()
        };
        let backend = MsvcBackend::from_config(&cfg);
        let args = |scan: &ScanCommand| -> Vec<String> {
            scan.command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let depfile = Path::new("scan/scan.d");
        let scan = backend
            .scan_command(Path::new("src/a.cpp"), depfile, false)
            .unwrap();
        let a = args(&scan);
        assert_eq!(scan.command.get_program(), backend.cl_path.as_os_str());
        assert!(a.contains(&"/std:c++20".to_string()) && a.contains(&"/Iinc".to_string()));
        let at = |flag: &str| a.iter().position(|x| x == flag).unwrap();
        assert_eq!(a[at("/scanDependencies") + 1], "scan/scan.p1689.json");
        assert_eq!(a[at("/sourceDependencies") + 1], "scan/scan.d");
        assert_eq!(a.last().unwrap(), "src/a.cpp");
        assert!(!a.contains(&"/interface".to_string()));
        assert_eq!(
            scan.p1689_file.as_deref(),
            Some(Path::new("scan/scan.p1689.json"))
        );

        for (source, as_module) in [
            ("src/a.cppm", false),
            ("src/a.ixx", false),
            ("src/a.cc", true),
        ] {
            let scan = backend
                .scan_command(Path::new(source), depfile, as_module)
                .unwrap();
            assert!(args(&scan).contains(&"/interface".to_string()), "{source}");
        }
        assert!(backend
            .scan_command(Path::new("src/c.c"), depfile, false)
            .is_none());
        assert!(backend.scan_probe_args().is_empty());
        assert_eq!(
            ClangBackend::from_config(&BackendConfig::default()).scan_probe_args(),
            ["--version"]
        );
    }

    /// The P1689 `cl /scanDependencies` wrote on the Windows runner for an
    /// interface that includes headers and imports `b`, `c` (behind an
    /// `#if` that holds) and a header unit; `hidden`, behind `#if 0`, is
    /// not there.
    #[test]
    fn test_parse_p1689_from_msvc_skips_header_units() {
        let json = r#"{
            "version": 1,
            "revision": 0,
            "rules": [{
                "primary-output": "a.obj",
                "outputs": ["a.json", "a.ifc"],
                "provides": [{"logical-name": "a", "source-path": "d:\\a\\p\\a.ixx", "is-interface": true}],
                "requires": [
                    {"logical-name": "b"},
                    {"logical-name": "c"},
                    {"logical-name": "<vector>", "lookup-method": "include-angle"}
                ]
            }]
        }"#;
        assert_eq!(parse_p1689_imports(json).unwrap(), ["b", "c"]);
    }

    /// A release build defines NDEBUG under MSVC too, so `assert` is off as
    /// with Clang and GCC; `[build] optimization` picks the level.
    #[test]
    fn test_msvc_release_defines_ndebug() {
        let flags_for = |profile, optimization| {
            let cfg = BackendConfig {
                cxx_standard: "20".to_string(),
                profile,
                optimization,
                ..Default::default()
            };
            CompilerBackend::common_flags(&MsvcBackend::from_config(&cfg))
        };
        let has = |flags: &[String], f: &str| flags.iter().any(|x| x == f);

        let release = flags_for(Profile::Release, None);
        assert!(has(&release, "/O2") && has(&release, "/DNDEBUG"));
        let size = flags_for(Profile::Debug, Some(OptimizationLevel::Size));
        assert!(has(&size, "/O1") && has(&size, "/DNDEBUG") && !has(&size, "/Od"));
        let speed = flags_for(Profile::Debug, Some(OptimizationLevel::Speed));
        assert!(has(&speed, "/O2") && has(&speed, "/DNDEBUG"));
        let debug = flags_for(Profile::Release, Some(OptimizationLevel::Debug));
        assert!(has(&debug, "/Od") && !has(&debug, "/DNDEBUG"));
    }

    /// ADR 0007: each name once, where it first appears; `-l` for every
    /// library and `-framework` only on Apple targets.
    #[test]
    fn test_link_libs_merge_and_link_inputs() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut libs = LinkLibs::new(&strings(&["m", "dl", "m"]), &strings(&["Security"]));
        libs.merge(&LinkLibs::new(
            &strings(&["pthread", "dl"]),
            &strings(&["CoreFoundation", "Security"]),
        ));
        assert_eq!(libs.system_libs, ["m", "dl", "pthread"]);
        assert_eq!(libs.frameworks, ["Security", "CoreFoundation"]);
        let none: [&Path; 0] = [];
        assert_eq!(
            strs(&link_inputs(&none, &libs, false, true)),
            [
                "-lm",
                "-ldl",
                "-lpthread",
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation"
            ]
        );
        assert_eq!(
            strs(&link_inputs(&none, &libs, false, false)),
            ["-lm", "-ldl", "-lpthread"]
        );
        assert!(LinkLibs::default().is_empty() && !libs.is_empty());

        assert!(targets_apple(Some("aarch64-apple-darwin")));
        assert!(targets_apple(Some("arm64-apple-ios17.0")));
        assert!(!targets_apple(Some("x86_64-unknown-linux-gnu")));
        assert!(!targets_apple(Some("x86_64-pc-windows-msvc")));
        assert_eq!(targets_apple(None), cfg!(target_vendor = "apple"));
    }

    #[test]
    fn test_msvc_test_binary_is_a_clear_error() {
        let b = MsvcBackend::from_config(&BackendConfig {
            cxx_standard: "20".into(),
            ..Default::default()
        });
        let err = b
            .test_binary_command(&TestBinary {
                source: Path::new("tests/main.cpp"),
                output: Path::new("build/test_main"),
                bmis: &[],
                flags: &[],
                objects: &[],
                libs: &LinkLibs::default(),
            })
            .unwrap_err()
            .to_string();
        assert!(err.contains("compiler = \"msvc\""), "{}", err);
        assert_eq!(b.coverage_flags(), None);
    }

    #[test]
    fn test_msvc_backend_bmi_extension() {
        let cfg = BackendConfig::default();
        // MSVC produces .ifc BMIs; clang produces .pcm
        assert_eq!(MsvcBackend::from_config(&cfg).bmi_extension(), "ifc");
        assert_eq!(
            ClangBackend::new("20", Profile::Debug).bmi_extension(),
            "pcm"
        );
    }

    #[test]
    fn test_msvc_fingerprint_deterministic_and_distinct_from_clang() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let msvc = MsvcBackend::from_config(&cfg);
        let msvc2 = MsvcBackend::from_config(&cfg);
        assert_eq!(msvc.fingerprint(), msvc2.fingerprint());
        let clang = ClangBackend::from_config(&cfg);
        assert_ne!(
            msvc.fingerprint(),
            CompilerBackend::fingerprint(&clang),
            "fingerprints must differ across compiler families"
        );
    }

    // --- backend factory and trait-object groundwork (#47) ---

    #[test]
    fn test_make_backend_clang() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let backend = make_backend(cmod_core::types::Compiler::Clang, &cfg).unwrap();
        assert_eq!(backend.kind(), cmod_core::types::Compiler::Clang);
        assert_eq!(backend.cxx_standard(), "20");
    }

    #[test]
    fn test_make_backend_gcc_constructs() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let backend = make_backend(cmod_core::types::Compiler::Gcc, &cfg).unwrap();
        assert_eq!(backend.kind(), cmod_core::types::Compiler::Gcc);
        assert_eq!(backend.bmi_extension(), "gcm");
    }

    #[test]
    fn test_gcc_backend_flags() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            stdlib: Some("libc++".to_string()), // GCC drives libstdc++ only — must be ignored
            extra_flags: vec!["-DBAR=2".to_string()],
            ..Default::default()
        };
        let backend = GccBackend::from_config(&cfg);
        let flags = CompilerBackend::common_flags(&backend);
        assert!(flags.contains(&"-std=c++20".to_string()));
        assert!(flags.contains(&"-fmodules-ts".to_string()));
        assert!(flags.contains(&"-DBAR=2".to_string()));
        assert!(
            !flags.iter().any(|f| f.contains("stdlib")),
            "gcc must not receive -stdlib, got: {:?}",
            flags
        );
    }

    #[test]
    fn test_gcc_module_mapper_content() {
        let entries = [
            ("local.app", PathBuf::from("/b/pcm/local_app.gcm")),
            ("local.dep", PathBuf::from("/b/pcm/local_dep.gcm")),
        ];
        let mapper = gcc_module_mapper(&entries);
        assert_eq!(
            mapper,
            "local.app /b/pcm/local_app.gcm\nlocal.dep /b/pcm/local_dep.gcm\n"
        );
    }

    #[test]
    fn test_gcc_fingerprint_deterministic_and_distinct() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let a = GccBackend::from_config(&cfg);
        let b = GccBackend::from_config(&cfg);
        assert_eq!(
            CompilerBackend::fingerprint(&a),
            CompilerBackend::fingerprint(&b)
        );
        let clang = ClangBackend::from_config(&cfg);
        assert_ne!(
            CompilerBackend::fingerprint(&a),
            CompilerBackend::fingerprint(&clang)
        );
    }

    #[test]
    fn test_make_backend_msvc_constructs() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let backend = make_backend(cmod_core::types::Compiler::Msvc, &cfg).unwrap();
        assert_eq!(backend.kind(), cmod_core::types::Compiler::Msvc);
        assert_eq!(backend.bmi_extension(), "ifc");
    }

    #[test]
    fn test_msvc_interface_args_shape() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let backend = MsvcBackend::from_config(&cfg);
        let args = backend.interface_args(
            Path::new("src/m.cppm"),
            Path::new("build/pcm/m.ifc"),
            Path::new("build/obj/m.o"),
            &[("dep", Path::new("build/pcm/dep.ifc"))],
        );
        assert!(args.contains(&"/c".to_string()));
        assert!(args.contains(&"/interface".to_string()));
        assert!(args.contains(&"/TP".to_string()));
        assert!(args.contains(&"/ifcOutput".to_string()));
        assert!(args.contains(&"build/pcm/m.ifc".to_string()));
        assert!(args.iter().any(|a| a.starts_with("/Fo")));
        assert!(args.iter().any(|a| a == "/reference"));
        assert!(args
            .iter()
            .any(|a| a.contains("dep=") && a.contains("dep.ifc")));
        assert!(args.contains(&"src/m.cppm".to_string()));
        let deps = args
            .iter()
            .position(|a| a == "/sourceDependencies")
            .unwrap();
        assert_eq!(
            args[deps + 1],
            Path::new("build/obj/m.o.json").display().to_string()
        );
    }

    #[test]
    fn test_msvc_implementation_args_shape() {
        let cfg = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let backend = MsvcBackend::from_config(&cfg);
        let args = backend.implementation_args(
            Path::new("src/main.cpp"),
            Path::new("build/obj/main.o"),
            &[("dep", Path::new("build/pcm/dep.ifc"))],
        );
        assert!(args.contains(&"/c".to_string()));
        assert!(!args.contains(&"/interface".to_string()));
        assert!(args
            .iter()
            .any(|a| a.contains("dep=") && a.contains("dep.ifc")));
        assert!(args.contains(&"src/main.cpp".to_string()));
        assert!(args.contains(&"/sourceDependencies".to_string()));
    }

    // --- Assembly sources (ADR 0005) ---

    fn asm_unit<'a>(source: &'a str, obj: &'a str) -> CompileUnit<'a> {
        CompileUnit {
            source: Path::new(source),
            kind: UnitKind::Assembly,
            obj: Path::new(obj),
            bmis: &[],
        }
    }

    fn only_command(backend: &dyn CompilerBackend, unit: &CompileUnit<'_>) -> Vec<String> {
        let commands = backend.unit_commands(unit).unwrap();
        assert_eq!(commands.len(), 1, "{:?}", commands);
        commands[0].args.clone()
    }

    fn package_config() -> BackendConfig {
        BackendConfig {
            cxx_standard: "20".to_string(),
            profile: Profile::Release,
            stdlib: Some("libc++".to_string()),
            target: Some("x86_64-unknown-linux-gnu".to_string()),
            extra_flags: [
                "-DCMOD_FEATURE_FAST=1",
                "-Ibuild/gen",
                "-Iinclude",
                "-Xclang",
                "-fmodules-embed-all-files",
                "-Werror",
                "/DUSER=1",
            ]
            .map(String::from)
            .to_vec(),
            ..Default::default()
        }
    }

    /// A `.S` unit goes through the driver with no `-x`, with the package's
    /// flags less the C++ standard, the standard library and module options,
    /// and no depfile.
    #[test]
    fn test_clang_assembles_preprocessed_assembly_with_c_flags() {
        let backend = ClangBackend::from_config(&package_config());
        let args = only_command(&backend, &asm_unit("src/f.S", "obj/f_S.o"));
        assert_eq!(
            args,
            [
                "--target=x86_64-unknown-linux-gnu",
                "-O2",
                "-DNDEBUG",
                "-DCMOD_FEATURE_FAST=1",
                "-Ibuild/gen",
                "-Iinclude",
                "-Werror",
                "/DUSER=1",
                "-c",
                "-o",
                "obj/f_S.o",
                "src/f.S",
            ]
        );
    }

    /// A `.s` unit also gets `-Wno-unused-command-line-argument`, after the
    /// package's flags (ADR 0005: `-O2` and `-D` are unused for Linux).
    #[test]
    fn test_clang_s_unit_silences_unused_arguments_after_the_flags() {
        let backend = ClangBackend::from_config(&package_config());
        let args = only_command(&backend, &asm_unit("src/f.s", "obj/f_s.o"));
        let werror = args.iter().position(|a| a == "-Werror").unwrap();
        let silence = args
            .iter()
            .position(|a| a == "-Wno-unused-command-line-argument")
            .unwrap();
        assert!(werror < silence, "{:?}", args);
        assert_eq!(args[silence + 1..], ["-c", "-o", "obj/f_s.o", "src/f.s"]);
    }

    /// `-Xclang` goes with the module option after it, in C units too; a
    /// pair whose value is kept stays whole.
    #[test]
    fn test_filter_drops_x_pairs_with_their_value() {
        let flags: Vec<String> = [
            "-Xclang",
            "-fmodules-embed-all-files",
            "-Xclang",
            "-load",
            "-Xclang",
            "plugin.so",
            "-Xpreprocessor",
            "-std=c++20",
            "-Xassembler",
            "--noexecstack",
            "-std=c++20",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            c_flags(&flags),
            [
                "-Xclang",
                "-load",
                "-Xclang",
                "plugin.so",
                "-Xassembler",
                "--noexecstack"
            ]
        );
        let backend = ClangBackend::from_config(&package_config());
        let c = only_command(
            &backend,
            &CompileUnit {
                source: Path::new("src/a.c"),
                kind: UnitKind::Implementation,
                obj: Path::new("obj/a.o"),
                bmis: &[],
            },
        );
        assert!(!c.iter().any(|a| a == "-Xclang"), "{:?}", c);
        assert!(
            c.windows(3).any(|w| w == ["-std=c17", "-x", "c"]),
            "{:?}",
            c
        );
        // C units keep `-stdlib=`, as before: only assembly drops it.
        assert!(c.contains(&"-stdlib=libc++".to_string()), "{:?}", c);
    }

    /// GCC assembles `.S` through g++, without the C++ standard and
    /// `-fmodules-ts`.
    #[test]
    fn test_gcc_assembles_through_the_driver() {
        let backend = GccBackend::from_config(&package_config());
        let args = only_command(&backend, &asm_unit("src/f.S", "obj/f_S.o"));
        assert!(!args.iter().any(|a| a.starts_with("-std=")), "{:?}", args);
        assert!(!args.contains(&"-fmodules-ts".to_string()), "{:?}", args);
        assert!(!args.iter().any(|a| a.contains("mapper")), "{:?}", args);
        assert!(args.contains(&"-Iinclude".to_string()), "{:?}", args);
        assert_eq!(args[args.len() - 4..], ["-c", "-o", "obj/f_S.o", "src/f.S"]);
    }

    /// #174: GCC compiles a `.c` unit as C, as Clang does: the C++ standard
    /// and module options go, `-std=c17 -x c` follow, and there is no module
    /// mapper. Through g++, so `CXX=g++-14` picks the toolchain.
    #[test]
    fn test_gcc_compiles_c_units_as_c() {
        let mut backend = GccBackend::from_config(&package_config());
        backend.gxx_path = PathBuf::from("/opt/gcc/bin/g++-14");
        let unit = CompileUnit {
            source: Path::new("src/a.c"),
            kind: UnitKind::Implementation,
            obj: Path::new("obj/a.o"),
            bmis: &[],
        };
        let commands = backend.unit_commands(&unit).unwrap();
        assert_eq!(commands.len(), 1, "{:?}", commands);
        assert_eq!(commands[0].program, Path::new("/opt/gcc/bin/g++-14"));
        assert_eq!(
            commands[0].args,
            [
                "-O2",
                "-DNDEBUG",
                "-DCMOD_FEATURE_FAST=1",
                "-Ibuild/gen",
                "-Iinclude",
                "-Werror",
                "/DUSER=1",
                "-std=c17",
                "-x",
                "c",
                "-Wno-complain-wrong-lang",
                "-MD",
                "-MF",
                "obj/a.o.d",
                "-c",
                "-o",
                "obj/a.o",
                "src/a.c",
            ]
        );
        assert_eq!(backend.key_salt(unit.source), Some("lang=c17"));
    }

    /// A GCC C unit keeps the package's C++-only flags, which it shares
    /// with the C++ units, and silences cc1's complaint about each one:
    /// under `-Werror` that complaint fails the compile for `-fno-rtti`,
    /// where a C++ build of the same unit succeeded. C++ units are not
    /// given the option.
    #[test]
    fn test_gcc_c_units_accept_cxx_only_flags() {
        let backend = GccBackend::from_config(&BackendConfig {
            cxx_standard: "20".to_string(),
            extra_flags: ["-fno-rtti", "-Wnon-virtual-dtor", "-Werror"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        });
        let unit = |source| CompileUnit {
            source: Path::new(source),
            kind: UnitKind::Implementation,
            obj: Path::new("obj/a.o"),
            bmis: &[],
        };
        let c = only_command(&backend, &unit("src/a.c"));
        assert_eq!(
            c[..9],
            [
                "-g",
                "-O0",
                "-fno-rtti",
                "-Wnon-virtual-dtor",
                "-Werror",
                "-std=c17",
                "-x",
                "c",
                "-Wno-complain-wrong-lang",
            ]
        );
        let cxx = only_command(&backend, &unit("src/a.cpp"));
        assert!(cxx.contains(&"-fno-rtti".to_string()), "{cxx:?}");
        assert!(
            !cxx.iter().any(|a| a.contains("complain-wrong-lang")),
            "{cxx:?}"
        );
    }

    /// GCC's C++ units keep the command line and keys they had before #174.
    #[test]
    fn test_gcc_cxx_unit_command_is_unchanged() {
        let backend = GccBackend::from_config(&package_config());
        for source in ["src/a.cpp", "src/a.cc", "src/a.cxx"] {
            let args = only_command(
                &backend,
                &CompileUnit {
                    source: Path::new(source),
                    kind: UnitKind::Implementation,
                    obj: Path::new("obj/a.o"),
                    bmis: &[],
                },
            );
            assert_eq!(
                args,
                [
                    "-std=c++20",
                    "-fmodules-ts",
                    "-O2",
                    "-DNDEBUG",
                    "-DCMOD_FEATURE_FAST=1",
                    "-Ibuild/gen",
                    "-Iinclude",
                    "-Xclang",
                    "-fmodules-embed-all-files",
                    "-Werror",
                    "/DUSER=1",
                    "-fmodule-mapper=obj/a.o.map",
                    "-MD",
                    "-MF",
                    "obj/a.o.d",
                    "-c",
                    "-o",
                    "obj/a.o",
                    source,
                ]
            );
            assert_eq!(backend.key_salt(Path::new(source)), None);
        }
        // Clang and MSVC never salt a key.
        let clang = ClangBackend::from_config(&package_config());
        let msvc = MsvcBackend::from_config(&package_config());
        for source in ["src/a.c", "src/a.cpp", "src/a.S"] {
            assert_eq!(clang.key_salt(Path::new(source)), None);
            assert_eq!(msvc.key_salt(Path::new(source)), None);
        }
    }

    /// #175: link.exe gets the dependency archives of an executable and a
    /// DLL, as the Clang and GCC linkers do; lib.exe never nests an archive.
    #[test]
    fn test_msvc_links_dependency_archives() {
        let backend = MsvcBackend::from_config(&BackendConfig::default());
        let objects = [
            Path::new("obj/main.o"),
            Path::new("dep/build/debug/libdep.a"),
            Path::new("other/dep.lib"),
        ];
        let exe = Path::new("build/debug/app");
        // ADR 0007: system libraries after every input, as `<name>.lib`
        // (one already named so as it is); frameworks never apply.
        let libs = LinkLibs::new(
            &["ws2_32".to_string(), "Bcrypt.LIB".to_string()],
            &["CoreFoundation".to_string()],
        );
        let none = LinkLibs::default();
        let (tool, args) = backend
            .link_args(
                &objects,
                exe,
                &Artifact::Executable {
                    path: exe.to_path_buf(),
                },
                &libs,
            )
            .unwrap();
        assert_eq!(tool, "link");
        assert_eq!(
            args,
            [
                "/nologo",
                "/SUBSYSTEM:CONSOLE",
                "/OUT:build/debug/app",
                "obj/main.o",
                "dep/build/debug/libdep.a",
                "other/dep.lib",
                "ws2_32.lib",
                "Bcrypt.LIB",
            ]
        );

        let dll = Path::new("build/debug/libapp.dll");
        let (tool, args) = backend
            .link_args(
                &objects,
                dll,
                &Artifact::SharedLib {
                    path: dll.to_path_buf(),
                },
                &none,
            )
            .unwrap();
        assert_eq!(tool, "link");
        assert_eq!(
            args,
            [
                "/nologo",
                "/DLL",
                "/OUT:build/debug/libapp.dll",
                "obj/main.o",
                "dep/build/debug/libdep.a",
                "other/dep.lib",
            ]
        );

        // A static library links nothing: lib.exe gets no libraries.
        let lib = Path::new("build/debug/libapp.a");
        let (tool, args) = backend
            .link_args(
                &objects,
                lib,
                &Artifact::StaticLib {
                    path: lib.to_path_buf(),
                },
                &libs,
            )
            .unwrap();
        assert_eq!(tool, "lib");
        assert_eq!(args, ["/nologo", "/OUT:build/debug/libapp.a", "obj/main.o"]);
        // Nothing to archive: no lib.exe at all.
        assert!(backend
            .link_args(
                &objects[1..],
                lib,
                &Artifact::StaticLib {
                    path: lib.to_path_buf(),
                },
                &none,
            )
            .is_none());
    }

    /// lib and link get their arguments in a response file, quoted as the
    /// C runtime splits them; non-ASCII text is UTF-16LE with a BOM.
    #[test]
    fn test_msvc_response_file_quotes_as_the_c_runtime_splits() {
        assert_eq!(msvc_quote("/OUT:C:\\b\\libx.a"), "/OUT:C:\\b\\libx.a");
        assert_eq!(
            msvc_quote("C:\\Program Files\\x.lib"),
            "\"C:\\Program Files\\x.lib\""
        );
        // Backslashes before the closing quote are doubled...
        assert_eq!(msvc_quote("C:\\a b\\"), "\"C:\\a b\\\\\"");
        // ...and before an escaped quote; elsewhere they stay single.
        assert_eq!(msvc_quote("a\\\"b"), "\"a\\\\\\\"b\"");
        assert_eq!(msvc_quote(""), "\"\"");

        let ascii = msvc_response_file(&["/nologo".to_string(), "C:\\a b\\x.obj".to_string()]);
        assert_eq!(ascii, b"/nologo\n\"C:\\a b\\x.obj\"\n");
        let unicode = msvc_response_file(&["C:\\Users\\Jos\u{e9}\\x.obj".to_string()]);
        assert_eq!(&unicode[..2], &[0xFF, 0xFE]);
        let text: Vec<u16> = unicode[2..]
            .chunks(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(
            String::from_utf16(&text).unwrap(),
            "C:\\Users\\Jos\u{e9}\\x.obj\n"
        );
    }

    /// A failed cl's message carries its command-line errors, which it
    /// prints to stderr, as well as its compile errors on stdout.
    #[test]
    fn test_msvc_diagnostics_carry_stdout_and_stderr() {
        assert_eq!(
            msvc_diagnostics(b"a.cc\r\na.cc(1): error C2065\r\n", b"\n"),
            "a.cc\r\na.cc(1): error C2065"
        );
        assert_eq!(
            msvc_diagnostics(
                b"",
                b"cl : Command line error D8021 : invalid numeric argument '/Wno-x'\r\n"
            ),
            "cl : Command line error D8021 : invalid numeric argument '/Wno-x'"
        );
        assert_eq!(msvc_diagnostics(b"out\n", b"err\n"), "out\nerr");
    }

    /// Each backend refuses the other's assembly.
    #[test]
    fn test_assembly_for_the_wrong_compiler_is_an_error() {
        let clang = ClangBackend::from_config(&package_config());
        let err = clang
            .unit_commands(&asm_unit("src/f.asm", "f.o"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("src/f.asm") && err.contains("ml64"), "{err}");
        let gcc = GccBackend::from_config(&package_config());
        assert!(gcc.unit_commands(&asm_unit("src/f.asm", "f.o")).is_err());
        let msvc = MsvcBackend::from_config(&package_config());
        let err = msvc
            .unit_commands(&asm_unit("src/f.S", "f.o"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("src/f.S") && err.contains(".asm"), "{err}");
    }

    /// ml64 gets the package's include directories and defines, cmod's and
    /// the user's, as /I and /D, and nothing else; `/Zi` in debug.
    #[test]
    fn test_ml64_command_line() {
        let tmp = tempfile::TempDir::new().unwrap();
        touch(&tmp.path().join("cl.exe"));
        touch(&tmp.path().join("ml64.exe"));
        let mut cfg = package_config();
        cfg.target = Some("x86_64-pc-windows-msvc".to_string());
        cfg.extra_flags
            .extend(["/W4".to_string(), "-I".to_string()]);
        let mut backend = MsvcBackend::from_config(&cfg);
        backend.cl_path = tmp.path().join("cl.exe");
        let commands = backend
            .unit_commands(&asm_unit("src/f.asm", "obj/f_asm.o"))
            .unwrap();
        assert_eq!(commands[0].program, tmp.path().join("ml64.exe"));
        assert_eq!(
            commands[0].args,
            [
                "/nologo",
                "/c",
                "/Ibuild/gen",
                "/Iinclude",
                "/DCMOD_FEATURE_FAST=1",
                "/DUSER=1",
                "/Foobj/f_asm.o",
                "/Tasrc/f.asm",
            ]
        );
        assert_eq!(
            masm_flags(&cfg.extra_flags).2,
            [
                "-Xclang",
                "-fmodules-embed-all-files",
                "-Werror",
                "/W4",
                "-I"
            ]
        );
        cfg.profile = Profile::Debug;
        let mut debug = MsvcBackend::from_config(&cfg);
        debug.cl_path = tmp.path().join("cl.exe");
        assert_eq!(
            debug.ml64_args(Path::new("f.asm"), Path::new("f.o"))[..3],
            ["/nologo", "/c", "/Zi"]
        );
    }

    /// ml64 must be next to cl: no PATH fallback, and the error names the
    /// directory. x86 and ARM64 toolchains are named as unsupported.
    #[test]
    fn test_ml64_missing_next_to_cl_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        touch(&tmp.path().join("cl.exe"));
        let mut backend = MsvcBackend::from_config(&BackendConfig {
            target: Some("x86_64-pc-windows-msvc".to_string()),
            ..Default::default()
        });
        backend.cl_path = tmp.path().join("cl.exe");
        let err = backend
            .unit_commands(&asm_unit("src/f.asm", "f.o"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("ml64.exe is not in")
                && err.contains(&tmp.path().display().to_string())
                && err.contains(&Path::new("src/f.asm").display().to_string()),
            "{err}"
        );
        touch(&tmp.path().join("ml.exe"));
        let err = backend.ml64_path().unwrap_err();
        assert!(err.contains("x86 toolchain"), "{err}");

        let arm = MsvcBackend::from_config(&BackendConfig {
            target: Some("aarch64-pc-windows-msvc".to_string()),
            ..Default::default()
        });
        let err = arm.ml64_path().unwrap_err();
        assert!(err.contains("x86-64 only"), "{err}");
    }

    /// Building commands has no side effects: the depfile of an earlier
    /// compile stays until `compile` runs.
    #[test]
    fn test_unit_commands_leave_the_build_directory_alone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let obj = tmp.path().join("a.o");
        let depfile = depfile::depfile_path(&obj, "d");
        touch(&depfile);
        let backend = ClangBackend::from_config(&package_config());
        backend
            .unit_commands(&CompileUnit {
                source: Path::new("src/a.cpp"),
                kind: UnitKind::Implementation,
                obj: &obj,
                bmis: &[],
            })
            .unwrap();
        assert!(depfile.exists());
    }

    #[test]
    fn test_asm_language_of() {
        assert_eq!(AsmLanguage::of(Path::new("a.S")), Some(AsmLanguage::Asm));
        assert_eq!(AsmLanguage::of(Path::new("a.s")), Some(AsmLanguage::Asm));
        assert_eq!(AsmLanguage::of(Path::new("a.asm")), Some(AsmLanguage::Masm));
        assert_eq!(AsmLanguage::of(Path::new("a.c")), None);
        assert_eq!(
            serde_json::to_string(&AsmLanguage::Masm).unwrap(),
            "\"masm\""
        );
    }

    #[test]
    fn test_find_in_dirs_probes_exe_suffix() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("cl.exe"), b"").unwrap();
        let dirs = vec![tmp.path().to_path_buf()];
        assert_eq!(
            find_in_dirs("cl", &dirs),
            Some(tmp.path().join("cl.exe")),
            "must find cl.exe when probing for cl"
        );
        assert_eq!(find_in_dirs("missing", &dirs), None);
    }

    #[test]
    fn test_msvc_sibling_tool_resolves_next_to_cl() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cl = tmp.path().join("cl.exe");
        std::fs::write(&cl, b"").unwrap();
        std::fs::write(tmp.path().join("link.exe"), b"").unwrap();

        let mut backend = MsvcBackend::from_config(&BackendConfig::default());
        backend.cl_path = cl;
        assert_eq!(backend.sibling_tool("link"), tmp.path().join("link.exe"));
        // Falls back to the bare name when no sibling exists (PATH lookup) —
        // never the coreutils `link` shadow, because callers only hit this
        // fallback when cl itself was bare.
        assert_eq!(
            backend.sibling_tool("nonexistent-tool"),
            PathBuf::from("nonexistent-tool")
        );
    }

    #[test]
    fn test_clang_scan_command_shape() {
        let backend = ClangBackend::from_config(&BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        });
        let scan = backend
            .scan_command(Path::new("src/m.ixx"), Path::new("out/0.d"), true)
            .unwrap();
        assert!(scan.p1689_file.is_none());
        let args: Vec<String> = scan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[..2], ["--format=p1689", "--"]);
        assert_eq!(args[2], backend.clang_path.to_string_lossy());
        assert!(args.contains(&"-std=c++20".to_string()), "{:?}", args);
        assert!(
            args.windows(2).any(|w| w == ["-x", "c++-module"]),
            "{:?}",
            args
        );
        assert!(
            args.windows(2).any(|w| w == ["-MF", "out/0.d"]),
            "{:?}",
            args
        );

        let plain = backend
            .scan_command(Path::new("src/main.cpp"), Path::new("out/0.d"), false)
            .unwrap();
        assert!(!plain.command.get_args().any(|a| a == "c++-module"));
    }

    #[test]
    fn test_gcc_included_headers_skip_mapper_and_cmis() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let obj = dir.join("obj/main.o");
        std::fs::create_dir_all(obj.parent().unwrap()).unwrap();
        std::fs::write(
            depfile::depfile_path(&obj, "d"),
            format!(
                "{obj}: {src} {hdr} {obj}.map {dir}/pcm/m.gcm {dir}/pcm/m.gcm.map\n",
                obj = obj.display(),
                src = dir.join("src/main.cpp").display(),
                hdr = dir.join("include/a.h").display(),
                dir = dir.display(),
            ),
        )
        .unwrap();
        let backend = GccBackend::from_config(&BackendConfig::default());
        let headers = backend
            .included_headers(&dir.join("src/main.cpp"), &obj)
            .unwrap();
        assert_eq!(headers, vec![dir.join("include/a.h")]);
    }

    #[test]
    fn test_backend_config_carries_all_knobs() {
        let cfg = BackendConfig {
            cxx_standard: "23".to_string(),
            profile: Profile::Release,
            stdlib: Some("libc++".to_string()),
            sysroot: Some(PathBuf::from("/sdk")),
            target: Some("x86_64-unknown-linux-gnu".to_string()),
            extra_flags: vec!["-DFOO=1".to_string()],
            lto: true,
            lto_mode: LtoMode::Thin,
            optimization: None,
            compiler_path: None,
            scan_deps_path: None,
        };
        let backend = make_backend(cmod_core::types::Compiler::Clang, &cfg).unwrap();
        let flags = backend.common_flags();
        assert!(flags.contains(&"-std=c++23".to_string()));
        assert!(flags.contains(&"-stdlib=libc++".to_string()));
        assert!(flags.contains(&"-DFOO=1".to_string()));
        assert!(flags.iter().any(|f| f.contains("x86_64-unknown-linux")));
    }

    #[test]
    fn test_fingerprint_changes_with_config() {
        let base = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let a = make_backend(cmod_core::types::Compiler::Clang, &base).unwrap();
        let b = make_backend(
            cmod_core::types::Compiler::Clang,
            &BackendConfig {
                cxx_standard: "23".to_string(),
                ..base.clone()
            },
        )
        .unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
        // Deterministic for identical config
        let a2 = make_backend(cmod_core::types::Compiler::Clang, &base).unwrap();
        assert_eq!(a.fingerprint(), a2.fingerprint());
    }

    #[test]
    fn test_parse_p1689_imports() {
        let json = r#"{
            "rules": [
                {
                    "primary-output": "test.o",
                    "requires": [
                        { "logical-name": "std" },
                        { "logical-name": "github.fmtlib.fmt" }
                    ]
                }
            ]
        }"#;
        let imports = parse_p1689_imports(json).unwrap();
        assert_eq!(imports, vec!["std", "github.fmtlib.fmt"]);
    }

    #[test]
    fn test_parse_p1689_empty() {
        let json = r#"{ "rules": [] }"#;
        let imports = parse_p1689_imports(json).unwrap();
        assert!(imports.is_empty());
    }

    #[test]
    fn test_common_flags_debug() {
        let backend = ClangBackend::new("20", Profile::Debug);
        let flags = backend.common_flags();
        assert!(flags.contains(&"-std=c++20".to_string()));
        assert!(flags.contains(&"-g".to_string()));
        assert!(flags.contains(&"-O0".to_string()));
    }

    #[test]
    fn test_common_flags_release() {
        let backend = ClangBackend::new("23", Profile::Release);
        let flags = backend.common_flags();
        assert!(flags.contains(&"-std=c++23".to_string()));
        assert!(flags.contains(&"-O2".to_string()));
        assert!(flags.contains(&"-DNDEBUG".to_string()));
    }

    #[test]
    fn test_common_flags_with_target() {
        let mut backend = ClangBackend::new("20", Profile::Debug);
        backend.target = Some("x86_64-unknown-linux-gnu".to_string());
        let flags = backend.common_flags();
        assert!(flags.contains(&"--target=x86_64-unknown-linux-gnu".to_string()));
    }

    #[test]
    fn test_common_flags_with_stdlib() {
        let mut backend = ClangBackend::new("20", Profile::Debug);
        backend.stdlib = Some("libc++".to_string());
        let flags = backend.common_flags();
        assert!(flags.contains(&"-stdlib=libc++".to_string()));
    }

    #[test]
    fn test_common_flags_with_extra_flags() {
        let mut backend = ClangBackend::new("20", Profile::Debug);
        backend.extra_flags = vec!["-fsanitize=address".to_string(), "-Wall".to_string()];
        let flags = backend.common_flags();
        assert!(flags.contains(&"-fsanitize=address".to_string()));
        assert!(flags.contains(&"-Wall".to_string()));
    }

    #[test]
    fn test_common_flags_lto_thin() {
        let mut backend = ClangBackend::new("20", Profile::Release);
        backend.lto = true;
        backend.lto_mode = LtoMode::Thin;
        let flags = backend.common_flags();
        assert!(flags.contains(&"-flto=thin".to_string()));
        assert!(!flags.contains(&"-flto=full".to_string()));
    }

    #[test]
    fn test_common_flags_lto_full() {
        let mut backend = ClangBackend::new("20", Profile::Release);
        backend.lto = true;
        backend.lto_mode = LtoMode::Full;
        let flags = backend.common_flags();
        assert!(flags.contains(&"-flto=full".to_string()));
        assert!(!flags.contains(&"-flto=thin".to_string()));
    }

    #[test]
    fn test_common_flags_lto_disabled() {
        let backend = ClangBackend::new("20", Profile::Release);
        let flags = backend.common_flags();
        assert!(!flags.iter().any(|f| f.starts_with("-flto")));
    }

    #[test]
    fn test_parse_p1689_multiple_rules() {
        let json = r#"{
            "rules": [
                {
                    "primary-output": "a.o",
                    "requires": [
                        { "logical-name": "base" }
                    ]
                },
                {
                    "primary-output": "b.o",
                    "requires": [
                        { "logical-name": "base" },
                        { "logical-name": "utils" }
                    ]
                }
            ]
        }"#;
        let imports = parse_p1689_imports(json).unwrap();
        assert_eq!(imports, vec!["base", "base", "utils"]);
    }

    #[test]
    fn test_parse_p1689_no_requires() {
        let json = r#"{
            "rules": [
                {
                    "primary-output": "standalone.o",
                    "provides": [
                        { "logical-name": "mymod", "is-interface": true }
                    ]
                }
            ]
        }"#;
        let imports = parse_p1689_imports(json).unwrap();
        assert!(imports.is_empty());
    }

    #[test]
    fn test_parse_p1689_invalid_json() {
        let result = parse_p1689_imports("not json");
        assert!(result.is_err());
    }

    #[test]
    fn test_find_executable_fallback() {
        // A nonexistent executable should fall back to the name itself
        let path = find_executable("definitely_not_a_real_executable_12345");
        assert_eq!(
            path,
            PathBuf::from("definitely_not_a_real_executable_12345")
        );
    }

    #[test]
    fn test_clang_backend_defaults() {
        let backend = ClangBackend::new("20", Profile::Debug);
        assert_eq!(backend.cxx_standard, "20");
        assert!(backend.stdlib.is_none());
        assert!(backend.target.is_none());
        assert!(backend.extra_flags.is_empty());
        assert!(matches!(backend.profile, Profile::Debug));
        assert!(backend.optimization.is_none());
    }

    #[test]
    fn test_common_flags_optimization_size() {
        let mut backend = ClangBackend::new("20", Profile::Release);
        backend.optimization = Some(OptimizationLevel::Size);
        let flags = backend.common_flags();
        assert!(flags.contains(&"-Os".to_string()));
        assert!(flags.contains(&"-DNDEBUG".to_string()));
        assert!(!flags.contains(&"-O2".to_string()));
    }

    #[test]
    fn test_common_flags_optimization_speed() {
        let mut backend = ClangBackend::new("20", Profile::Release);
        backend.optimization = Some(OptimizationLevel::Speed);
        let flags = backend.common_flags();
        assert!(flags.contains(&"-O3".to_string()));
        assert!(flags.contains(&"-DNDEBUG".to_string()));
        assert!(!flags.contains(&"-O2".to_string()));
    }

    #[test]
    fn test_common_flags_optimization_overrides_profile() {
        let mut backend = ClangBackend::new("20", Profile::Debug);
        // Even though profile is Debug, optimization level overrides it
        backend.optimization = Some(OptimizationLevel::Speed);
        let flags = backend.common_flags();
        assert!(flags.contains(&"-O3".to_string()));
        assert!(!flags.contains(&"-g".to_string()));
        assert!(!flags.contains(&"-O0".to_string()));
    }
}
