//! `cfg(...)` predicates for `[target.*]` keys in `cmod.toml` (ADR 0003).
//!
//! A `[target.*]` key is either a `cfg(...)` expression or a literal target
//! triple ([`TargetSelector`]). Expressions are parsed into a [`CfgExpr`] and
//! evaluated against a [`CfgContext`].
//!
//! There are two kinds of key:
//!
//! - **Platform keys** come from the target triple: `target_arch`,
//!   `target_os`, `target_family`, `target_env`, and the bare words `unix` and
//!   `windows`. The triple is normalised first, so `arm64-apple-darwin` has
//!   `target_arch = "aarch64"` and `target_os = "macos"`.
//! - **Config keys** come from the build: `profile` (`debug`, `release`),
//!   `compiler` (`clang`, `gcc`, `msvc`) and `feature`.
//!
//! Parsing is strict: an unknown key, an unknown bare word, or a
//! `target_family`, `profile` or `compiler` value outside its set is an
//! error, never `false`. `target_arch`, `target_os` and `target_env` values
//! are open-ended (there are too many targets to list), so a misspelled one
//! is simply false. Whether a `feature` value is declared is checked against
//! the manifest (`Manifest::from_str`), not here.

use std::collections::BTreeSet;
use std::fmt;

use crate::types::{Compiler, Profile};

/// Keys that take a value (`key = "value"`).
const VALUE_KEYS: &[&str] = &[
    "target_arch",
    "target_os",
    "target_family",
    "target_env",
    "profile",
    "compiler",
    "feature",
];

/// Bare words.
const WORDS: &[&str] = &["unix", "windows"];

/// OS names someone might write as a bare word, for the error's hint.
const KNOWN_OS: &[&str] = &[
    "linux", "macos", "darwin", "freebsd", "openbsd", "netbsd", "ios", "android",
];

/// Operators taking a parenthesised list.
const OPERATORS: &[&str] = &["all", "any", "not"];

/// An error from parsing or evaluating a `cfg(...)` expression.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CfgError {
    /// The expression is malformed, or names an unknown key, word or value.
    #[error("{0}")]
    Invalid(String),

    /// The expression uses a config key the context does not set (for
    /// example `profile` in a platform-only context).
    #[error("cfg key `{key}` is not known in this context (only the target triple is)")]
    Unset { key: &'static str },
}

/// One predicate of a `cfg(...)` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CfgPredicate {
    /// `target_arch = "..."`
    TargetArch(String),
    /// `target_os = "..."`
    TargetOs(String),
    /// `target_family = "..."`, or the bare words `unix` and `windows`.
    TargetFamily(String),
    /// `target_env = "..."`
    TargetEnv(String),
    /// `profile = "debug" | "release"`
    Profile(Profile),
    /// `compiler = "clang" | "gcc" | "msvc"`
    Compiler(Compiler),
    /// `feature = "..."`
    Feature(String),
}

impl CfgPredicate {
    /// Whether this predicate reads the build configuration (profile,
    /// compiler or features) rather than the target triple.
    pub fn is_config_key(&self) -> bool {
        matches!(
            self,
            CfgPredicate::Profile(_) | CfgPredicate::Compiler(_) | CfgPredicate::Feature(_)
        )
    }

    fn from_key_value(key: &str, value: &str) -> Result<Self, CfgError> {
        Ok(match key {
            "target_arch" => CfgPredicate::TargetArch(value.to_string()),
            "target_os" => CfgPredicate::TargetOs(value.to_string()),
            "target_family" => match value {
                "unix" | "windows" => CfgPredicate::TargetFamily(value.to_string()),
                _ => return Err(invalid_value(key, value, WORDS)),
            },
            "target_env" => CfgPredicate::TargetEnv(value.to_string()),
            "profile" => CfgPredicate::Profile(match value {
                "debug" => Profile::Debug,
                "release" => Profile::Release,
                _ => return Err(invalid_value(key, value, &["debug", "release"])),
            }),
            "compiler" => CfgPredicate::Compiler(match value {
                "clang" => Compiler::Clang,
                "gcc" => Compiler::Gcc,
                "msvc" => Compiler::Msvc,
                _ => return Err(invalid_value(key, value, &["clang", "gcc", "msvc"])),
            }),
            "feature" => {
                if value.is_empty() {
                    return Err(CfgError::Invalid(
                        "`feature` needs a feature name".to_string(),
                    ));
                }
                CfgPredicate::Feature(value.to_string())
            }
            _ => {
                let mut msg = format!("unknown cfg key `{}`", key);
                if let Some(s) = suggest(key, VALUE_KEYS) {
                    msg.push_str(&format!(" (did you mean `{}`?)", s));
                } else if WORDS.contains(&key) {
                    msg.push_str(&format!(" (`{}` takes no value)", key));
                }
                msg.push_str(&format!("; known keys: {}", VALUE_KEYS.join(", ")));
                return Err(CfgError::Invalid(msg));
            }
        })
    }

    fn from_word(word: &str) -> Result<Self, CfgError> {
        match word {
            "unix" | "windows" => Ok(CfgPredicate::TargetFamily(word.to_string())),
            _ if VALUE_KEYS.contains(&word) => Err(CfgError::Invalid(format!(
                "cfg key `{}` needs a value, as in `{} = \"...\"`",
                word, word
            ))),
            _ if OPERATORS.contains(&word) => Err(CfgError::Invalid(format!(
                "`{}` needs a list, as in `{}(...)`",
                word, word
            ))),
            _ => {
                let mut msg = format!("unknown cfg word `{}`", word);
                if KNOWN_OS.contains(&word) {
                    let os = if word == "darwin" { "macos" } else { word };
                    msg.push_str(&format!(" (did you mean `target_os = \"{}\"`?)", os));
                } else if let Some(s) = suggest(word, WORDS).or_else(|| suggest(word, VALUE_KEYS)) {
                    msg.push_str(&format!(" (did you mean `{}`?)", s));
                }
                msg.push_str("; the bare words are `unix` and `windows`");
                Err(CfgError::Invalid(msg))
            }
        }
    }

    fn eval(&self, ctx: &CfgContext) -> Result<bool, CfgError> {
        Ok(match self {
            CfgPredicate::TargetArch(v) => normalize_arch(v) == ctx.arch,
            // `darwin` is the deprecated spelling of `macos`.
            CfgPredicate::TargetOs(v) if v == "darwin" => ctx.os == "macos",
            CfgPredicate::TargetOs(v) => *v == ctx.os,
            CfgPredicate::TargetFamily(v) => *v == ctx.family,
            CfgPredicate::TargetEnv(v) => *v == ctx.env,
            CfgPredicate::Profile(p) => {
                *p == ctx.profile.ok_or(CfgError::Unset { key: "profile" })?
            }
            CfgPredicate::Compiler(c) => {
                *c == *ctx
                    .compiler
                    .as_ref()
                    .ok_or(CfgError::Unset { key: "compiler" })?
            }
            CfgPredicate::Feature(f) => ctx
                .features
                .as_ref()
                .ok_or(CfgError::Unset { key: "feature" })?
                .contains(f),
        })
    }

    /// A note for a spelling that still matches but should be changed.
    fn warning(&self) -> Option<String> {
        match self {
            CfgPredicate::TargetOs(v) if v == "darwin" => Some(
                "`target_os = \"darwin\"` is deprecated and will stop matching in a later \
                 release; use `target_os = \"macos\"`"
                    .to_string(),
            ),
            CfgPredicate::TargetArch(v) if normalize_arch(v) != v => Some(format!(
                "`target_arch = \"{}\"` is matched as `target_arch = \"{}\"`; write that instead",
                v,
                normalize_arch(v)
            )),
            _ => None,
        }
    }
}

impl fmt::Display for CfgPredicate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CfgPredicate::TargetArch(v) => write!(f, "target_arch = \"{}\"", v),
            CfgPredicate::TargetOs(v) => write!(f, "target_os = \"{}\"", v),
            CfgPredicate::TargetFamily(v) => write!(f, "target_family = \"{}\"", v),
            CfgPredicate::TargetEnv(v) => write!(f, "target_env = \"{}\"", v),
            CfgPredicate::Profile(p) => write!(
                f,
                "profile = \"{}\"",
                match p {
                    Profile::Debug => "debug",
                    Profile::Release => "release",
                }
            ),
            CfgPredicate::Compiler(c) => write!(f, "compiler = \"{}\"", c),
            CfgPredicate::Feature(v) => write!(f, "feature = \"{}\"", v),
        }
    }
}

/// A parsed `cfg(...)` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CfgExpr {
    /// `all(...)`: true when every element is (and for an empty list).
    All(Vec<CfgExpr>),
    /// `any(...)`: true when some element is (false for an empty list).
    Any(Vec<CfgExpr>),
    /// `not(...)`, with exactly one element.
    Not(Box<CfgExpr>),
    /// A single key or bare word.
    Pred(CfgPredicate),
}

impl CfgExpr {
    /// Parse a whole `cfg(...)` expression, such as
    /// `cfg(all(unix, target_arch = "aarch64"))`.
    pub fn parse(expr: &str) -> Result<Self, CfgError> {
        let wrap = |reason: String| CfgError::Invalid(format!("in `{}`: {}", expr.trim(), reason));
        let tokens = tokenize(expr).map_err(wrap)?;
        let mut p = Parser {
            tokens,
            pos: 0,
            depth: 0,
        };
        match p.next() {
            Some(Token::Ident(ref s)) if s == "cfg" => {}
            _ => return Err(wrap("expected `cfg(...)`".to_string())),
        }
        p.expect(&Token::LParen, "`(` after `cfg`").map_err(wrap)?;
        if p.peek() == Some(&Token::RParen) {
            return Err(wrap("`cfg()` is empty".to_string()));
        }
        let e = p.expr().map_err(|e| match e {
            ParseError::Syntax(s) => wrap(s),
            ParseError::Cfg(e) => e,
        })?;
        p.expect(&Token::RParen, "`)` closing `cfg(`")
            .map_err(wrap)?;
        if let Some(t) = p.next() {
            return Err(wrap(format!("unexpected {} after `cfg(...)`", t)));
        }
        Ok(e)
    }

    /// Evaluate against a context.
    ///
    /// Every predicate is evaluated, with no short-circuit, so a config key
    /// the context does not set is an error ([`CfgError::Unset`]) wherever
    /// it appears: `not(profile = "release")` is neither true nor false
    /// without a profile.
    pub fn eval(&self, ctx: &CfgContext) -> Result<bool, CfgError> {
        match self {
            CfgExpr::All(es) => {
                let mut all = true;
                for e in es {
                    all &= e.eval(ctx)?;
                }
                Ok(all)
            }
            CfgExpr::Any(es) => {
                let mut any = false;
                for e in es {
                    any |= e.eval(ctx)?;
                }
                Ok(any)
            }
            CfgExpr::Not(e) => Ok(!e.eval(ctx)?),
            CfgExpr::Pred(p) => p.eval(ctx),
        }
    }

    /// Every predicate in the expression, in order.
    pub fn predicates(&self) -> Vec<&CfgPredicate> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a CfgPredicate>) {
        match self {
            CfgExpr::All(es) | CfgExpr::Any(es) => es.iter().for_each(|e| e.collect(out)),
            CfgExpr::Not(e) => e.collect(out),
            CfgExpr::Pred(p) => out.push(p),
        }
    }

    /// Whether any predicate reads the build configuration (`profile`,
    /// `compiler`, `feature`).
    pub fn uses_config_keys(&self) -> bool {
        self.predicates().iter().any(|p| p.is_config_key())
    }
}

impl fmt::Display for CfgExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, name: &str, es: &[CfgExpr]| {
            write!(f, "{}(", name)?;
            for (i, e) in es.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write!(f, "{}", e)?;
            }
            write!(f, ")")
        };
        match self {
            CfgExpr::All(es) => list(f, "all", es),
            CfgExpr::Any(es) => list(f, "any", es),
            CfgExpr::Not(e) => write!(f, "not({})", e),
            CfgExpr::Pred(p) => write!(f, "{}", p),
        }
    }
}

/// The key of a `[target.*]` table: a `cfg(...)` expression or a literal
/// target triple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSelector {
    /// `[target.'cfg(...)']`
    Cfg(CfgExpr),
    /// `[target.x86_64-unknown-linux-gnu]`
    Triple(String),
}

impl TargetSelector {
    /// Parse a `[target.*]` key.
    ///
    /// A key starting with `cfg(` must be a valid expression. Anything else
    /// must look like a target triple (two or more `-`-separated parts of
    /// letters, digits, `_` and `.`), so a key such as `unix` is an error
    /// rather than a triple nothing matches.
    pub fn parse(key: &str) -> Result<Self, CfgError> {
        let trimmed = key.trim();
        if trimmed
            .strip_prefix("cfg")
            .is_some_and(|rest| rest.trim_start().starts_with('('))
        {
            return CfgExpr::parse(trimmed).map(TargetSelector::Cfg);
        }
        let parts: Vec<&str> = trimmed.split('-').collect();
        let looks_like_triple = parts.len() >= 2
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            });
        if looks_like_triple {
            return Ok(TargetSelector::Triple(trimmed.to_string()));
        }
        let mut msg = format!(
            "`{}` is neither a `cfg(...)` expression nor a target triple",
            trimmed
        );
        if CfgExpr::parse(&format!("cfg({})", trimmed)).is_ok() {
            msg.push_str(&format!(" (did you mean `cfg({})`?)", trimmed));
        }
        Err(CfgError::Invalid(msg))
    }

    /// Evaluate against a context. A literal triple matches when it names
    /// the same target once both are normalised (see [`normalize_triple`]).
    pub fn eval(&self, ctx: &CfgContext) -> Result<bool, CfgError> {
        match self {
            TargetSelector::Cfg(e) => e.eval(ctx),
            TargetSelector::Triple(t) => Ok(normalize_triple(t) == ctx.triple),
        }
    }

    /// The `cfg` expression, if this is one.
    pub fn expr(&self) -> Option<&CfgExpr> {
        match self {
            TargetSelector::Cfg(e) => Some(e),
            TargetSelector::Triple(_) => None,
        }
    }

    /// Notes for spellings that still match but should change, such as the
    /// deprecated `target_os = "darwin"`.
    pub fn warnings(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .expr()
            .map(|e| e.predicates().iter().filter_map(|p| p.warning()).collect())
            .unwrap_or_default();
        out.dedup();
        out
    }
}

/// What a `cfg(...)` expression is evaluated against.
///
/// Platform keys read the normalised target triple. Config keys read the
/// profile, compiler and active features, each of which is optional: a
/// context built with [`CfgContext::platform`] has none of them, and an
/// expression that uses one fails with [`CfgError::Unset`] instead of
/// evaluating to `false` (or, under `not`, to `true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfgContext {
    triple: String,
    arch: String,
    os: String,
    env: String,
    family: String,
    profile: Option<Profile>,
    compiler: Option<Compiler>,
    features: Option<BTreeSet<String>>,
}

impl CfgContext {
    /// A context with only the target triple, for decisions that must not
    /// depend on the build configuration (which dependencies to fetch).
    pub fn platform(triple: &str) -> Self {
        let p = parse_triple(triple);
        CfgContext {
            triple: p.normalized,
            arch: p.arch,
            os: p.os,
            env: p.env,
            family: p.family.to_string(),
            profile: None,
            compiler: None,
            features: None,
        }
    }

    /// A context for a build: the target triple, profile, compiler and the
    /// package's active features (after `default` and `--features`).
    pub fn new<I, S>(triple: &str, profile: Profile, compiler: Compiler, features: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        CfgContext {
            profile: Some(profile),
            compiler: Some(compiler),
            features: Some(features.into_iter().map(Into::into).collect()),
            ..Self::platform(triple)
        }
    }

    /// This context with `features` as the active features: a dependency's
    /// blocks are evaluated with the root build's triple, profile and
    /// compiler, and with its own features.
    pub fn with_features<I, S>(&self, features: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        CfgContext {
            features: Some(features.into_iter().map(Into::into).collect()),
            ..self.clone()
        }
    }

    /// The normalised target triple (see [`normalize_triple`]). It is for
    /// matching, not for passing to a compiler.
    pub fn triple(&self) -> &str {
        &self.triple
    }

    /// `target_arch`, normalised (`arm64` reads as `aarch64`).
    pub fn arch(&self) -> &str {
        &self.arch
    }

    /// `target_os`, normalised (`darwin23.1.0` reads as `macos`).
    pub fn os(&self) -> &str {
        &self.os
    }

    /// `target_env` (`gnu`, `musl`, `msvc`, or empty).
    pub fn env(&self) -> &str {
        &self.env
    }

    /// `target_family` (`unix`, `windows`, or empty).
    pub fn family(&self) -> &str {
        &self.family
    }

    /// The profile, if this context has one.
    pub fn profile(&self) -> Option<Profile> {
        self.profile
    }

    /// The compiler, if this context has one.
    pub fn compiler(&self) -> Option<&Compiler> {
        self.compiler.as_ref()
    }

    /// The active features, if this context has them.
    pub fn features(&self) -> Option<&BTreeSet<String>> {
        self.features.as_ref()
    }
}

/// Normalise a target triple for matching: the architecture is spelled as
/// in `target_arch` (`arm64` → `aarch64`), the OS loses its version suffix,
/// and the Apple OS names `macos` and `macosx` become `darwin`.
///
/// `arm64-apple-darwin23.1.0` and `aarch64-apple-macosx14.0` both normalise
/// to `aarch64-apple-darwin`.
pub fn normalize_triple(triple: &str) -> String {
    parse_triple(triple).normalized
}

struct ParsedTriple {
    normalized: String,
    arch: String,
    os: String,
    env: String,
    family: &'static str,
}

/// OS names that can stand in the second place of a vendor-less triple
/// (`x86_64-linux-gnu`, as GCC names its target).
const VENDORLESS_OS: &[&str] = &["linux", "windows", "freebsd", "netbsd", "openbsd"];

fn parse_triple(triple: &str) -> ParsedTriple {
    let mut parts: Vec<String> = triple.trim().split('-').map(str::to_string).collect();
    let arch = normalize_arch(&parts[0]).to_string();
    parts[0] = arch.clone();

    let os_index = match parts.len() {
        1 => None,
        2 => Some(1),
        3 if VENDORLESS_OS.contains(&strip_version(&parts[1])) => Some(1),
        _ => Some(2),
    };

    let (mut os, mut env) = (String::new(), String::new());
    if let Some(i) = os_index {
        let raw = parts[i].clone();
        // `mingw32` and `win32` are names, not versions.
        let base = if is_windows_os(&raw) {
            raw.as_str()
        } else {
            strip_version(&raw)
        };
        // Spelling in the normalised triple vs. the `target_os` value.
        let (triple_os, cfg_os) = match base {
            "darwin" | "macos" | "macosx" => ("darwin", "macos"),
            _ => (base, base),
        };
        parts[i] = triple_os.to_string();
        os = cfg_os.to_string();
        env = parts.get(i + 1).cloned().unwrap_or_default();
        // Android triples name the kernel as the OS and Android as the
        // environment (`aarch64-linux-android21`, `armv7a-linux-androideabi`).
        // As in Rust, `target_os` is `android` (not `linux`) and the
        // environment is empty.
        if os == "linux" && strip_version(&env).starts_with("android") {
            os = "android".to_string();
            env.clear();
        }
    }

    let family = match os.as_str() {
        _ if is_windows_os(&os) => "windows",
        "linux" | "macos" | "ios" | "tvos" | "watchos" | "android" | "freebsd" | "openbsd"
        | "netbsd" | "dragonfly" | "solaris" | "illumos" => "unix",
        _ if parts.get(1).is_some_and(|v| v == "apple") => "unix",
        _ => "",
    };

    ParsedTriple {
        normalized: parts.join("-"),
        arch,
        os,
        env,
        family,
    }
}

/// `arm64` → `aarch64`, `amd64` → `x86_64`, `i386`..`i686` → `x86`.
fn normalize_arch(arch: &str) -> &str {
    match arch {
        "arm64" => "aarch64",
        "amd64" => "x86_64",
        "i386" | "i486" | "i586" | "i686" => "x86",
        other => other,
    }
}

/// `windows`, and the MinGW and Win32 spellings LLVM also accepts.
fn is_windows_os(os: &str) -> bool {
    os == "windows" || os == "win32" || os.starts_with("mingw")
}

/// `darwin23.1.0` → `darwin`, `macosx14.0` → `macosx`.
fn strip_version(os: &str) -> &str {
    os.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
}

fn invalid_value(key: &str, value: &str, allowed: &[&str]) -> CfgError {
    let mut msg = format!("`{} = \"{}\"` is not a known {}", key, value, key);
    if let Some(s) = suggest(value, allowed) {
        msg.push_str(&format!(" (did you mean `\"{}\"`?)", s));
    }
    msg.push_str(&format!(
        "; expected one of {}",
        allowed
            .iter()
            .map(|a| format!("\"{}\"", a))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    CfgError::Invalid(msg)
}

/// The closest of `candidates` to `word`, if it is close enough to be a typo.
pub(crate) fn suggest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .map(|c| (edit_distance(word, c), *c))
        .filter(|(d, c)| *d > 0 && *d <= (c.len() / 3).max(1))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Edits between `a` and `b`: insertions, deletions, substitutions, and
/// swaps of two adjacent characters (`bulid` is one edit from `build`).
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // d[i][j]: edits between the first i characters of a and the first j of b.
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

// --- tokenizer and parser ---

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    Str(String),
    LParen,
    RParen,
    Comma,
    Eq,
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Token::Ident(s) => write!(f, "`{}`", s),
            Token::Str(s) => write!(f, "\"{}\"", s),
            Token::LParen => write!(f, "`(`"),
            Token::RParen => write!(f, "`)`"),
            Token::Comma => write!(f, "`,`"),
            Token::Eq => write!(f, "`=`"),
        }
    }
}

fn tokenize(s: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '(' => tokens.push(Token::LParen),
            ')' => tokens.push(Token::RParen),
            ',' => tokens.push(Token::Comma),
            '=' => tokens.push(Token::Eq),
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, c)) => value.push(c),
                        None => return Err(format!("unterminated string starting at {}", i)),
                    }
                }
                tokens.push(Token::Str(value));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let mut ident = c.to_string();
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        ident.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Ident(ident));
            }
            c => return Err(format!("unexpected `{}` at {}", c, i)),
        }
    }
    Ok(tokens)
}

enum ParseError {
    /// A syntax error, to be prefixed with the whole expression.
    Syntax(String),
    /// A semantic error (unknown key, bad value), already complete.
    Cfg(CfgError),
}

impl From<String> for ParseError {
    fn from(s: String) -> Self {
        ParseError::Syntax(s)
    }
}

/// How deeply `all`/`any`/`not` may nest. Parsing (and evaluating) recurses
/// once per level, and every manifest loaded, a dependency's included, is
/// parsed, so a pathological key must be an error rather than a stack
/// overflow. No real expression comes near this.
const MAX_DEPTH: usize = 64;

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    /// How many `all`/`any`/`not` lists enclose the current position.
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn expect(&mut self, want: &Token, what: &str) -> Result<(), String> {
        match self.next() {
            Some(ref t) if t == want => Ok(()),
            Some(t) => Err(format!("expected {}, found {}", what, t)),
            None => Err(format!("expected {}, found the end", what)),
        }
    }

    fn expr(&mut self) -> Result<CfgExpr, ParseError> {
        let name = match self.next() {
            Some(Token::Ident(s)) => s,
            Some(t) => {
                return Err(format!("expected a key or `all`/`any`/`not`, found {}", t).into())
            }
            None => {
                return Err("expected a key or `all`/`any`/`not`, found the end"
                    .to_string()
                    .into())
            }
        };
        match self.peek() {
            Some(Token::LParen) => {
                self.next();
                if self.depth >= MAX_DEPTH {
                    return Err(format!(
                        "cfg expression nested too deeply (more than {} levels)",
                        MAX_DEPTH
                    )
                    .into());
                }
                self.depth += 1;
                let args = self.list()?;
                self.depth -= 1;
                match name.as_str() {
                    "all" => Ok(CfgExpr::All(args)),
                    "any" => Ok(CfgExpr::Any(args)),
                    "not" => {
                        let n = args.len();
                        let mut args = args.into_iter();
                        match (args.next(), n) {
                            (Some(e), 1) => Ok(CfgExpr::Not(Box::new(e))),
                            _ => {
                                Err(format!("`not` takes exactly one predicate, found {}", n)
                                    .into())
                            }
                        }
                    }
                    other => {
                        let mut msg = format!("unknown operator `{}(...)`", other);
                        if let Some(s) = suggest(other, OPERATORS) {
                            msg.push_str(&format!(" (did you mean `{}`?)", s));
                        }
                        msg.push_str("; expected `all`, `any` or `not`");
                        Err(ParseError::Cfg(CfgError::Invalid(msg)))
                    }
                }
            }
            Some(Token::Eq) => {
                self.next();
                match self.next() {
                    Some(Token::Str(value)) => CfgPredicate::from_key_value(&name, &value)
                        .map(CfgExpr::Pred)
                        .map_err(ParseError::Cfg),
                    Some(t) => Err(format!(
                        "expected a quoted value after `{} =`, found {}",
                        name, t
                    )
                    .into()),
                    None => Err(format!("expected a quoted value after `{} =`", name).into()),
                }
            }
            _ => CfgPredicate::from_word(&name)
                .map(CfgExpr::Pred)
                .map_err(ParseError::Cfg),
        }
    }

    /// The elements of `all(...)`, `any(...)` or `not(...)`, after the `(`
    /// and through the `)`. A trailing comma is allowed.
    fn list(&mut self) -> Result<Vec<CfgExpr>, ParseError> {
        let mut out = Vec::new();
        loop {
            if self.peek() == Some(&Token::RParen) {
                self.next();
                return Ok(out);
            }
            out.push(self.expr()?);
            match self.next() {
                Some(Token::Comma) => {}
                Some(Token::RParen) => return Ok(out),
                Some(t) => return Err(format!("expected `,` or `)`, found {}", t).into()),
                None => return Err("missing `)`".to_string().into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform(triple: &str) -> CfgContext {
        CfgContext::platform(triple)
    }

    fn matches(expr: &str, triple: &str) -> bool {
        TargetSelector::parse(expr)
            .unwrap()
            .eval(&platform(triple))
            .unwrap()
    }

    fn parse_err(expr: &str) -> String {
        match TargetSelector::parse(expr) {
            Err(CfgError::Invalid(msg)) => msg,
            other => panic!("expected an error for {:?}, got {:?}", expr, other),
        }
    }

    // --- normalisation ---

    #[test]
    fn test_normalise_apple_silicon() {
        for triple in ["arm64-apple-darwin", "aarch64-apple-darwin"] {
            let ctx = platform(triple);
            assert_eq!(ctx.arch(), "aarch64", "{}", triple);
            assert_eq!(ctx.os(), "macos", "{}", triple);
            assert_eq!(ctx.family(), "unix", "{}", triple);
            assert_eq!(ctx.env(), "", "{}", triple);
            assert_eq!(ctx.triple(), "aarch64-apple-darwin", "{}", triple);
        }
        assert!(matches(
            r#"cfg(target_arch = "aarch64")"#,
            "arm64-apple-darwin"
        ));
        assert!(matches(r#"cfg(target_os = "macos")"#, "arm64-apple-darwin"));
        assert!(matches("cfg(unix)", "arm64-apple-darwin"));
    }

    #[test]
    fn test_normalise_darwin_version_suffix() {
        let ctx = platform("x86_64-apple-darwin23.1.0");
        assert_eq!(ctx.arch(), "x86_64");
        assert_eq!(ctx.os(), "macos");
        assert_eq!(ctx.family(), "unix");
        assert_eq!(ctx.triple(), "x86_64-apple-darwin");
        assert!(matches(
            r#"cfg(target_os = "macos")"#,
            "x86_64-apple-darwin23.1.0"
        ));
        assert_eq!(platform("aarch64-apple-macosx14.0").os(), "macos");
        assert_eq!(
            platform("aarch64-apple-macosx14.0").triple(),
            "aarch64-apple-darwin"
        );
    }

    #[test]
    fn test_normalise_windows_msvc() {
        let ctx = platform("x86_64-pc-windows-msvc");
        assert_eq!(ctx.arch(), "x86_64");
        assert_eq!(ctx.os(), "windows");
        assert_eq!(ctx.env(), "msvc");
        assert_eq!(ctx.family(), "windows");
        assert!(matches("cfg(windows)", "x86_64-pc-windows-msvc"));
        assert!(!matches("cfg(unix)", "x86_64-pc-windows-msvc"));
    }

    #[test]
    fn test_normalise_linux_gnu_and_musl() {
        let gnu = platform("x86_64-unknown-linux-gnu");
        assert_eq!(
            (gnu.arch(), gnu.os(), gnu.env(), gnu.family()),
            ("x86_64", "linux", "gnu", "unix")
        );
        let musl = platform("x86_64-unknown-linux-musl");
        assert_eq!(
            (musl.arch(), musl.os(), musl.env(), musl.family()),
            ("x86_64", "linux", "musl", "unix")
        );
        assert!(matches(
            r#"cfg(target_env = "musl")"#,
            "x86_64-unknown-linux-musl"
        ));
        assert!(!matches(
            r#"cfg(target_env = "gnu")"#,
            "x86_64-unknown-linux-musl"
        ));
    }

    #[test]
    fn test_normalise_other_spellings() {
        // GCC's vendor-less triple.
        let gcc = platform("x86_64-linux-gnu");
        assert_eq!((gcc.os(), gcc.env()), ("linux", "gnu"));
        // MinGW keeps its name as `target_os` but is in the windows family.
        let mingw = platform("x86_64-w64-mingw32");
        assert_eq!(
            (mingw.os(), mingw.env(), mingw.family()),
            ("mingw32", "", "windows")
        );
        assert!(matches(
            r#"cfg(target_os = "mingw32")"#,
            "x86_64-w64-mingw32"
        ));
        assert!(matches("cfg(windows)", "x86_64-w64-mingw32"));
        // The environment is kept as written.
        assert_eq!(platform("armv7-unknown-linux-gnueabihf").env(), "gnueabihf");
        assert!(matches(
            r#"cfg(target_env = "gnueabihf")"#,
            "armv7-unknown-linux-gnueabihf"
        ));
        assert!(!matches(
            r#"cfg(target_env = "gnu")"#,
            "armv7-unknown-linux-gnueabihf"
        ));
        assert_eq!(platform("i686-pc-windows-msvc").arch(), "x86");
        assert_eq!(platform("amd64-unknown-freebsd14.0").arch(), "x86_64");
        assert_eq!(platform("amd64-unknown-freebsd14.0").os(), "freebsd");
    }

    #[test]
    fn test_normalise_android() {
        for triple in [
            "aarch64-linux-android",
            "aarch64-linux-android21",
            "armv7a-linux-androideabi",
            "x86_64-linux-android",
            "aarch64-unknown-linux-android",
        ] {
            let ctx = platform(triple);
            assert_eq!(
                (ctx.os(), ctx.env(), ctx.family()),
                ("android", "", "unix"),
                "{}",
                triple
            );
            assert!(
                matches(r#"cfg(target_os = "android")"#, triple),
                "{}",
                triple
            );
            assert!(
                !matches(r#"cfg(target_os = "linux")"#, triple),
                "{}",
                triple
            );
            assert!(matches("cfg(unix)", triple), "{}", triple);
        }
        // The literal triple is kept, so a `[target.<triple>]` key still
        // matches it.
        assert_eq!(
            platform("aarch64-linux-android").triple(),
            "aarch64-linux-android"
        );
        // Linux proper is unaffected.
        let gnu = platform("x86_64-linux-gnu");
        assert_eq!((gnu.os(), gnu.env()), ("linux", "gnu"));
    }

    #[test]
    fn test_target_arch_alias_in_expression() {
        // An alias written in the manifest matches its normalised form.
        assert!(matches(
            r#"cfg(target_arch = "arm64")"#,
            "aarch64-unknown-linux-gnu"
        ));
        let sel = TargetSelector::parse(r#"cfg(target_arch = "arm64")"#).unwrap();
        assert_eq!(sel.warnings().len(), 1);
        assert!(sel.warnings()[0].contains("aarch64"));
    }

    #[test]
    fn test_target_os_darwin_is_deprecated_but_matches() {
        for triple in [
            "arm64-apple-darwin",
            "aarch64-apple-darwin",
            "x86_64-apple-darwin23.1.0",
        ] {
            assert!(
                matches(r#"cfg(target_os = "darwin")"#, triple),
                "{}",
                triple
            );
        }
        assert!(!matches(
            r#"cfg(target_os = "darwin")"#,
            "x86_64-unknown-linux-gnu"
        ));
        let sel = TargetSelector::parse(r#"cfg(any(target_os = "darwin", unix))"#).unwrap();
        let warnings = sel.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("deprecated"));
        assert!(warnings[0].contains(r#"target_os = "macos""#));
        assert!(TargetSelector::parse(r#"cfg(target_os = "macos")"#)
            .unwrap()
            .warnings()
            .is_empty());
    }

    // --- keys and combinators ---

    #[test]
    fn test_platform_keys() {
        let linux = "x86_64-unknown-linux-gnu";
        assert!(matches(r#"cfg(target_arch = "x86_64")"#, linux));
        assert!(!matches(r#"cfg(target_arch = "aarch64")"#, linux));
        assert!(matches(r#"cfg(target_os = "linux")"#, linux));
        assert!(matches(r#"cfg(target_family = "unix")"#, linux));
        assert!(!matches(r#"cfg(target_family = "windows")"#, linux));
        assert!(matches(r#"cfg(target_env = "gnu")"#, linux));
        assert!(matches("cfg(unix)", linux));
        assert!(!matches("cfg(windows)", linux));
    }

    #[test]
    fn test_config_keys() {
        let ctx = CfgContext::new(
            "x86_64-unknown-linux-gnu",
            Profile::Release,
            Compiler::Gcc,
            ["simd"],
        );
        let eval = |s: &str| CfgExpr::parse(s).unwrap().eval(&ctx).unwrap();
        assert!(eval(r#"cfg(profile = "release")"#));
        assert!(!eval(r#"cfg(profile = "debug")"#));
        assert!(eval(r#"cfg(compiler = "gcc")"#));
        assert!(!eval(r#"cfg(compiler = "clang")"#));
        assert!(!eval(r#"cfg(compiler = "msvc")"#));
        assert!(eval(r#"cfg(feature = "simd")"#));
        assert!(!eval(r#"cfg(feature = "gpu")"#));
        assert!(eval(
            r#"cfg(all(unix, profile = "release", not(feature = "gpu")))"#
        ));
    }

    #[test]
    fn test_config_keys_need_a_full_context() {
        let ctx = platform("x86_64-unknown-linux-gnu");
        for (expr, key) in [
            (r#"cfg(profile = "debug")"#, "profile"),
            (r#"cfg(not(profile = "release"))"#, "profile"),
            (r#"cfg(compiler = "clang")"#, "compiler"),
            (r#"cfg(feature = "simd")"#, "feature"),
            // No short-circuit: a false platform key does not hide it.
            (r#"cfg(all(windows, profile = "debug"))"#, "profile"),
            (r#"cfg(any(unix, feature = "x"))"#, "feature"),
        ] {
            assert_eq!(
                CfgExpr::parse(expr).unwrap().eval(&ctx),
                Err(CfgError::Unset { key }),
                "{}",
                expr
            );
        }
    }

    #[test]
    fn test_all_any_not_nesting() {
        let linux = "x86_64-unknown-linux-gnu";
        assert!(matches(
            r#"cfg(all(target_os = "linux", target_arch = "x86_64"))"#,
            linux
        ));
        assert!(!matches(
            r#"cfg(all(target_os = "linux", target_arch = "aarch64"))"#,
            linux
        ));
        assert!(matches(
            r#"cfg(any(target_os = "macos", target_os = "linux"))"#,
            linux
        ));
        assert!(!matches(r#"cfg(any(target_os = "macos", windows))"#, linux));
        assert!(matches(r#"cfg(not(windows))"#, linux));
        assert!(matches(
            r#"cfg(all(unix, any(target_arch = "aarch64", not(target_env = "msvc"))))"#,
            linux
        ));
        assert!(!matches(
            r#"cfg(not(all(unix, any(target_os = "linux", target_os = "macos"))))"#,
            linux
        ));
        // Empty lists, as in Cargo.
        assert!(matches("cfg(all())", linux));
        assert!(!matches("cfg(any())", linux));
        // Whitespace and a trailing comma.
        assert!(matches("cfg( any ( unix , windows , ) )", linux));
    }

    #[test]
    fn test_display_round_trips() {
        let src =
            r#"cfg(all(unix, not(target_os = "macos"), any(profile = "debug", feature = "x")))"#;
        let expr = CfgExpr::parse(src).unwrap();
        assert_eq!(
            expr.to_string(),
            r#"all(target_family = "unix", not(target_os = "macos"), any(profile = "debug", feature = "x"))"#
        );
        assert_eq!(CfgExpr::parse(&format!("cfg({})", expr)).unwrap(), expr);
    }

    // --- literal triples ---

    #[test]
    fn test_literal_triple() {
        assert!(matches(
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!matches(
            "aarch64-unknown-linux-gnu",
            "x86_64-unknown-linux-gnu"
        ));
        // Both sides are normalised.
        assert!(matches("aarch64-apple-darwin", "arm64-apple-darwin"));
        assert!(matches("x86_64-apple-darwin", "x86_64-apple-darwin23.1.0"));
        assert_eq!(
            TargetSelector::parse("x86_64-pc-windows-msvc").unwrap(),
            TargetSelector::Triple("x86_64-pc-windows-msvc".to_string())
        );
    }

    #[test]
    fn test_literal_triple_must_look_like_one() {
        let msg = parse_err("unix");
        assert!(msg.contains("neither"), "{}", msg);
        assert!(msg.contains("did you mean `cfg(unix)`"), "{}", msg);
        assert!(parse_err("linux gnu").contains("neither"));
        assert!(parse_err("x86_64--linux").contains("neither"));
    }

    // --- parse errors ---

    #[test]
    fn test_unknown_key_is_an_error() {
        let msg = parse_err(r#"cfg(taget_os = "linux")"#);
        assert!(msg.contains("unknown cfg key `taget_os`"), "{}", msg);
        assert!(msg.contains("did you mean `target_os`"), "{}", msg);
        let msg = parse_err(r#"cfg(target_vendor = "apple")"#);
        assert!(msg.contains("unknown cfg key `target_vendor`"), "{}", msg);
        assert!(msg.contains("known keys"), "{}", msg);
        // Nested too.
        let msg = parse_err(r#"cfg(all(unix, not(arch = "x86_64")))"#);
        assert!(msg.contains("unknown cfg key `arch`"), "{}", msg);
    }

    #[test]
    fn test_unknown_word_is_an_error() {
        let msg = parse_err("cfg(unixx)");
        assert!(msg.contains("unknown cfg word `unixx`"), "{}", msg);
        assert!(msg.contains("did you mean `unix`"), "{}", msg);
        let msg = parse_err("cfg(linux)");
        assert!(msg.contains("unknown cfg word `linux`"), "{}", msg);
        assert!(
            msg.contains(r#"did you mean `target_os = "linux"`"#),
            "{}",
            msg
        );
        assert!(parse_err("cfg(target_os)").contains("needs a value"));
        assert!(parse_err("cfg(all)").contains("needs a list"));
        assert!(parse_err(r#"cfg(unix = "yes")"#).contains("takes no value"));
    }

    #[test]
    fn test_closed_value_sets() {
        let msg = parse_err(r#"cfg(profile = "relase")"#);
        assert!(msg.contains("not a known profile"), "{}", msg);
        assert!(msg.contains(r#"did you mean `"release"`"#), "{}", msg);
        let msg = parse_err(r#"cfg(compiler = "g++")"#);
        assert!(msg.contains("not a known compiler"), "{}", msg);
        assert!(msg.contains(r#""clang", "gcc", "msvc""#), "{}", msg);
        assert!(parse_err(r#"cfg(feature = "")"#).contains("feature name"));
        let msg = parse_err(r#"cfg(target_family = "Unix")"#);
        assert!(msg.contains("not a known target_family"), "{}", msg);
        assert!(msg.contains(r#"did you mean `"unix"`"#), "{}", msg);
        let msg = parse_err(r#"cfg(target_family = "unxi")"#);
        assert!(msg.contains(r#""unix", "windows""#), "{}", msg);
        assert!(matches(
            r#"cfg(target_family = "windows")"#,
            "x86_64-pc-windows-msvc"
        ));
    }

    #[test]
    fn test_nesting_depth_is_limited() {
        let nested =
            |depth: usize| format!("cfg({}unix{})", "not(".repeat(depth), ")".repeat(depth));
        // Deep, but within the limit.
        assert!(TargetSelector::parse(&nested(MAX_DEPTH)).is_ok());
        let msg = parse_err(&nested(MAX_DEPTH + 1));
        assert!(msg.contains("nested too deeply"), "{}", msg);
        // Far past it: an error, not a stack overflow.
        let msg = parse_err(&nested(50_000));
        assert!(msg.contains("nested too deeply"), "{}", msg);
    }

    #[test]
    fn test_malformed_expressions() {
        for (expr, needle) in [
            ("cfg(unix", "found the end"),
            ("cfg()", "empty"),
            ("cfg(unix) extra", "after `cfg(...)`"),
            ("cfg(unix, windows)", "expected `)` closing `cfg(`"),
            ("cfg(not(unix, windows))", "exactly one"),
            ("cfg(not())", "exactly one"),
            ("cfg(alll(unix))", "unknown operator `alll(...)`"),
            (r#"cfg(target_os = linux)"#, "quoted value"),
            (r#"cfg(target_os = "linux)"#, "unterminated string"),
            (r#"cfg(target_os == "linux")"#, "quoted value"),
            ("cfg(all(unix windows))", "expected `,` or `)`"),
            ("cfg(unix$)", "unexpected `$`"),
        ] {
            let msg = parse_err(expr);
            assert!(msg.contains(needle), "{}: {}", expr, msg);
        }
        let msg = parse_err("cfg(all(unix windows))");
        assert!(msg.contains("in `cfg(all(unix windows))`"), "{}", msg);
    }

    #[test]
    fn test_uses_config_keys() {
        let uses = |s: &str| CfgExpr::parse(s).unwrap().uses_config_keys();
        assert!(!uses(r#"cfg(all(unix, target_arch = "x86_64"))"#));
        assert!(uses(r#"cfg(not(profile = "debug"))"#));
        assert!(uses(r#"cfg(any(windows, compiler = "msvc"))"#));
        assert!(uses(r#"cfg(feature = "x")"#));
    }
}
