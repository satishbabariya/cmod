use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// A module identity derived from a Git URL in reverse-domain format.
/// Example: `github.fmtlib.fmt` from `https://github.com/fmtlib/fmt`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModuleId(pub String);

impl ModuleId {
    /// Construct a module ID from a Git URL.
    ///
    /// `https://github.com/fmtlib/fmt` → `github.fmtlib.fmt`
    /// `https://gitlab.com/org/infra/log` → `gitlab.org.infra.log`
    pub fn from_git_url(url: &str) -> Option<Self> {
        let url = url.trim_end_matches('/').trim_end_matches(".git");

        // Strip protocol and normalize
        let path_str = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .or_else(|| url.strip_prefix("ssh://git@"))
            .map(str::to_string)
            .or_else(|| url.strip_prefix("git@").map(|rest| rest.replace(':', "/")))?;

        let path = path_str.replace(':', "/");

        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() < 2 {
            return None;
        }

        // First part is the host (e.g., github.com → github)
        let host = parts[0].split('.').next().unwrap_or(parts[0]);
        let rest: Vec<&str> = parts[1..].to_vec();

        let module_name = std::iter::once(host)
            .chain(rest)
            .collect::<Vec<&str>>()
            .join(".");

        // Validate that the module ID is safe for use in paths
        if !Self::is_safe_path_component(&module_name) {
            return None;
        }

        Some(ModuleId(module_name))
    }

    /// Check if a string is safe to use as a path component.
    ///
    /// Rejects path traversal sequences and other dangerous patterns.
    pub fn is_safe_path_component(s: &str) -> bool {
        // Reject empty strings
        if s.is_empty() {
            return false;
        }

        // Reject path traversal sequences
        if s.contains("..") || s.contains('/') || s.contains('\\') {
            return false;
        }

        // Reject strings that start or end with dots (hidden files, traversal)
        if s.starts_with('.') || s.ends_with('.') {
            return false;
        }

        // Reject null bytes and other control characters
        if s.chars().any(|c| c.is_control()) {
            return false;
        }

        true
    }

    /// Validate that this module ID is safe for use in file paths.
    pub fn is_safe_for_path(&self) -> bool {
        // Each segment (separated by '.') must be safe
        self.0.split('.').all(|segment| {
            !segment.is_empty()
                && !segment.contains('/')
                && !segment.contains('\\')
                && !segment.chars().any(|c| c.is_control())
        })
    }

    /// Check whether this module ID uses a reserved prefix (std.*, stdx.*).
    pub fn is_reserved(&self) -> bool {
        self.0.starts_with("std.")
            || self.0.starts_with("stdx.")
            || self.0 == "std"
            || self.0 == "stdx"
    }

    /// Check whether this is a local-only module.
    pub fn is_local(&self) -> bool {
        self.0.starts_with("local.")
    }
}

impl fmt::Display for ModuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Reject package names that could produce unsafe filesystem paths after
/// sanitization (traversal sequences, nulls, etc). Slashes are allowed —
/// callers must run the value through [`sanitize_package_name_for_path`]
/// before using it as a path component.
pub fn is_acceptable_package_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.contains("..") {
        return false;
    }
    if name.starts_with('.') || name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    if name.chars().any(|c| c.is_control()) {
        return false;
    }
    true
}

/// Map a package name (e.g. `github.com/fmtlib/fmt`) to a safe single path
/// component by replacing path separators with underscores.
///
/// This mirrors the encoding used by the resolver when writing
/// `build/deps/<pkg>` directories. Must agree across all callers that
/// reference a vendored or fetched dependency on disk.
pub fn sanitize_package_name_for_path(name: &str) -> String {
    name.replace(['/', '\\'], "_")
}

/// The checkout directory of the dependency `name` as a filesystem that
/// ignores case sees it: its sanitised name ([`sanitize_package_name_for_path`])
/// in lower case. Two names with one key (`a/zz` and `a_zz`, `ZZ` and `zz`)
/// would share a checkout, so a graph or lock cannot have both.
///
/// A dependency name is ASCII and has no NTFS stream (`:`) or short name
/// (`~1`) in it ([`check_dependency_name`]), so ASCII case folding is all a
/// filesystem can do to it: no Unicode normalisation, case mapping or
/// alias makes two keys one directory.
pub fn dependency_dir_key(name: &str) -> String {
    sanitize_package_name_for_path(name).to_ascii_lowercase()
}

/// The error for the dependency names `first` and `second` (declared by
/// `first_by` and `second_by`, when known), which share a checkout
/// directory ([`dependency_dir_key`]).
pub fn shared_checkout_dir(
    first: &str,
    first_by: Option<&str>,
    second: &str,
    second_by: Option<&str>,
) -> crate::error::CmodError {
    let by = |who: Option<&str>| {
        who.map(|w| format!(" (declared by {})", w))
            .unwrap_or_default()
    };
    crate::error::CmodError::UnresolvableConstraints {
        name: second.to_string(),
        reason: format!(
            "'{}'{} and '{}'{} share the checkout directory '{}': names that differ only \
             in case, or in `/` or `\\` against `_`, are one directory on some systems, so a \
             graph cannot have both: rename one of them",
            first,
            by(first_by),
            second,
            by(second_by),
            sanitize_package_name_for_path(first)
        ),
    }
}

/// Check that the dependency name `name` names one directory of its own
/// once sanitised ([`sanitize_package_name_for_path`]), as its checkout in
/// `build/deps/` or `vendor/` does, on every platform: not empty, no `.` or
/// `..` (or other all-dot) segment between `/` or `\`, no drive (`C:`), no
/// control character, and no trailing `.` or space, which Windows drops.
/// It is ASCII: macOS stores a name in decomposed form and Windows folds
/// case beyond ASCII, so two non-ASCII names could be one directory there
/// ([`dependency_dir_key`]). Nor does it have another name on NTFS: no `:`
/// (`fmt::$INDEX_ALLOCATION` is the directory `fmt`) and no `~` before a
/// digit (the short name `GITHUB~1.COM` can be `github.com_fmtlib_fmt`).
///
/// `Err` says why, for an error naming the manifest.
pub fn check_dependency_name(name: &str) -> Result<(), String> {
    let why = if name.is_empty() {
        Some("it is empty")
    } else if !name.is_ascii() {
        Some("it is not ASCII")
    } else if name
        .split(['/', '\\'])
        .any(|segment| !segment.is_empty() && segment.chars().all(|c| c == '.'))
    {
        Some("it has a `.` or `..` segment")
    } else if name.chars().any(char::is_control) {
        Some("it has a control character")
    } else if name.ends_with(['.', ' ']) {
        Some("it ends in `.` or a space")
    } else if matches!(name.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()) {
        Some("it starts with a drive (`C:`)")
    } else if name.contains(':') {
        Some("it has a `:`, which names a stream of another file on Windows")
    } else if name
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
    {
        Some("it has a `~` before a digit, as a Windows short name (`GITHUB~1.COM`) does")
    } else {
        None
    };
    match why {
        Some(why) => Err(format!(
            "dependency name '{}' cannot name its directory in build/deps/: {}",
            name, why
        )),
        None => Ok(()),
    }
}

/// The repository a git URL names, for comparing URLs: without the scheme
/// (`https`, `http`, `ssh`, `git`, `file`) or a user, `git@host:path` as
/// `host/path`, the host lower-cased, and no trailing `/` or `.git`.
///
/// `https://GitHub.com/fmtlib/fmt.git`, `git@github.com:fmtlib/fmt` and
/// `ssh://git@github.com/fmtlib/fmt/` are all `github.com/fmtlib/fmt`. A
/// local repository (`file:///srv/Repo`, `/srv/Repo`, `C:/Repo`) keeps its
/// case. The resolver tells packages apart with it, and `[security]
/// trusted_sources` matches it.
///
/// The URL is parsed strictly, so that the host it yields is the one git
/// connects to: with a scheme, the authority runs to the first `/` and the
/// host follows its only `@`; without one, `[user@]host:path` splits at the
/// first `:`, and `host/path` (no `@`) at the first `/`. A URL that another
/// parser could read differently, or whose path a server could resolve to
/// another repository, is an error ([`CmodError::SecurityViolation`])
/// instead: an unknown scheme, a control character, whitespace, `?`, `#`,
/// `\` or a percent-escape in a remote URL, more than one `@` in its
/// authority, a host that is empty, not ASCII letters, digits, `-`, `.` and
/// `_` (or a bracketed IPv6 address), or starts with `-`, a port that is not
/// digits, and a `.` or `..` path segment (`..` only, for a local path).
///
/// [`CmodError::SecurityViolation`]: crate::error::CmodError::SecurityViolation
pub fn normalize_repo_url(url: &str) -> Result<String, crate::error::CmodError> {
    let refuse = |why: &str| crate::error::CmodError::SecurityViolation {
        reason: format!(
            "git URL '{}' is ambiguous: {}; write it as `https://host/path` or \
             `git@host:path`",
            url.escape_debug(),
            why
        ),
    };
    if url.chars().any(char::is_control) {
        return Err(refuse("it has a control character"));
    }
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if !["https", "http", "ssh", "git", "file"].contains(&scheme.as_str()) {
                return Err(refuse("its scheme is not https, http, ssh, git or file"));
            }
            (Some(scheme), rest)
        }
        None => (None, url),
    };
    let trim = |s: &str| -> String {
        let s = s.trim_end_matches('/');
        let s = s.strip_suffix(".git").unwrap_or(s);
        s.trim_end_matches('/').to_string()
    };

    // A local path: `file://`, absolute, relative, or a drive (`C:/`).
    let bytes = rest.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if scheme.as_deref() == Some("file")
        || (scheme.is_none() && (rest.starts_with(['/', '.', '\\']) || drive))
    {
        if rest.split(['/', '\\']).any(|segment| segment == "..") {
            return Err(refuse("its path has a `..` segment"));
        }
        return Ok(trim(rest));
    }

    // A remote URL.
    if url.chars().any(char::is_whitespace) {
        return Err(refuse("it has whitespace"));
    }
    if let Some(c) = url.chars().find(|c| matches!(c, '?' | '#' | '\\')) {
        return Err(refuse(&format!("it has a `{}`", c)));
    }
    // The authority and the path: with a scheme, the path starts at the
    // first `/`; without, at the first `:` if it comes before any `/`
    // (`[user@]host:path`), else at the first `/` (`host/path`).
    let (authority, path, scp) = match scheme {
        Some(_) => {
            let at = rest.find('/').unwrap_or(rest.len());
            (&rest[..at], &rest[at..], false)
        }
        None => {
            let slash = rest.find('/').unwrap_or(rest.len());
            match rest.find(':').filter(|&colon| colon < slash) {
                Some(colon) => (&rest[..colon], &rest[colon + 1..], true),
                None => (&rest[..slash], &rest[slash..], false),
            }
        }
    };
    let host_port = match authority.split('@').collect::<Vec<_>>()[..] {
        [host_port] => host_port,
        // git reads `user@host/path` as a local path.
        [_, _] if scheme.is_none() && !scp => {
            return Err(refuse("it has a user but no scheme or `host:path`"));
        }
        [_, host_port] => host_port,
        _ => return Err(refuse("its authority has more than one `@`")),
    };
    // The host and what follows it (`:port`), a bracketed IPv6 address
    // whole. `user@host:path` has no port.
    let host_end = match host_port.strip_prefix('[') {
        Some(v6) if !scp => match v6.find(']') {
            Some(close) => close + 2,
            None => return Err(refuse("its host has no closing `]`")),
        },
        _ => host_port.find(':').unwrap_or(host_port.len()),
    };
    let (host, port) = host_port.split_at(host_end);
    let host_ok = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(addr) => {
            !addr.is_empty()
                && addr
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        }
        None => {
            !host.is_empty()
                && !host.starts_with('-')
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        }
    };
    if !host_ok {
        return Err(refuse(&format!("'{}' is not a host name", host)));
    }
    if let Some(digits) = port.strip_prefix(':') {
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(refuse(&format!("'{}' is not a port", digits)));
        }
    } else if !port.is_empty() {
        return Err(refuse(&format!("'{}' follows the host", port)));
    }
    if path.contains('%') {
        return Err(refuse("its path has a percent-escape"));
    }
    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(refuse("its path has a `.` or `..` segment"));
    }
    let separator = if scp { "/" } else { "" };
    Ok(trim(&format!(
        "{}{}{}{}",
        host.to_ascii_lowercase(),
        port,
        separator,
        path
    )))
}

/// The kind of C++ module unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleUnitKind {
    /// `export module foo;` — primary module interface
    InterfaceUnit,
    /// Module implementation unit
    ImplementationUnit,
    /// `export module foo:bar;` — module partition
    PartitionUnit,
    /// Non-module translation unit (legacy headers)
    LegacyUnit,
}

/// Build output type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuildType {
    #[default]
    Binary,
    StaticLib,
    SharedLib,
}

/// Build optimization profile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptimizationLevel {
    #[default]
    Debug,
    Release,
    Size,
    Speed,
}

/// Supported compiler backends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Compiler {
    #[default]
    Clang,
    Gcc,
    Msvc,
}

impl fmt::Display for Compiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Compiler::Clang => write!(f, "clang"),
            Compiler::Gcc => write!(f, "gcc"),
            Compiler::Msvc => write!(f, "msvc"),
        }
    }
}

/// ABI variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Abi {
    Itanium,
    Msvc,
}

/// Build artifact produced by a build node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Artifact {
    Pcm { path: PathBuf },
    ObjectFile { path: PathBuf },
    StaticLib { path: PathBuf },
    SharedLib { path: PathBuf },
    Executable { path: PathBuf },
}

impl Artifact {
    pub fn path(&self) -> &PathBuf {
        match self {
            Artifact::Pcm { path }
            | Artifact::ObjectFile { path }
            | Artifact::StaticLib { path }
            | Artifact::SharedLib { path }
            | Artifact::Executable { path } => path,
        }
    }
}

/// Build node kind in the build plan IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// Compile module interface → PCM + object
    Interface,
    /// Compile module implementation → object
    Implementation,
    /// Compile non-module translation unit → object
    Object,
    /// Link objects → binary/library
    Link,
}

/// Build profile (debug/release).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Debug,
    Release,
}

/// Resolved toolchain specification for build orchestration.
///
/// Constructed from the `[toolchain]` manifest section, CLI overrides,
/// and environment detection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolchainSpec {
    /// Compiler backend (clang, gcc, msvc).
    pub compiler: Compiler,
    /// Compiler version string (e.g., "18.1.0").
    pub compiler_version: Option<String>,
    /// C++ standard (e.g., "20", "23").
    pub cxx_standard: String,
    /// Standard library (e.g., "libc++", "libstdc++").
    pub stdlib: Option<String>,
    /// ABI variant.
    pub abi: Option<Abi>,
    /// Target triple (e.g., "x86_64-unknown-linux-gnu").
    pub target: String,
    /// Sysroot path for cross-compilation.
    pub sysroot: Option<PathBuf>,
}

impl ToolchainSpec {
    /// Detect the host target triple.
    pub fn host_target() -> String {
        let arch = std::env::consts::ARCH;
        let os = std::env::consts::OS;
        match (arch, os) {
            ("x86_64", "linux") => "x86_64-unknown-linux-gnu".to_string(),
            ("x86_64", "macos") => "x86_64-apple-darwin".to_string(),
            ("aarch64", "linux") => "aarch64-unknown-linux-gnu".to_string(),
            ("aarch64", "macos") => "arm64-apple-darwin".to_string(),
            ("x86_64", "windows") => "x86_64-pc-windows-msvc".to_string(),
            _ => format!("{}-unknown-{}", arch, os),
        }
    }

    /// Whether this spec targets a different platform than the host.
    pub fn is_cross_compiling(&self) -> bool {
        self.target != Self::host_target()
    }

    /// Validate that the toolchain is available.
    pub fn validate(&self) -> Result<(), crate::error::CmodError> {
        let cmd = match self.compiler {
            Compiler::Clang => "clang++",
            Compiler::Gcc => "g++",
            Compiler::Msvc => "cl",
        };

        match std::process::Command::new(cmd)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Ok(status) if status.success() => Ok(()),
            _ => Err(crate::error::CmodError::CompilerNotFound {
                compiler: cmd.to_string(),
            }),
        }
    }

    /// Build a compact key string for cache isolation.
    pub fn cache_key_tuple(&self) -> String {
        format!(
            "{}-{}-std{}-{}-{}",
            self.compiler,
            self.compiler_version.as_deref().unwrap_or("unknown"),
            self.cxx_standard,
            self.stdlib.as_deref().unwrap_or("default"),
            self.target,
        )
    }
}

impl Default for ToolchainSpec {
    fn default() -> Self {
        ToolchainSpec {
            compiler: Compiler::default(),
            compiler_version: None,
            cxx_standard: "20".to_string(),
            stdlib: None,
            abi: None,
            target: Self::host_target(),
            sysroot: None,
        }
    }
}

/// C++20 keywords, which cannot name a namespace or a module component.
pub const CPP_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "and",
    "and_eq",
    "asm",
    "auto",
    "bitand",
    "bitor",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "char8_t",
    "char16_t",
    "char32_t",
    "class",
    "compl",
    "concept",
    "const",
    "consteval",
    "constexpr",
    "constinit",
    "const_cast",
    "continue",
    "co_await",
    "co_return",
    "co_yield",
    "decltype",
    "default",
    "delete",
    "do",
    "double",
    "dynamic_cast",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "import",
    "inline",
    "int",
    "long",
    "module",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "not",
    "not_eq",
    "nullptr",
    "operator",
    "or",
    "or_eq",
    "private",
    "protected",
    "public",
    "register",
    "reinterpret_cast",
    "requires",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "thread_local",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "wchar_t",
    "while",
    "xor",
    "xor_eq",
];

/// Whether `ident` can name a namespace or a module component: a C++
/// identifier that is neither a keyword nor a name reserved to the
/// implementation (`std`, `__x`, `_X`).
pub fn is_usable_cpp_identifier(ident: &str) -> bool {
    let mut chars = ident.chars();
    let well_formed = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    let reserved = CPP_KEYWORDS.contains(&ident)
        || ident == "std"
        || ident.starts_with("__")
        || (ident.starts_with('_') && ident.chars().nth(1).is_some_and(|c| c.is_ascii_uppercase()));
    well_formed && !reserved
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── normalize_repo_url ─────────────────────────────────────

    #[test]
    fn normalize_repo_url_names_one_repository_one_way() {
        for url in [
            "https://github.com/fmtlib/fmt",
            "https://GitHub.com/fmtlib/fmt.git",
            "http://github.com/fmtlib/fmt/",
            "ssh://git@github.com/fmtlib/fmt.git",
            "git://github.com/fmtlib/fmt",
            "git@github.com:fmtlib/fmt.git",
            "github.com/fmtlib/fmt",
            "HTTPS://user@GITHUB.COM/fmtlib/fmt.git/",
        ] {
            assert_eq!(
                normalize_repo_url(url).unwrap(),
                "github.com/fmtlib/fmt",
                "{url}"
            );
        }
        // The path keeps its case; a port stays.
        assert_eq!(
            normalize_repo_url("https://GitHub.com/FmtLib/Fmt").unwrap(),
            "github.com/FmtLib/Fmt"
        );
        assert_eq!(
            normalize_repo_url("ssh://git@host:2222/a/b.git").unwrap(),
            "host:2222/a/b"
        );
    }

    #[test]
    fn normalize_repo_url_keeps_local_paths() {
        assert_eq!(
            normalize_repo_url("file:///srv/Repos/a.git").unwrap(),
            "/srv/Repos/a"
        );
        assert_eq!(
            normalize_repo_url("file:///C:/Repos/A/").unwrap(),
            "/C:/Repos/A"
        );
        assert_eq!(normalize_repo_url("/srv/Repos/a/").unwrap(), "/srv/Repos/a");
        assert_eq!(normalize_repo_url("C:/Repos/A").unwrap(), "C:/Repos/A");
        assert_eq!(normalize_repo_url("./Repo").unwrap(), "./Repo");
        assert_ne!(
            normalize_repo_url("file:///tmp/good").unwrap(),
            normalize_repo_url("file:///tmp/evil").unwrap()
        );
    }

    /// The host a URL names is the one git connects to, and a URL that a
    /// URL parser and git could read as two hosts, or whose path a server
    /// could resolve to another repository, is refused rather than
    /// normalised: `?`, `#`, `\` or whitespace, two `@` in the authority, a
    /// `.` or `..` path segment, a percent-escape, an unknown scheme, or no
    /// host.
    #[test]
    fn normalize_repo_url_rejects_ambiguous_urls() {
        for url in [
            "https://evil.com?@good.com/x",
            "https://evil.com#@good.com/x",
            "https://evil.com\\@good.com/x",
            "ssh://git@evil.com?@good.com/x",
            "https://a@b@good.com/x",
            "git@a@good.com:x",
            "https://github.com/org/../evil/x",
            "https://github.com/org/./x",
            "git@github.com:org/../evil/x",
            "github.com/org/../evil/x",
            "https://github.com/org/%2e%2e/evil/x",
            "https://github.com/org/x?ref=main",
            "https://github.com/org/x#main",
            "https://git hub.com/x",
            "https://github.com/x\n",
            " https://github.com/x",
            "ftp://github.com/x",
            "https:///x",
            "https://github.com:/x",
            "https://github.com:22a/x",
            "https://-oProxyCommand=evil/x",
            "git@-oProxyCommand=evil:x",
            "git@evil.com/x",
            "https://g\u{ed}thub.com/x",
            "file:///srv/a/../b",
            "/srv/a/../b",
        ] {
            let err = normalize_repo_url(url).unwrap_err();
            assert!(
                matches!(err, crate::error::CmodError::SecurityViolation { .. }),
                "{url:?}: {err}"
            );
        }
    }

    /// What is left names the host git connects to: the one after the
    /// only `@` of the authority, and for `user@host:path`, the one before
    /// the first `:`.
    #[test]
    fn normalize_repo_url_names_the_host_git_connects_to() {
        for (url, key) in [
            ("https://good.com@evil.com/x", "evil.com/x"),
            ("git@evil.com:good.com/x", "evil.com/good.com/x"),
            ("git@evil.com:a@good.com/x", "evil.com/a@good.com/x"),
            ("ssh://git@[::1]:22/x.git", "[::1]:22/x"),
            ("https://user:t0ken@GitHub.com/a/b", "github.com/a/b"),
        ] {
            assert_eq!(normalize_repo_url(url).unwrap(), key, "{url}");
        }
    }

    // ─── check_dependency_name ──────────────────────────────────

    #[test]
    fn check_dependency_name_takes_one_directory() {
        for name in [
            "fmt",
            "github.com/fmtlib/fmt",
            "github.com\\fmtlib\\fmt",
            "my-lib_2",
            "a.b",
            "a~b",
            "~x",
        ] {
            assert!(check_dependency_name(name).is_ok(), "{name}");
        }
        for name in [
            "", ".", "..", "...", "../x", "a/../b", "a/./b", "a\\..\\b", "./a", "C:", "c:x",
            "Z:/x", "a.", "a ", "a\0b", "a\nb",
        ] {
            assert!(check_dependency_name(name).is_err(), "{name:?}");
        }
    }

    /// NTFS opens one directory under several names that differ in more
    /// than case: `fmt::$INDEX_ALLOCATION` (a stream of `fmt`) is `fmt`, and
    /// with 8.3 names on, `GITHUB~1.COM` can be `github.com_fmtlib_fmt`.
    /// [`dependency_dir_key`] cannot see either, so no name has a `:` or a
    /// `~` before a digit.
    #[test]
    fn check_dependency_name_has_no_ntfs_alias() {
        for name in [
            "fmt::$INDEX_ALLOCATION",
            "fmt:$I30:$INDEX_ALLOCATION",
            "fmt:x",
            "https://github.com/fmtlib/fmt",
            "git.example.com:8443/org/x",
            "GITHUB~1.COM",
            "github~1.com",
            "org/LIB~12",
            "a~9b",
        ] {
            assert!(check_dependency_name(name).is_err(), "{name:?}");
        }
    }

    /// A dependency name is ASCII: a filesystem that normalises Unicode
    /// (macOS stores `é` as `e` + U+0301) or folds case beyond ASCII
    /// (Windows) would otherwise give two names one checkout directory,
    /// which [`dependency_dir_key`] cannot see.
    #[test]
    fn check_dependency_name_is_ascii() {
        for name in [
            "caf\u{e9}",
            "cafe\u{301}",
            "\u{131}d",
            "github.com/org/caf\u{e9}",
            "\u{ff21}",
        ] {
            let err = check_dependency_name(name).unwrap_err();
            assert!(err.contains("ASCII"), "{name:?}: {err}");
        }
        assert_eq!(dependency_dir_key("GitHub.com/A_b"), "github.com_a_b");
    }

    // ─── ModuleId ───────────────────────────────────────────────

    #[test]
    fn test_module_id_from_https_github() {
        let id = ModuleId::from_git_url("https://github.com/fmtlib/fmt").unwrap();
        assert_eq!(id.0, "github.fmtlib.fmt");
    }

    #[test]
    fn test_module_id_from_https_gitlab_deep() {
        let id = ModuleId::from_git_url("https://gitlab.com/org/infra/log").unwrap();
        assert_eq!(id.0, "gitlab.org.infra.log");
    }

    #[test]
    fn test_module_id_strips_dotgit() {
        let id = ModuleId::from_git_url("https://github.com/user/repo.git").unwrap();
        assert_eq!(id.0, "github.user.repo");
    }

    #[test]
    fn test_module_id_strips_trailing_slash() {
        let id = ModuleId::from_git_url("https://github.com/user/repo/").unwrap();
        assert_eq!(id.0, "github.user.repo");
    }

    #[test]
    fn test_module_id_from_ssh() {
        let id = ModuleId::from_git_url("ssh://git@github.com/user/repo").unwrap();
        assert_eq!(id.0, "github.user.repo");
    }

    #[test]
    fn test_module_id_from_git_at() {
        let id = ModuleId::from_git_url("git@github.com:fmtlib/fmt.git").unwrap();
        assert_eq!(id.0, "github.fmtlib.fmt");
    }

    #[test]
    fn test_module_id_from_http() {
        let id = ModuleId::from_git_url("http://example.com/org/proj").unwrap();
        assert_eq!(id.0, "example.org.proj");
    }

    #[test]
    fn test_module_id_invalid_no_protocol() {
        assert!(ModuleId::from_git_url("just-a-name").is_none());
    }

    #[test]
    fn test_module_id_invalid_too_short() {
        assert!(ModuleId::from_git_url("https://github.com").is_none());
    }

    #[test]
    fn test_module_id_is_reserved_std() {
        assert!(ModuleId("std".to_string()).is_reserved());
        assert!(ModuleId("std.io".to_string()).is_reserved());
        assert!(ModuleId("stdx".to_string()).is_reserved());
        assert!(ModuleId("stdx.ranges".to_string()).is_reserved());
    }

    #[test]
    fn test_module_id_is_not_reserved() {
        assert!(!ModuleId("github.fmtlib.fmt".to_string()).is_reserved());
        assert!(!ModuleId("stdlib_compat".to_string()).is_reserved());
    }

    #[test]
    fn test_module_id_is_local() {
        assert!(ModuleId("local.utils".to_string()).is_local());
        assert!(ModuleId("local.my_project".to_string()).is_local());
    }

    #[test]
    fn test_module_id_not_local() {
        assert!(!ModuleId("github.fmtlib.fmt".to_string()).is_local());
    }

    #[test]
    fn test_module_id_display() {
        let id = ModuleId("github.fmtlib.fmt".to_string());
        assert_eq!(format!("{}", id), "github.fmtlib.fmt");
    }

    // ─── Defaults ───────────────────────────────────────────────

    #[test]
    fn test_build_type_default() {
        assert_eq!(BuildType::default(), BuildType::Binary);
    }

    #[test]
    fn test_optimization_level_default() {
        assert_eq!(OptimizationLevel::default(), OptimizationLevel::Debug);
    }

    #[test]
    fn test_compiler_default() {
        assert_eq!(Compiler::default(), Compiler::Clang);
    }

    #[test]
    fn test_profile_default() {
        assert_eq!(Profile::default(), Profile::Debug);
    }

    // ─── Compiler Display ───────────────────────────────────────

    #[test]
    fn test_compiler_display() {
        assert_eq!(format!("{}", Compiler::Clang), "clang");
        assert_eq!(format!("{}", Compiler::Gcc), "gcc");
        assert_eq!(format!("{}", Compiler::Msvc), "msvc");
    }

    // ─── Artifact ───────────────────────────────────────────────

    #[test]
    fn test_artifact_path() {
        let a = Artifact::Pcm {
            path: PathBuf::from("/tmp/mod.pcm"),
        };
        assert_eq!(a.path(), &PathBuf::from("/tmp/mod.pcm"));

        let b = Artifact::Executable {
            path: PathBuf::from("/tmp/app"),
        };
        assert_eq!(b.path(), &PathBuf::from("/tmp/app"));
    }

    // ─── Serde roundtrip ────────────────────────────────────────

    #[test]
    fn test_module_unit_kind_serde() {
        let json = serde_json::to_string(&ModuleUnitKind::InterfaceUnit).unwrap();
        assert_eq!(json, "\"interface_unit\"");

        let parsed: ModuleUnitKind = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, ModuleUnitKind::InterfaceUnit);
    }

    #[test]
    fn test_build_type_serde() {
        let json = serde_json::to_string(&BuildType::SharedLib).unwrap();
        assert_eq!(json, "\"shared-lib\"");

        let parsed: BuildType = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, BuildType::SharedLib);
    }

    #[test]
    fn test_node_kind_serde() {
        let json = serde_json::to_string(&NodeKind::Interface).unwrap();
        assert_eq!(json, "\"interface\"");

        let parsed: NodeKind = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, NodeKind::Interface);
    }

    // ─── ToolchainSpec ─────────────────────────────────────────

    #[test]
    fn test_toolchain_spec_default() {
        let spec = ToolchainSpec::default();
        assert_eq!(spec.compiler, Compiler::Clang);
        assert_eq!(spec.cxx_standard, "20");
        assert!(spec.compiler_version.is_none());
        assert!(spec.stdlib.is_none());
        assert!(spec.sysroot.is_none());
        assert!(!spec.target.is_empty());
    }

    #[test]
    fn test_toolchain_spec_host_target() {
        let target = ToolchainSpec::host_target();
        assert!(!target.is_empty());
        assert!(target.contains('-'));
    }

    #[test]
    fn test_toolchain_spec_is_cross_compiling() {
        let mut spec = ToolchainSpec::default();
        assert!(!spec.is_cross_compiling());

        spec.target = "aarch64-unknown-none".to_string();
        // Only cross-compiling if target != host
        if ToolchainSpec::host_target() != "aarch64-unknown-none" {
            assert!(spec.is_cross_compiling());
        }
    }

    #[test]
    fn test_toolchain_spec_cache_key_tuple() {
        let spec = ToolchainSpec {
            compiler: Compiler::Clang,
            compiler_version: Some("18.1.0".to_string()),
            cxx_standard: "23".to_string(),
            stdlib: Some("libc++".to_string()),
            abi: None,
            target: "x86_64-unknown-linux-gnu".to_string(),
            sysroot: None,
        };
        let key = spec.cache_key_tuple();
        assert!(key.contains("clang"));
        assert!(key.contains("18.1.0"));
        assert!(key.contains("std23"));
        assert!(key.contains("libc++"));
        assert!(key.contains("x86_64"));
    }

    #[test]
    fn test_toolchain_spec_cache_key_defaults() {
        let spec = ToolchainSpec::default();
        let key = spec.cache_key_tuple();
        assert!(key.contains("unknown"));
        assert!(key.contains("default"));
    }
}
