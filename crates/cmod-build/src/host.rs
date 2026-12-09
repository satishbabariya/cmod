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

/// The environment variable that names the compiler driver host tools are
/// built with, instead of the target build's ([`HostEnv::cxx`]).
pub const HOST_CXX_VAR: &str = "HOST_CXX";

/// The environment variable that names Clang's dependency scanner for host
/// builds ([`HostEnv::scan_deps`]); `SCAN_DEPS` goes with `CXX`, the target
/// build's driver.
pub const HOST_SCAN_DEPS_VAR: &str = "HOST_SCAN_DEPS";

/// The record of a host build's tool, in its host directory.
pub const TOOL_RECORD: &str = ".cmod-tool.json";

/// What the environment says about host builds (ADR 0006 section 5): an
/// empty value is unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostEnv {
    /// `HOST_CXX`: the driver host tools are built with, of the build's
    /// compiler family, instead of the target build's (`CXX`, or the
    /// family's driver on `PATH`).
    pub cxx: Option<PathBuf>,
    /// `HOST_TARGET`: the host triple, instead of the host driver's
    /// default ([`host_triple`]).
    pub target: Option<String>,
    /// `HOST_SCAN_DEPS`: Clang's `clang-scan-deps` for host builds, instead
    /// of the one beside `HOST_CXX` (or, without it, `SCAN_DEPS` or the one
    /// beside the target build's driver). Other families ignore it.
    pub scan_deps: Option<PathBuf>,
}

impl HostEnv {
    /// The values `HOST_CXX` and `HOST_TARGET` would have: trimmed, and
    /// `None` when empty.
    pub fn from_vars(cxx: Option<&OsStr>, target: Option<&OsStr>) -> Self {
        HostEnv {
            cxx: env_text(cxx).map(PathBuf::from),
            target: env_text(target),
            scan_deps: None,
        }
    }

    /// With `scan_deps` as the value `HOST_SCAN_DEPS` would have: trimmed,
    /// and `None` when empty.
    pub fn with_scan_deps(mut self, scan_deps: Option<&OsStr>) -> Self {
        self.scan_deps = env_text(scan_deps).map(PathBuf::from);
        self
    }

    /// `HOST_CXX`, `HOST_TARGET` and `HOST_SCAN_DEPS` from cmod's
    /// environment.
    pub fn from_env() -> Self {
        Self::from_vars(
            std::env::var_os(HOST_CXX_VAR).as_deref(),
            std::env::var_os(HOST_TARGET_VAR).as_deref(),
        )
        .with_scan_deps(std::env::var_os(HOST_SCAN_DEPS_VAR).as_deref())
    }
}

/// An environment variable's value, trimmed; `None` when unset or empty.
fn env_text(value: Option<&OsStr>) -> Option<String> {
    value
        .map(|v| v.to_string_lossy().trim().to_string())
        .filter(|v| !v.is_empty())
}

/// What decides whether a build can build its host tools (ADR 0006
/// section 5; see [`check_host_build`]).
#[derive(Debug, Clone)]
pub struct HostCheck<'a> {
    /// The package whose tool steps need the tools, for messages.
    pub package: &'a str,
    /// The build's compiler family, which builds the tools too.
    pub compiler: &'a Compiler,
    /// `HOST_CXX` and `HOST_TARGET`.
    pub env: &'a HostEnv,
    /// `--target` or `[toolchain] target`; `None` for a native build.
    pub explicit_target: Option<&'a str>,
    /// The target build's driver (`CXX`, or the family's on `PATH`), for
    /// messages.
    pub target_driver: &'a Path,
    /// The architecture and OS cmod runs on, as `std::env::consts` names
    /// them (`aarch64`, `macos`).
    pub machine: (&'a str, &'a str),
    /// Under MSVC, the `Host<arch>` and target directories of the target
    /// build's `cl.exe` ([`msvc_cl_arches`]).
    pub msvc_cl: Option<(String, String)>,
}

/// Check, before anything is built, that the host tools of a build can be
/// built (ADR 0006 section 5). `HOST_CXX`, when set, is the host driver;
/// otherwise the target build's driver builds them:
///
/// - **Clang** can in any build: the target driver, or `HOST_CXX`, gets
///   `--target=<host triple>`. Without `HOST_TARGET` the host triple is
///   the driver's default, which must then be the machine cmod runs on: a
///   driver that defaults to a cross target (`aarch64-linux-gnu-clang++`,
///   a config file) would build the tools for that target, to be run
///   under emulation or not at all. It fails naming `HOST_TARGET`.
/// - **GCC** has no `--target`: its `CXX` builds for one platform. Without
///   `HOST_CXX` the build must be native: `CXX` must build for the machine
///   cmod runs on (a cross `CXX` such as `aarch64-linux-gnu-g++` reports
///   its target, so its own word is not enough) and for `HOST_TARGET` when
///   that is set, and `--target` must be the host. Otherwise it fails
///   naming `HOST_CXX`.
/// - **MSVC** cross builds with tools are an error for good: a cross
///   vcvars environment's `LIB` and `INCLUDE` are the target's, so a host
///   `cl.exe` is not enough (ADR 0006, Open question 10). A `cl.exe` under
///   `Host<a>\<b>` with `a` and `b` different is a cross environment
///   whatever the target says, and `HOST_CXX` does not change that.
///
/// `host_triple` (the host triple, `HOST_TARGET` first) and
/// `target_driver_triple` (what the target driver builds for when given no
/// target) are asked only when needed.
pub fn check_host_build(
    check: &HostCheck<'_>,
    host_triple: impl FnOnce() -> Result<String, CmodError>,
    target_driver_triple: impl FnOnce() -> Option<String>,
) -> Result<(), CmodError> {
    match check.compiler {
        Compiler::Clang => {
            if check.env.target.is_some() {
                return Ok(());
            }
            let host = host_triple()?;
            let platform = CfgContext::platform(&host);
            let (arch, os) = check.machine;
            if platform.arch() != arch || platform.os() != os {
                return Err(CmodError::BuildFailed {
                    reason: format!(
                        "{} runs [[generate]] tool steps, and the host triple {} that {} \
                         reports by default is not this machine ({}, {}): the tools would \
                         be built for another machine; set {} to this machine's triple, or \
                         {} to a driver that builds for it (ADR 0006)",
                        check.package,
                        host,
                        check
                            .env
                            .cxx
                            .as_deref()
                            .unwrap_or(check.target_driver)
                            .display(),
                        arch,
                        os,
                        HOST_TARGET_VAR,
                        HOST_CXX_VAR
                    ),
                });
            }
            Ok(())
        }
        Compiler::Msvc => {
            let refusal = |what: String| CmodError::BuildFailed {
                reason: format!(
                    "{} runs [[generate]] tool steps, and {}: MSVC cross builds with tools are \
                     not supported, as a cross environment's LIB and INCLUDE are the target's, \
                     not the host's (ADR 0006); build the tools natively",
                    check.package, what
                ),
            };
            if let Some((host, target)) = check.msvc_cl.as_ref().filter(|(h, t)| h != t) {
                return Err(refusal(format!(
                    "cl.exe is a cross compiler (Host{}\\{})",
                    host, target
                )));
            }
            if let Some(target) = check.explicit_target {
                let host = host_triple()?;
                if !same_platform(target, &host) {
                    return Err(refusal(format!(
                        "this build is for {} while the host is {}",
                        target, host
                    )));
                }
            }
            Ok(())
        }
        Compiler::Gcc => {
            if check.env.cxx.is_some() {
                return Ok(());
            }
            let refusal = |why: String| CmodError::BuildFailed {
                reason: format!(
                    "{} runs [[generate]] tool steps, and {}: GCC builds host tools with CXX \
                     only in a native build; set {} to a g++ that builds for this machine \
                     (ADR 0006)",
                    check.package, why, HOST_CXX_VAR
                ),
            };
            let driver = check.target_driver.display();
            if let Some(cxx) = target_driver_triple() {
                let platform = CfgContext::platform(&cxx);
                let (arch, os) = check.machine;
                if platform.arch() != arch || platform.os() != os {
                    return Err(refusal(format!(
                        "CXX ({}) builds for {}, not for this machine ({}, {})",
                        driver, cxx, arch, os
                    )));
                }
                if let Some(host) = check.env.target.as_deref() {
                    if !same_platform(&cxx, host) {
                        return Err(refusal(format!(
                            "CXX ({}) builds for {} while {} is {}",
                            driver, cxx, HOST_TARGET_VAR, host
                        )));
                    }
                }
            }
            if let Some(target) = check.explicit_target {
                let host = host_triple()?;
                if !same_platform(target, &host) {
                    return Err(refusal(format!(
                        "this build is for {} while the host is {}",
                        target, host
                    )));
                }
            }
            Ok(())
        }
    }
}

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

    /// `HOST_SCAN_DEPS` is read like `HOST_CXX`: trimmed, and empty is
    /// unset.
    #[test]
    fn host_scan_deps_is_trimmed_and_empty_is_unset() {
        let env = HostEnv::from_vars(Some(OsStr::new("/opt/host/clang++")), None);
        assert_eq!(env.scan_deps, None);
        let env = env.with_scan_deps(Some(OsStr::new(" /opt/llvm/bin/clang-scan-deps\n")));
        assert_eq!(
            env.scan_deps.as_deref(),
            Some(Path::new("/opt/llvm/bin/clang-scan-deps"))
        );
        assert_eq!(env.cxx.as_deref(), Some(Path::new("/opt/host/clang++")));
        assert_eq!(env.with_scan_deps(Some(OsStr::new("  "))).scan_deps, None);
        assert_eq!(HOST_SCAN_DEPS_VAR, "HOST_SCAN_DEPS");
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

    #[test]
    fn host_env_trims_and_treats_empty_as_unset() {
        let env = HostEnv::from_vars(
            Some(OsStr::new(" /opt/host/clang++\n")),
            Some(OsStr::new("x86_64-unknown-linux-gnu")),
        );
        assert_eq!(env.cxx, Some(PathBuf::from("/opt/host/clang++")));
        assert_eq!(env.target.as_deref(), Some("x86_64-unknown-linux-gnu"));
        assert_eq!(
            HostEnv::from_vars(Some(OsStr::new("")), Some(OsStr::new(" "))),
            HostEnv::default()
        );
    }

    const LINUX_X64: (&str, &str) = ("x86_64", "linux");

    fn check<'a>(
        compiler: &'a Compiler,
        env: &'a HostEnv,
        explicit_target: Option<&'a str>,
        machine: (&'a str, &'a str),
        msvc_cl: Option<(&str, &str)>,
    ) -> HostCheck<'a> {
        HostCheck {
            package: "calc",
            compiler,
            env,
            explicit_target,
            target_driver: Path::new("/usr/bin/c++"),
            machine,
            msvc_cl: msvc_cl.map(|(h, t)| (h.to_string(), t.to_string())),
        }
    }

    fn not_asked() -> Result<String, CmodError> {
        panic!("the host triple is not needed")
    }

    fn driver_not_asked() -> Option<String> {
        panic!("the target driver is not needed")
    }

    /// Clang builds host tools in every build: with the target driver and
    /// `--target=<host>`, or with `HOST_CXX`; nothing is asked.
    #[test]
    fn clang_builds_host_tools_native_and_cross() {
        let native = || Ok("x86_64-unknown-linux-gnu".to_string());
        for env in [
            HostEnv::default(),
            HostEnv::from_vars(Some(OsStr::new("/opt/host/clang++")), None),
        ] {
            for target in [None, Some("aarch64-unknown-linux-gnu")] {
                let c = check(&Compiler::Clang, &env, target, LINUX_X64, None);
                check_host_build(&c, native, driver_not_asked).unwrap();
            }
        }
        // A driver that defaults to a cross target would build the tools
        // for it: refused, naming HOST_TARGET, unless HOST_TARGET is set.
        let cross_default = || Ok("aarch64-unknown-linux-gnu".to_string());
        for env in [
            HostEnv::default(),
            HostEnv::from_vars(Some(OsStr::new("/opt/host/clang++")), None),
        ] {
            let c = check(&Compiler::Clang, &env, None, LINUX_X64, None);
            let err = check_host_build(&c, cross_default, driver_not_asked)
                .unwrap_err()
                .to_string();
            assert!(err.contains("HOST_TARGET"), "{err}");
            assert!(err.contains("aarch64-unknown-linux-gnu"), "{err}");
        }
        let pinned = HostEnv::from_vars(None, Some(OsStr::new("x86_64-unknown-linux-gnu")));
        let c = check(&Compiler::Clang, &pinned, None, LINUX_X64, None);
        check_host_build(&c, not_asked, driver_not_asked).unwrap();
    }

    /// GCC: native with `CXX`; a cross build (another `--target`, a cross
    /// `CXX` even with a matching `--target`, or `HOST_TARGET` that `CXX`
    /// does not build for) fails naming `HOST_CXX`, and passes with it.
    #[test]
    fn gcc_cross_builds_need_host_cxx() {
        let gcc = Compiler::Gcc;
        let none = HostEnv::default();
        let native = || Some("x86_64-linux-gnu".to_string());
        let host = || Ok("x86_64-linux-gnu".to_string());
        // Native, with and without a --target naming the host.
        check_host_build(
            &check(&gcc, &none, None, LINUX_X64, None),
            not_asked,
            native,
        )
        .unwrap();
        check_host_build(
            &check(
                &gcc,
                &none,
                Some("x86_64-unknown-linux-gnu"),
                LINUX_X64,
                None,
            ),
            host,
            native,
        )
        .unwrap();

        let refused = |c: HostCheck<'_>, cxx: Option<String>| {
            let err = check_host_build(&c, || Ok(cxx.clone().unwrap()), || cxx.clone())
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("calc runs [[generate]] tool steps")
                    && err.contains("set HOST_CXX to a g++ that builds for this machine"),
                "{err}"
            );
            err
        };
        // Another target.
        let err = refused(
            check(
                &gcc,
                &none,
                Some("aarch64-unknown-linux-gnu"),
                LINUX_X64,
                None,
            ),
            native(),
        );
        assert!(
            err.contains(
                "this build is for aarch64-unknown-linux-gnu while the host is x86_64-linux-gnu"
            ),
            "{err}"
        );
        // A cross CXX, which says its target, with a --target to match.
        let err = refused(
            check(
                &gcc,
                &none,
                Some("aarch64-unknown-linux-gnu"),
                LINUX_X64,
                None,
            ),
            Some("aarch64-linux-gnu".into()),
        );
        assert!(
            err.contains("CXX (/usr/bin/c++) builds for aarch64-linux-gnu, not for this machine (x86_64, linux)"),
            "{err}"
        );
        // HOST_TARGET that CXX does not build for.
        let env = HostEnv::from_vars(None, Some(OsStr::new("riscv64-unknown-linux-gnu")));
        let err = refused(check(&gcc, &env, None, LINUX_X64, None), native());
        assert!(
            err.contains(
                "builds for x86_64-linux-gnu while HOST_TARGET is riscv64-unknown-linux-gnu"
            ),
            "{err}"
        );

        // HOST_CXX builds them, whatever the target and CXX.
        let host_cxx = HostEnv::from_vars(Some(OsStr::new("/usr/bin/g++-14")), None);
        check_host_build(
            &check(
                &gcc,
                &host_cxx,
                Some("aarch64-unknown-linux-gnu"),
                LINUX_X64,
                None,
            ),
            not_asked,
            driver_not_asked,
        )
        .unwrap();
    }

    /// MSVC: native with the environment as it is (and `HOST_CXX`); a
    /// cross environment, or another target, fails for good, with
    /// `HOST_CXX` too.
    #[test]
    fn msvc_cross_builds_with_tools_are_an_error() {
        let msvc = Compiler::Msvc;
        let win = ("x86_64", "windows");
        let none = HostEnv::default();
        let host_cxx = HostEnv::from_vars(Some(OsStr::new(r"C:\VC\bin\Hostx64\x64\cl.exe")), None);
        let host = || Ok("x86_64-pc-windows-msvc".to_string());
        for env in [&none, &host_cxx] {
            check_host_build(
                &check(&msvc, env, None, win, Some(("x64", "x64"))),
                not_asked,
                driver_not_asked,
            )
            .unwrap();
            check_host_build(
                &check(
                    &msvc,
                    env,
                    Some("x86_64-pc-windows-msvc"),
                    win,
                    Some(("x64", "x64")),
                ),
                host,
                driver_not_asked,
            )
            .unwrap();

            let err = check_host_build(
                &check(&msvc, env, None, win, Some(("x64", "arm64"))),
                not_asked,
                driver_not_asked,
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("cl.exe is a cross compiler (Hostx64\\arm64)")
                    && err.contains("MSVC cross builds with tools are not supported,"),
                "{err}"
            );
            let err = check_host_build(
                &check(
                    &msvc,
                    env,
                    Some("aarch64-pc-windows-msvc"),
                    win,
                    Some(("x64", "x64")),
                ),
                host,
                driver_not_asked,
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains(
                    "this build is for aarch64-pc-windows-msvc while the host is \
                     x86_64-pc-windows-msvc"
                ) && err.contains("MSVC cross builds with tools are not supported,"),
                "{err}"
            );
        }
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
