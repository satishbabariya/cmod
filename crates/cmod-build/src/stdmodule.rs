//! The standard library module (ADR 0009): finding the `std` and
//! `std.compat` sources a toolchain ships, from its module manifest.

use std::path::{Path, PathBuf};
use std::process::Command;

use cmod_core::types::Compiler;

/// The modules `import std;` and `import std.compat;` name.
pub const STD_MODULES: &[&str] = &["std", "std.compat"];

/// One standard library module a toolchain ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdModuleSource {
    /// Its module name: `std` or `std.compat`.
    pub name: String,
    /// The interface source to compile.
    pub source: PathBuf,
    /// System include directories its own compile needs (libc++'s).
    pub include_dirs: Vec<PathBuf>,
}

/// The modules a manifest lists, with paths resolved against the
/// manifest's directory. Two formats: the Clang/GCC one (`"modules"`, each
/// with `logical-name`, `source-path` and `local-arguments`), and MSVC's
/// (`"module-sources": ["std.ixx", ...]`, each named after its file).
pub fn parse_manifest(text: &str, manifest: &Path) -> Result<Vec<StdModuleSource>, String> {
    let json: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| format!("{} is not JSON: {}", manifest.display(), e))?;
    let dir = manifest.parent().unwrap_or(Path::new(""));
    let mut found = Vec::new();
    if let Some(modules) = json.get("modules").and_then(|m| m.as_array()) {
        for module in modules {
            let (Some(name), Some(source)) = (
                module.get("logical-name").and_then(|v| v.as_str()),
                module.get("source-path").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            let include_dirs = module
                .pointer("/local-arguments/system-include-directories")
                .and_then(|v| v.as_array())
                .map(|dirs| {
                    dirs.iter()
                        .filter_map(|d| d.as_str())
                        .map(|d| dir.join(d))
                        .collect()
                })
                .unwrap_or_default();
            found.push(StdModuleSource {
                name: name.to_string(),
                source: dir.join(source),
                include_dirs,
            });
        }
    } else if let Some(sources) = json.get("module-sources").and_then(|m| m.as_array()) {
        for source in sources.iter().filter_map(|s| s.as_str()) {
            let name = Path::new(source)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            found.push(StdModuleSource {
                name,
                source: dir.join(source),
                include_dirs: Vec::new(),
            });
        }
    }
    found.retain(|m| STD_MODULES.contains(&m.name.as_str()));
    if found.iter().any(|m| m.name == "std") {
        Ok(found)
    } else {
        Err(format!("{} lists no `std` module", manifest.display()))
    }
}

/// Where a toolchain's standard library module manifest may be, in the
/// order searched (ADR 0009, section 2): what the compiler reports, then
/// the layouts LLVM, Homebrew and Visual Studio install. `compiler` is the
/// driver (`clang++`, `g++`, `cl`), `target` the build's triple.
pub fn manifest_candidates(
    compiler: &Compiler,
    compiler_path: &Path,
    target: &str,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("CMOD_STD_MODULE_MANIFEST") {
        candidates.push(PathBuf::from(path));
    }
    let resolved = resolve_program(compiler_path);
    let bin = resolved.parent().map(Path::to_path_buf).unwrap_or_default();
    match compiler {
        Compiler::Clang => {
            if let Some(path) = ask(
                &resolved,
                &["-stdlib=libc++", "-print-library-module-manifest-path"],
            ) {
                candidates.push(path);
            }
            let lib = bin.join("..").join("lib");
            candidates.push(lib.join("c++").join("libc++.modules.json"));
            candidates.push(lib.join("libc++.modules.json"));
            candidates.push(lib.join(target).join("libc++.modules.json"));
        }
        Compiler::Gcc => {
            if let Some(path) = ask(&resolved, &["-print-file-name=libstdc++.modules.json"]) {
                candidates.push(path);
            }
        }
        Compiler::Msvc => {
            if let Some(dir) = std::env::var_os("VCToolsInstallDir") {
                candidates.push(PathBuf::from(dir).join("modules").join("modules.json"));
            }
            // cl.exe is <tools>\bin\Host<arch>\<arch>\cl.exe
            if let Some(tools) = bin.parent().and_then(Path::parent).and_then(Path::parent) {
                candidates.push(tools.join("modules").join("modules.json"));
            }
        }
    }
    candidates
}

/// The standard library modules of the toolchain, from the first manifest
/// of [`manifest_candidates`] that exists, or why there are none: the
/// places searched.
pub fn find_std_modules(
    compiler: &Compiler,
    compiler_path: &Path,
    target: &str,
) -> Result<(PathBuf, Vec<StdModuleSource>), String> {
    let candidates = manifest_candidates(compiler, compiler_path, target);
    for manifest in &candidates {
        if let Ok(text) = std::fs::read_to_string(manifest) {
            return parse_manifest(&text, manifest).map(|m| (manifest.clone(), m));
        }
    }
    let searched: Vec<String> = candidates.iter().map(|c| c.display().to_string()).collect();
    Err(format!(
        "found no standard library module manifest for {} ({}); searched: {}. \
         Set CMOD_STD_MODULE_MANIFEST to its path",
        compiler,
        compiler_path.display(),
        if searched.is_empty() {
            "nowhere".to_string()
        } else {
            searched.join(", ")
        }
    ))
}

/// `program` as a path: as it is when it names a directory, else found on
/// `PATH`, with links resolved, so `bin/` is the toolchain's.
fn resolve_program(program: &Path) -> PathBuf {
    let found = if program.components().count() > 1 {
        Some(program.to_path_buf())
    } else {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths).find_map(|dir| {
                [program.to_path_buf(), program.with_extension("exe")]
                    .into_iter()
                    .map(|p| dir.join(p))
                    .find(|p| p.is_file())
            })
        })
    };
    let found = found.unwrap_or_else(|| program.to_path_buf());
    std::fs::canonicalize(&found).unwrap_or(found)
}

/// The path `compiler args` prints, when it prints one that exists.
fn ask(compiler: &Path, args: &[&str]) -> Option<PathBuf> {
    let output = Command::new(compiler).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    (path.components().count() > 1 && path.is_file()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// libc++'s manifest, as LLVM installs it: paths relative to the file,
    /// and the include directory its compile needs.
    #[test]
    fn test_parse_libcxx_manifest() {
        let text = r#"{"version":1,"revision":1,"modules":[
            {"logical-name":"std","source-path":"../../share/libc++/v1/std.cppm","is-std-library":true,
             "local-arguments":{"system-include-directories":["../../share/libc++/v1"]}},
            {"logical-name":"std.compat","source-path":"../../share/libc++/v1/std.compat.cppm","is-std-library":true}]}"#;
        let manifest = Path::new("/llvm/lib/c++/libc++.modules.json");
        let modules = parse_manifest(text, manifest).unwrap();
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].name, "std");
        assert_eq!(
            modules[0].source,
            Path::new("/llvm/lib/c++/../../share/libc++/v1/std.cppm")
        );
        assert_eq!(
            modules[0].include_dirs,
            [Path::new("/llvm/lib/c++/../../share/libc++/v1")]
        );
        assert_eq!(modules[1].name, "std.compat");
        assert!(modules[1].include_dirs.is_empty());
    }

    /// GCC 15's manifest has no include directories.
    #[test]
    fn test_parse_libstdcxx_manifest() {
        let text = r#"{"version":1,"revision":1,"modules":[
            {"logical-name":"std","source-path":"../include/c++/15.3.0/bits/std.cc","is-std-library":true},
            {"logical-name":"std.compat","source-path":"../include/c++/15.3.0/bits/std.compat.cc","is-std-library":true}]}"#;
        let modules = parse_manifest(text, Path::new("/gcc/lib64/libstdc++.modules.json")).unwrap();
        assert_eq!(
            modules[0].source,
            Path::new("/gcc/lib64/../include/c++/15.3.0/bits/std.cc")
        );
    }

    /// MSVC's own format: the module is named after its file.
    #[test]
    fn test_parse_msvc_manifest() {
        let text = r#"{"version":1,"revision":0,"library":"microsoft/STL",
            "module-sources":["std.ixx","std.compat.ixx"]}"#;
        let modules = parse_manifest(text, Path::new("C:/VC/modules/modules.json")).unwrap();
        assert_eq!(
            modules.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["std", "std.compat"]
        );
        assert_eq!(modules[0].source, Path::new("C:/VC/modules/std.ixx"));
    }

    /// A manifest without `std` is no use, and a broken one says so.
    #[test]
    fn test_parse_manifest_without_std_is_an_error() {
        let path = Path::new("/x/m.json");
        assert!(parse_manifest(r#"{"modules":[]}"#, path)
            .unwrap_err()
            .contains("lists no `std` module"));
        assert!(parse_manifest("{", path).unwrap_err().contains("not JSON"));
    }

    /// LLVM's layouts beside the compiler are searched, the target's own
    /// library directory included; the override comes first.
    #[test]
    fn test_clang_candidates_include_llvm_layouts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let clang = bin.join("clang++");
        std::fs::write(&clang, "").unwrap();
        let candidates = manifest_candidates(&Compiler::Clang, &clang, "x86_64-unknown-linux-gnu");
        let lib = std::fs::canonicalize(&bin).unwrap().join("..").join("lib");
        for want in [
            lib.join("c++/libc++.modules.json"),
            lib.join("libc++.modules.json"),
            lib.join("x86_64-unknown-linux-gnu/libc++.modules.json"),
        ] {
            assert!(candidates.contains(&want), "{candidates:?} lacks {want:?}");
        }
    }
}
