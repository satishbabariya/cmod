//! Building the standard library module once per build (ADR 0009).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmod_build::compiler::{make_backend, BackendConfig, CompileUnit, CompilerBackend, UnitKind};
use cmod_build::stdmodule::{find_std_modules, STD_MODULES};
use cmod_core::error::CmodError;
use cmod_core::shell::Shell;
use cmod_core::types::Compiler;

/// The standard library modules a build has compiled: their BMIs, for the
/// compiles that import them, and their objects, for the programs that
/// link them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuiltStd {
    pub bmis: HashMap<String, PathBuf>,
    pub objs: Vec<PathBuf>,
    /// The language standard they were compiled with.
    pub cxx_standard: String,
    /// Their toolchain and settings ([`std_key`]): their directory's name.
    pub key: String,
}

/// One build's standard library modules, shared by every package in it
/// (path, git and workspace dependencies clone the root's). A host build
/// has its own.
#[derive(Debug)]
pub struct StdModuleBuilds {
    /// Where they are compiled: `build/<profile>/std` of the root.
    dir: PathBuf,
    /// The root's `cxx_standard`, which they are compiled with.
    cxx_standard: String,
    /// The root's compiler settings and compiler, which they are compiled
    /// with whichever package imports them first.
    root: Option<(BackendConfig, Compiler)>,
    built: Mutex<Option<BuiltStd>>,
}

impl StdModuleBuilds {
    /// For the build of the root `config`, whose folded `[build]` is
    /// `build`: its build directory, and its compiler and settings.
    pub fn for_root(
        config: &cmod_core::config::Config,
        build: &cmod_core::manifest::Build,
    ) -> Self {
        let (cfg, compiler, _) = super::build::setup_compiler(config, build, &[]);
        let mut builds =
            StdModuleBuilds::new(config.build_dir().join("std"), cfg.cxx_standard.clone());
        builds.root = Some((cfg, compiler));
        builds
    }

    pub fn new(dir: PathBuf, cxx_standard: String) -> Self {
        StdModuleBuilds {
            dir,
            cxx_standard,
            root: None,
            built: Mutex::new(None),
        }
    }

    /// The settings the modules are compiled with: the root's, or, for a
    /// build made without them, the caller's.
    fn settings<'a>(
        &'a self,
        cfg: &'a BackendConfig,
        compiler: &'a Compiler,
    ) -> (&'a BackendConfig, &'a Compiler) {
        match &self.root {
            Some((cfg, compiler)) => (cfg, compiler),
            None => (cfg, compiler),
        }
    }

    /// What this build has compiled so far. Every compile after it gets
    /// its BMIs, as MSVC and GCC need them to read a module that imports
    /// `std` even where the unit does not import it itself, and every
    /// program after it links its objects.
    pub fn current(&self) -> Option<BuiltStd> {
        self.built.lock().unwrap().clone()
    }

    /// What the last build in this directory compiled, when it was
    /// compiled for the toolchain and settings of `cfg` and its files are
    /// still there: `cmod test` links the code that build compiled.
    pub fn persisted(&self, cfg: &BackendConfig, compiler: &Compiler) -> Option<BuiltStd> {
        let (cfg, compiler) = self.settings(cfg, compiler);
        let text = std::fs::read_to_string(self.dir.join(LAST_BUILT)).ok()?;
        let built = parse_last_built(&text)?;
        let base = std_config(cfg);
        let probe = make_backend(compiler.clone(), &base).ok()?;
        let target = cfg.target.clone().unwrap_or_default();
        let (manifest, _) = find_std_modules(compiler, probe.compiler_path(), &target).ok()?;
        (built.key == std_key(probe.as_ref(), &manifest)
            && built.cxx_standard == self.cxx_standard
            && built.bmis.values().chain(&built.objs).all(|p| p.exists()))
        .then_some(built)
    }

    /// The modules of [`STD_MODULES`] among `imports`, the imports of a
    /// package `package` that nothing in it provides, compiled once for the
    /// build with `cfg`'s build-wide settings, or `None` when it imports
    /// neither. Fails when the toolchain has no std module, or when an
    /// earlier package of the build compiled it with another standard.
    pub fn ensure<'a>(
        &self,
        package: &str,
        imports: impl IntoIterator<Item = &'a String>,
        cfg: &BackendConfig,
        compiler: &Compiler,
        shell: &Shell,
    ) -> Result<Option<BuiltStd>, CmodError> {
        let mut wanted: BTreeSet<&str> = imports
            .into_iter()
            .map(String::as_str)
            .filter(|m| STD_MODULES.contains(m))
            .collect();
        if wanted.is_empty() {
            return Ok(None);
        }
        // std.compat imports std.
        wanted.insert("std");
        if cfg.cxx_standard != self.cxx_standard {
            return Err(standard_mismatch(
                package,
                &cfg.cxx_standard,
                &self.cxx_standard,
            ));
        }
        let mut built = self.built.lock().unwrap();
        if let Some(have) = built.as_ref() {
            if wanted.iter().all(|m| have.bmis.contains_key(*m)) {
                return Ok(Some(have.clone()));
            }
        }
        let (cfg, compiler) = self.settings(cfg, compiler);
        let fresh = compile_std(&self.dir, package, &wanted, cfg, compiler, shell)?;
        std::fs::write(self.dir.join(LAST_BUILT), last_built_text(&fresh))?;
        *built = Some(fresh.clone());
        Ok(Some(fresh))
    }
}

/// Fit `pcms`, the BMIs a package's compiles get, to the package's
/// language standard: the standard library modules stay only for a
/// package with the build's standard, the only one that may import them
/// (ADR 0009, section 3). Others never get them, whatever came before them
/// in the build.
pub fn fit_to_standard(
    pcms: &mut HashMap<String, PathBuf>,
    built: Option<&BuiltStd>,
    cxx_standard: &str,
) {
    match built {
        Some(std) if std.cxx_standard == cxx_standard => {
            pcms.extend(std.bmis.iter().map(|(n, p)| (n.clone(), p.clone())));
        }
        _ => {
            for name in STD_MODULES {
                pcms.remove(*name);
            }
        }
    }
}

/// Where a build records the modules it compiled, for a later command.
const LAST_BUILT: &str = "last-built";

/// `built` as lines of tab-separated fields: the standard, then each BMI
/// and each object.
fn last_built_text(built: &BuiltStd) -> String {
    let mut text = format!("standard\t{}\nkey\t{}\n", built.cxx_standard, built.key);
    let mut bmis: Vec<_> = built.bmis.iter().collect();
    bmis.sort();
    for (name, path) in bmis {
        text.push_str(&format!("bmi\t{}\t{}\n", name, path.display()));
    }
    for obj in &built.objs {
        text.push_str(&format!("obj\t{}\n", obj.display()));
    }
    text
}

fn parse_last_built(text: &str) -> Option<BuiltStd> {
    let mut built = BuiltStd::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["standard", s] => built.cxx_standard = s.to_string(),
            ["key", k] => built.key = k.to_string(),
            ["bmi", name, path] => {
                built.bmis.insert(name.to_string(), PathBuf::from(path));
            }
            ["obj", path] => built.objs.push(PathBuf::from(path)),
            _ => return None,
        }
    }
    (!built.bmis.is_empty()).then_some(built)
}

/// The standard library modules `text` imports (`import std;`, `import
/// std.compat;`, `export import std;`), for sources nothing scans: test
/// files.
pub fn std_imports(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in without_comments(text).lines() {
        // Several declarations may share a line
        for decl in line.split(';') {
            let decl = decl.trim_start();
            let decl = decl
                .strip_prefix("export")
                .filter(|rest| rest.starts_with(char::is_whitespace))
                .map(str::trim_start)
                .unwrap_or(decl);
            let Some(rest) = decl.strip_prefix("import") else {
                continue;
            };
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let name = rest.trim();
            if STD_MODULES.contains(&name) && !found.iter().any(|f| f == name) {
                found.push(name.to_string());
            }
        }
    }
    found
}

/// `text` with its `//` and `/* */` comments replaced by spaces, newlines
/// kept. String literals are not told apart: an import is never in one.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

fn standard_mismatch(package: &str, wants: &str, built: &str) -> CmodError {
    CmodError::BuildFailed {
        reason: format!(
            "{} imports `std` with cxx_standard = \"{}\", but this build compiles the \
             standard library module with the root's, \"{}\": a module and the code \
             importing it must use one standard (ADR 0009). Give {} the root's \
             cxx_standard",
            package, wants, built, package
        ),
    }
}

/// The settings the std module is compiled with: the build-wide ones of
/// `cfg` (standard, stdlib, sysroot, target, profile, optimization, the
/// compiler), none of a package's flags.
fn std_config(cfg: &BackendConfig) -> BackendConfig {
    BackendConfig {
        cxx_standard: cfg.cxx_standard.clone(),
        profile: cfg.profile,
        stdlib: cfg.stdlib.clone(),
        sysroot: cfg.sysroot.clone(),
        target: cfg.target.clone(),
        optimization: cfg.optimization,
        compiler_path: cfg.compiler_path.clone(),
        scan_deps_path: cfg.scan_deps_path.clone(),
        ..Default::default()
    }
}

/// Why `import std;` cannot work with this toolchain, if it cannot
/// (ADR 0009, section 5).
fn unsupported(backend: &dyn CompilerBackend, cfg: &BackendConfig, target: &str) -> Option<String> {
    let standard: u32 = cfg
        .cxx_standard
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .unwrap_or(20);
    if standard < 20 && standard > 3 {
        return Some(format!(
            "modules need C++20 or later, and cxx_standard is \"{}\"",
            cfg.cxx_standard
        ));
    }
    if backend.kind() == Compiler::Clang {
        let banner = std::process::Command::new(backend.compiler_path())
            .arg("--version")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if banner.contains("Apple clang") {
            return Some(
                "Apple Clang ships no standard library module: use LLVM's Clang \
                 (CXX, and SCAN_DEPS for its clang-scan-deps)"
                    .to_string(),
            );
        }
        let apple = target.contains("-apple-");
        if !apple && cfg.stdlib.as_deref() != Some("libc++") {
            return Some(
                "with Clang it is libc++'s, so the build must use libc++: set \
                 [toolchain] stdlib = \"libc++\""
                    .to_string(),
            );
        }
    }
    None
}

/// Compile `wanted` (`std` first) into `dir/<key>/`, or reuse what an
/// earlier build compiled there with the same toolchain and settings.
fn compile_std(
    dir: &Path,
    package: &str,
    wanted: &BTreeSet<&str>,
    cfg: &BackendConfig,
    compiler: &Compiler,
    shell: &Shell,
) -> Result<BuiltStd, CmodError> {
    let cannot = |why: String| CmodError::BuildFailed {
        reason: format!("{} imports `std`, but {} (ADR 0009)", package, why),
    };
    let base = std_config(cfg);
    let probe = make_backend(compiler.clone(), &base)?;
    let target = cfg.target.clone().unwrap_or_default();
    if let Some(why) = unsupported(probe.as_ref(), cfg, &target) {
        return Err(cannot(why));
    }
    let (manifest, modules) =
        find_std_modules(compiler, probe.compiler_path(), &target).map_err(cannot)?;
    if *compiler == Compiler::Gcc && modules.is_empty() {
        return Err(cannot("GCC ships it from GCC 15".to_string()));
    }
    let key = std_key(probe.as_ref(), &manifest);
    let out = dir.join(&key);
    std::fs::create_dir_all(&out)?;

    let mut built = BuiltStd {
        cxx_standard: cfg.cxx_standard.clone(),
        key: key.clone(),
        ..Default::default()
    };
    for name in STD_MODULES.iter().filter(|m| wanted.contains(*m)) {
        let module = modules
            .iter()
            .find(|m| m.name == *name)
            .ok_or_else(|| cannot(format!("{} lists no `{}` module", manifest.display(), name)))?;
        let mut module_cfg = base.clone();
        if *compiler == Compiler::Clang {
            module_cfg
                .extra_flags
                .push("-Wno-reserved-module-identifier".to_string());
        }
        for include in &module.include_dirs {
            module_cfg
                .extra_flags
                .push(format!("-isystem{}", include.display()));
        }
        let backend = make_backend(compiler.clone(), &module_cfg)?;
        let bmi = out.join(format!("{}.{}", name, backend.bmi_extension()));
        let obj = out.join(format!("{}.o", name));
        let deps: Vec<(&str, &Path)> = built
            .bmis
            .iter()
            .map(|(n, p)| (n.as_str(), p.as_path()))
            .collect();
        let stamp = out.join(format!("{}.stamp", name));
        let wanted_stamp = stamp_text(backend.as_ref(), &module.source, &obj);
        let current = bmi.exists()
            && obj.exists()
            && wanted_stamp.is_some()
            && std::fs::read_to_string(&stamp).ok() == wanted_stamp;
        if !current {
            backend.compile(&CompileUnit {
                source: &module.source,
                kind: UnitKind::Interface { bmi: &bmi },
                obj: &obj,
                bmis: &deps,
            })?;
            shell.status("Compiled", format!("standard library module `{}`", name));
            if let Some(text) = stamp_text(backend.as_ref(), &module.source, &obj) {
                std::fs::write(&stamp, text)?;
            }
        }
        built.bmis.insert(name.to_string(), bmi);
        built.objs.push(obj);
    }
    Ok(built)
}

/// The directory name of a toolchain and its settings: the backend's
/// fingerprint and version, and the manifest it found.
fn std_key(backend: &dyn CompilerBackend, manifest: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(backend.fingerprint());
    hasher.update(backend.version());
    hasher.update(backend.compiler_path().display().to_string());
    hasher.update(manifest.display().to_string());
    // Its contents too: the sources and include directories come from it
    hasher.update(std::fs::read(manifest).unwrap_or_default());
    hasher
        .finalize()
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// What a compile of `source` into `obj` read, with modification times,
/// for deciding whether it is still current: `None` when the compiler
/// reported no headers, so it is always compiled again.
fn stamp_text(backend: &dyn CompilerBackend, source: &Path, obj: &Path) -> Option<String> {
    let mut files = vec![source.to_path_buf()];
    files.extend(backend.included_headers(source, obj)?);
    let mut text = String::new();
    for file in files {
        let mtime = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        text.push_str(&format!("{} {}\n", mtime, file.display()));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a build compiled is written down for a later command, its key
    /// included, which `persisted` checks against the toolchain.
    #[test]
    fn test_last_built_is_read_back() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("std");
        std::fs::create_dir_all(&dir).unwrap();
        let bmi = dir.join("a b/std.pcm");
        let obj = dir.join("a b/std.o");
        let built = BuiltStd {
            bmis: HashMap::from([("std".to_string(), bmi.clone())]),
            objs: vec![obj.clone()],
            cxx_standard: "20".to_string(),
            key: "0123abcd".to_string(),
        };
        let text = last_built_text(&built);
        assert_eq!(parse_last_built(&text), Some(built));
        // In memory, a new build has compiled nothing yet.
        let builds = StdModuleBuilds::new(dir.clone(), "20".to_string());
        assert!(builds.current().is_none());
    }

    /// The std BMIs reach packages with the build's standard and no
    /// other, even when an earlier package put them in the map.
    #[test]
    fn test_fit_to_standard() {
        let built = BuiltStd {
            bmis: HashMap::from([("std".to_string(), PathBuf::from("std.pcm"))]),
            objs: vec![PathBuf::from("std.o")],
            cxx_standard: "20".to_string(),
            key: "k".to_string(),
        };
        let mut pcms = HashMap::from([("fmt".to_string(), PathBuf::from("fmt.pcm"))]);
        fit_to_standard(&mut pcms, Some(&built), "20");
        assert_eq!(pcms.len(), 2);
        fit_to_standard(&mut pcms, Some(&built), "17");
        assert_eq!(pcms.keys().collect::<Vec<_>>(), ["fmt"]);
        fit_to_standard(&mut pcms, None, "20");
        assert_eq!(pcms.len(), 1);
    }

    #[test]
    fn test_std_imports_in_text() {
        let text = "#include <cstdio>\nimport std; // the standard library\n\
                    export import std.compat ;\nimport fmt;\nimport stdx;\nimportant();\n";
        assert_eq!(std_imports(text), ["std", "std.compat"]);
        assert!(std_imports("import fmt;\n").is_empty());
        // Commented out, it is no import
        assert!(
            std_imports("// import std;\n/* import std;\n import std.compat; */\nint x;\n")
                .is_empty()
        );
        assert_eq!(std_imports("/* a */ import std; int main() {}\n"), ["std"]);
    }

    /// Only std and std.compat are built; a package importing neither
    /// gets nothing and compiles nothing.
    #[test]
    fn test_no_std_import_builds_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let builds = StdModuleBuilds::new(tmp.path().join("std"), "20".to_string());
        let cfg = BackendConfig::default();
        let imports = ["fmt".to_string(), "nlohmann.json".to_string()];
        let got = builds
            .ensure(
                "app",
                &imports,
                &cfg,
                &Compiler::Clang,
                &Shell::new(cmod_core::shell::Verbosity::Quiet),
            )
            .unwrap();
        assert!(got.is_none());
        assert!(builds.current().is_none());
        assert!(!tmp.path().join("std").exists());
    }

    /// A package with another standard than the one the build compiled std
    /// with is refused, naming it.
    #[test]
    fn test_another_standard_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let builds = StdModuleBuilds::new(tmp.path().join("std"), "20".to_string());
        *builds.built.lock().unwrap() = Some(BuiltStd {
            bmis: HashMap::from([("std".to_string(), PathBuf::from("std.pcm"))]),
            objs: vec![PathBuf::from("std.o")],
            cxx_standard: "20".to_string(),
            key: "k".to_string(),
        });
        let cfg = BackendConfig {
            cxx_standard: "23".to_string(),
            ..Default::default()
        };
        let err = builds
            .ensure(
                "dep",
                &["std".to_string()],
                &cfg,
                &Compiler::Clang,
                &Shell::new(cmod_core::shell::Verbosity::Quiet),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("dep imports `std` with cxx_standard = \"23\""),
            "{err}"
        );
        // The same standard reuses it.
        let same = BackendConfig {
            cxx_standard: "20".to_string(),
            ..Default::default()
        };
        let got = builds
            .ensure(
                "dep",
                &["std".to_string()],
                &same,
                &Compiler::Clang,
                &Shell::new(cmod_core::shell::Verbosity::Quiet),
            )
            .unwrap()
            .unwrap();
        assert_eq!(got.objs, [PathBuf::from("std.o")]);
    }
}
