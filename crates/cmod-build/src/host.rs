//! Host builds of code generators (ADR 0006): the triple a tool is built
//! for, the directory its build writes to, and the record of the hash of
//! the executable it linked, which is checked before the tool runs.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use cmod_core::cfg::CfgContext;
use cmod_core::error::CmodError;
use cmod_core::types::Compiler;
use serde::{Deserialize, Serialize};

use crate::compiler::CompilerBackend;

/// The environment variable that names the host triple, instead of the
/// host compiler's default ([`host_triple`]).
pub const HOST_TARGET_VAR: &str = "HOST_TARGET";

/// The record of a host build's tool, in its host directory.
pub const TOOL_RECORD: &str = ".cmod-tool.json";

/// The first non-empty line `command` prints on stdout, trimmed, when it
/// runs and succeeds.
pub(crate) fn first_line_of(command: &mut Command) -> Option<String> {
    let out = command.output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// The triple host tools are built for (ADR 0006 section 5): `host_target`
/// (the value of [`HOST_TARGET_VAR`]) when it is set and not empty, else
/// the default of `backend`'s compiler ([`CompilerBackend::default_triple`]):
/// Clang's `-print-target-triple`, GCC's `-dumpmachine`, the `Host<arch>`
/// directory of MSVC's `cl.exe`. Never the triple cmod was compiled for,
/// which spells every x86-64 Linux `-gnu`.
pub fn host_triple(
    backend: &dyn CompilerBackend,
    host_target: Option<&OsStr>,
) -> Result<String, CmodError> {
    if let Some(value) = host_target {
        let value = value.to_string_lossy();
        let value = value.trim();
        if !value.is_empty() {
            return Ok(value.to_string());
        }
    }
    backend
        .default_triple()
        .ok_or_else(|| CmodError::BuildFailed {
            reason: format!(
                "cannot tell which triple to build host tools for: {} did not say ({}); set {} \
             to the host's triple",
                backend.compiler_path().display(),
                match backend.kind() {
                    Compiler::Clang => "`-print-target-triple`",
                    Compiler::Gcc => "`-dumpmachine`",
                    Compiler::Msvc => "cl.exe is not in a `Host<arch>\\<arch>` directory",
                },
                HOST_TARGET_VAR
            ),
        })
}

/// The `Host<arch>` and target `<arch>` directories `cl` is in (its
/// parent and grandparent, as Visual Studio lays out
/// `bin\Host<host>\<target>\cl.exe`), lower-cased: `("x64", "arm64")` for
/// `...\bin\Hostx64\arm64\cl.exe`. `None` for any other layout.
pub fn msvc_cl_arches(cl: &Path) -> Option<(String, String)> {
    // Split on both separators: the path may come from a Windows
    // environment while this runs elsewhere (and in tests).
    let text = cl.to_string_lossy();
    let parts: Vec<&str> = text.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let [.., host, target, _cl] = parts.as_slice() else {
        return None;
    };
    let host = host.to_ascii_lowercase();
    let arch = host.strip_prefix("host")?;
    if arch.is_empty() {
        return None;
    }
    Some((arch.to_string(), target.to_ascii_lowercase()))
}

/// The triple of an MSVC architecture directory name (`x64`, `x86`,
/// `arm64`, `arm`), as [`msvc_cl_arches`] returns it.
pub fn msvc_arch_triple(arch: &str) -> Option<&'static str> {
    match arch.to_ascii_lowercase().as_str() {
        "x64" | "amd64" => Some("x86_64-pc-windows-msvc"),
        "x86" => Some("i686-pc-windows-msvc"),
        "arm64" => Some("aarch64-pc-windows-msvc"),
        "arm" => Some("thumbv7a-pc-windows-msvc"),
        _ => None,
    }
}

/// Whether the triples `a` and `b` name the same platform: the same
/// architecture, OS and environment once normalised, so the vendor and an
/// OS version do not count (`x86_64-unknown-linux-gnu`,
/// `x86_64-pc-linux-gnu` and GCC's `x86_64-linux-gnu` are one platform;
/// `arm64-apple-darwin` and `arm64-apple-darwin27.2.0` too). An
/// environment left out of either matches any.
pub fn same_platform(a: &str, b: &str) -> bool {
    let (a, b) = (CfgContext::platform(a), CfgContext::platform(b));
    a.arch() == b.arch()
        && a.os() == b.os()
        && (a.env() == b.env() || a.env().is_empty() || b.env().is_empty())
}

/// The name of the directory under a package's `build/host/` its host
/// build writes to: `<triple>-<compiler>`, the triple normalised
/// ([`cmod_core::cfg::normalize_triple`]) so a new OS version does not
/// leave the tools built before it behind. Keyed by compiler family as
/// well, so two roots building one local package with different compilers
/// do not thrash it.
pub fn host_dir_name(triple: &str, compiler: &Compiler) -> String {
    format!("{}-{}", cmod_core::cfg::normalize_triple(triple), compiler)
}

/// Whether `triple` names a Windows target, whose executables end in
/// `.exe`.
fn is_windows(triple: &str) -> bool {
    CfgContext::platform(triple).family() == "windows"
}

/// The executable a host build of the package `name` for `triple` links
/// in `host_dir`: `<host_dir>/<name>`, `.exe` on Windows (ADR 0006
/// section 5). The link names its output `<name>`, and a Windows linker
/// may add `.exe`, so whichever of the two exists is the tool; when
/// neither does, the one the platform uses.
pub fn tool_path(host_dir: &Path, name: &str, triple: &str) -> PathBuf {
    let plain = host_dir.join(crate::plan::sanitize_name(name));
    let exe = plain.with_extension("exe");
    let windows = is_windows(triple);
    let (first, second) = if windows { (exe, plain) } else { (plain, exe) };
    if !first.is_file() && second.is_file() {
        second
    } else {
        first
    }
}

/// What [`TOOL_RECORD`] holds: the executable's file name and the SHA-256
/// of its bytes when cmod linked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ToolRecord {
    tool: String,
    sha256: String,
}

/// The SHA-256 of the file at `path`, hex.
pub fn tool_hash(path: &Path) -> Result<String, CmodError> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path)?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

/// The hash recorded for `tool` in its host directory (the tool's parent),
/// if there is a record and it names that file.
pub fn recorded_tool_hash(tool: &Path) -> Option<String> {
    let record = tool.parent()?.join(TOOL_RECORD);
    let text = std::fs::read_to_string(record).ok()?;
    let record: ToolRecord = serde_json::from_str(&text).ok()?;
    (Some(record.tool.as_str()) == tool.file_name().and_then(OsStr::to_str))
        .then_some(record.sha256)
}

/// Record the hash of `tool`, just linked, in its host directory, and
/// return it. The record is written to a temporary file and renamed into
/// place, so it is never half-written.
pub fn record_tool(tool: &Path) -> Result<String, CmodError> {
    let hash = tool_hash(tool)?;
    let dir = tool.parent().unwrap_or(Path::new("."));
    let record = ToolRecord {
        tool: tool
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string(),
        sha256: hash.clone(),
    };
    let text = serde_json::to_string_pretty(&record).map_err(|e| CmodError::BuildFailed {
        reason: format!("cannot record the tool {}: {}", tool.display(), e),
    })?;
    let tmp = dir.join(format!("{}.tmp", TOOL_RECORD));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, dir.join(TOOL_RECORD))?;
    Ok(hash)
}

/// What a host directory holds for a tool, before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolState {
    /// No executable.
    Missing,
    /// The executable cmod linked, unchanged since: its hash.
    Linked(String),
    /// An executable that is not the one cmod linked (replaced or edited
    /// after the link, or never recorded): it must be relinked, not run.
    Changed,
}

/// The state of `tool` against its record ([`record_tool`]).
pub fn tool_state(tool: &Path) -> Result<ToolState, CmodError> {
    if !tool.is_file() {
        return Ok(ToolState::Missing);
    }
    let hash = tool_hash(tool)?;
    Ok(match recorded_tool_hash(tool) {
        Some(recorded) if recorded == hash => ToolState::Linked(hash),
        _ => ToolState::Changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::{BackendConfig, ClangBackend, GccBackend, MsvcBackend};

    #[test]
    fn msvc_cl_arches_reads_the_host_and_target_directories() {
        let cl = Path::new(
            r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC\14.40.33807\bin\Hostx64\x64\cl.exe",
        );
        assert_eq!(msvc_cl_arches(cl), Some(("x64".into(), "x64".into())));
        let cross = Path::new(r"C:\VC\Tools\MSVC\14.40\bin\HostX64\ARM64\cl.exe");
        assert_eq!(msvc_cl_arches(cross), Some(("x64".into(), "arm64".into())));
        let arm = Path::new("/vs/bin/Hostarm64/arm64/cl.exe");
        assert_eq!(msvc_cl_arches(arm), Some(("arm64".into(), "arm64".into())));
        // Any other layout says nothing.
        assert_eq!(msvc_cl_arches(Path::new("cl")), None);
        assert_eq!(msvc_cl_arches(Path::new(r"C:\tools\x64\cl.exe")), None);
        assert_eq!(msvc_cl_arches(Path::new(r"C:\bin\Host\x64\cl.exe")), None);
    }

    #[test]
    fn msvc_arches_map_to_triples() {
        assert_eq!(msvc_arch_triple("x64"), Some("x86_64-pc-windows-msvc"));
        assert_eq!(msvc_arch_triple("X86"), Some("i686-pc-windows-msvc"));
        assert_eq!(msvc_arch_triple("arm64"), Some("aarch64-pc-windows-msvc"));
        assert_eq!(msvc_arch_triple("mips"), None);
    }

    #[test]
    fn msvc_default_triple_is_the_host_directory() {
        let mut backend = MsvcBackend::from_config(&BackendConfig::default());
        backend.cl_path = PathBuf::from(r"C:\VC\bin\HostX64\arm64\cl.exe");
        assert_eq!(
            backend.default_triple().as_deref(),
            Some("x86_64-pc-windows-msvc")
        );
        backend.cl_path = PathBuf::from("cl");
        assert_eq!(backend.default_triple(), None);
    }

    /// `HOST_TARGET` wins; empty is unset; without it the compiler is asked,
    /// and a compiler that cannot be asked is an error naming the variable.
    #[test]
    fn host_triple_prefers_host_target_and_names_it_when_it_cannot_tell() {
        let mut clang = ClangBackend::new("20", cmod_core::types::Profile::Release);
        clang.clang_path = PathBuf::from("/nonexistent/clang++");
        assert_eq!(
            host_triple(&clang, Some(OsStr::new(" riscv64-unknown-linux-gnu\n"))).unwrap(),
            "riscv64-unknown-linux-gnu"
        );
        let err = host_triple(&clang, Some(OsStr::new(""))).unwrap_err();
        assert!(
            err.to_string().contains("-print-target-triple")
                && err.to_string().contains("HOST_TARGET"),
            "{err}"
        );
        let mut gcc = GccBackend::from_config(&BackendConfig::default());
        gcc.gxx_path = PathBuf::from("/nonexistent/g++");
        let err = host_triple(&gcc, None).unwrap_err().to_string();
        assert!(err.contains("-dumpmachine"), "{err}");
    }

    /// The compiler on this machine, when there is one, reports a triple
    /// for its own platform.
    #[test]
    fn clang_default_triple_is_this_platform() {
        let clang = ClangBackend::new("20", cmod_core::types::Profile::Release);
        let Some(triple) = clang.default_triple() else {
            return; // no clang here
        };
        assert_eq!(
            CfgContext::platform(&triple).os(),
            std::env::consts::OS,
            "{triple}"
        );
        assert!(!triple.contains('\n'));
    }

    #[test]
    fn same_platform_ignores_vendor_and_versions() {
        assert!(same_platform(
            "x86_64-unknown-linux-gnu",
            "x86_64-pc-linux-gnu"
        ));
        assert!(same_platform(
            "x86_64-unknown-linux-gnu",
            "x86_64-linux-gnu"
        ));
        assert!(same_platform(
            "arm64-apple-darwin",
            "arm64-apple-darwin27.2.0"
        ));
        assert!(same_platform(
            "aarch64-apple-darwin",
            "arm64-apple-macosx14.0"
        ));
        assert!(same_platform("x86_64-linux", "x86_64-pc-linux-gnu"));
        assert!(!same_platform(
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu"
        ));
        assert!(!same_platform("x86_64-apple-darwin", "arm64-apple-darwin"));
        assert!(!same_platform(
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl"
        ));
        assert!(!same_platform(
            "x86_64-pc-windows-msvc",
            "x86_64-pc-windows-gnu"
        ));
    }

    #[test]
    fn host_dir_name_is_the_normalised_triple_and_the_compiler() {
        assert_eq!(
            host_dir_name("arm64-apple-darwin27.2.0", &Compiler::Clang),
            "aarch64-apple-darwin-clang"
        );
        assert_eq!(
            host_dir_name("x86_64-linux-gnu", &Compiler::Gcc),
            "x86_64-linux-gnu-gcc"
        );
        assert_eq!(
            host_dir_name("x86_64-pc-windows-msvc", &Compiler::Msvc),
            "x86_64-pc-windows-msvc-msvc"
        );
    }

    #[test]
    fn tool_path_is_the_package_name_with_exe_on_windows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        assert_eq!(
            tool_path(dir, "mkinc", "x86_64-unknown-linux-gnu"),
            dir.join("mkinc")
        );
        assert_eq!(
            tool_path(dir, "mkinc", "x86_64-pc-windows-msvc"),
            dir.join("mkinc.exe")
        );
        // A name is sanitised as the link names its output.
        assert_eq!(
            tool_path(dir, "github.com/acme/mkinc", "aarch64-apple-darwin"),
            dir.join("github_com_acme_mkinc")
        );
        // Whichever one the linker wrote.
        std::fs::write(dir.join("mkinc"), "x").unwrap();
        assert_eq!(
            tool_path(dir, "mkinc", "x86_64-pc-windows-msvc"),
            dir.join("mkinc")
        );
        std::fs::write(dir.join("mkinc.exe"), "x").unwrap();
        assert_eq!(
            tool_path(dir, "mkinc", "x86_64-pc-windows-msvc"),
            dir.join("mkinc.exe")
        );
        assert_eq!(
            tool_path(dir, "mkinc", "x86_64-unknown-linux-gnu"),
            dir.join("mkinc")
        );
    }

    /// A linked tool is recorded; the same bytes stay linked, other bytes
    /// (or no record) are a change, and no file is missing.
    #[test]
    fn tool_state_follows_the_record() {
        let tmp = tempfile::TempDir::new().unwrap();
        let tool = tmp.path().join("mkinc");
        assert_eq!(tool_state(&tool).unwrap(), ToolState::Missing);
        std::fs::write(&tool, "v1").unwrap();
        assert_eq!(tool_state(&tool).unwrap(), ToolState::Changed);
        let hash = record_tool(&tool).unwrap();
        assert_eq!(hash, tool_hash(&tool).unwrap());
        assert_eq!(tool_state(&tool).unwrap(), ToolState::Linked(hash.clone()));
        assert_eq!(recorded_tool_hash(&tool), Some(hash.clone()));
        // Rewritten with the same bytes: still the linked tool.
        std::fs::write(&tool, "v1").unwrap();
        assert_eq!(tool_state(&tool).unwrap(), ToolState::Linked(hash));
        // Replaced after the link.
        std::fs::write(&tool, "evil").unwrap();
        assert_eq!(tool_state(&tool).unwrap(), ToolState::Changed);
        // A record of another file says nothing about this one.
        let other = tmp.path().join("mkinc.exe");
        std::fs::write(&other, "evil").unwrap();
        assert_eq!(recorded_tool_hash(&other), None);
        assert_eq!(tool_state(&other).unwrap(), ToolState::Changed);
        assert!(!tmp.path().join(format!("{}.tmp", TOOL_RECORD)).exists());
    }
}
