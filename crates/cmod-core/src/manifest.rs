use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::cfg::{CfgContext, TargetSelector};
use crate::configure::{ConfigValue, CONFIG_VALUE_EXPECTED};
use crate::error::{CmodError, NO_LONGER_ACCEPTED};
use crate::types::{Abi, BuildType, Compiler, OptimizationLevel};

/// Top-level cmod.toml manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub package: Package,

    #[serde(default)]
    pub module: Option<Module>,

    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,

    #[serde(default, rename = "dev-dependencies")]
    pub dev_dependencies: BTreeMap<String, Dependency>,

    #[serde(default, rename = "build-dependencies")]
    pub build_dependencies: BTreeMap<String, Dependency>,

    #[serde(default)]
    pub features: BTreeMap<String, Vec<String>>,

    #[serde(default)]
    pub compat: Option<Compat>,

    #[serde(default)]
    pub toolchain: Option<Toolchain>,

    #[serde(default)]
    pub build: Option<Build>,

    #[serde(default)]
    pub test: Option<Test>,

    #[serde(default)]
    pub format: Option<Format>,

    #[serde(default)]
    pub lint: Option<Lint>,

    #[serde(default)]
    pub workspace: Option<Workspace>,

    #[serde(default)]
    pub cache: Option<Cache>,

    #[serde(default)]
    pub metadata: Option<Metadata>,

    #[serde(default)]
    pub security: Option<Security>,

    #[serde(default)]
    pub publish: Option<Publish>,

    #[serde(default)]
    pub hooks: Option<Hooks>,

    /// IDE integration settings.
    #[serde(default)]
    pub ide: Option<Ide>,

    /// Plugin configuration.
    #[serde(default)]
    pub plugins: Option<BTreeMap<String, PluginEntry>>,

    /// ABI compatibility metadata for BMI distribution.
    #[serde(default)]
    pub abi: Option<AbiConfig>,

    /// Target-specific dependencies, keyed by cfg expression string.
    ///
    /// In `cmod.toml` these appear as:
    /// ```toml
    /// [target.'cfg(target_os = "linux")'.dependencies]
    /// liburing = "^2.0"
    /// ```
    ///
    /// Every key is checked when the manifest is parsed (see
    /// [`crate::cfg::TargetSelector`]).
    #[serde(default)]
    pub target: BTreeMap<String, TargetSpec>,

    /// `[configure]`: the variables `[[generate]]` templates are rendered
    /// with (ADR 0003). Matching `[target.*.configure]` blocks override
    /// them (see [`Manifest::effective_configure`]).
    #[serde(default, skip_serializing_if = "ConfigureTable::is_empty")]
    pub configure: ConfigureTable,

    /// `[[generate]]`: headers written before the build scans its sources,
    /// into the package's generated include directory (see
    /// [`generated_include_dir`]), in manifest order. Each is a template
    /// cmod renders (ADR 0003, [`Manifest::templates`]) or a step that runs
    /// a host tool from `[build-dependencies]` (ADR 0006,
    /// [`Manifest::tool_steps`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generate: Vec<GenerateStep>,
}

/// Target-specific configuration block.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TargetSpec {
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,

    /// `[target.'cfg(...)'.build]`: lists appended to `[build]` when the
    /// key matches (see [`Manifest::effective_build`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<TargetBuild>,

    /// `[target.'cfg(...)'.configure]`: variables that override
    /// `[configure]` when the key matches (see
    /// [`Manifest::effective_configure`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configure: Option<ConfigureTable>,

    /// `[[target.'cfg(...)'.generate]]`: entries added after `[[generate]]`'s
    /// when the key matches (ADR 0006, Amendment 1; see
    /// [`Manifest::effective_generate`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generate: Vec<GenerateStep>,

    /// Keys a target table may not have. Loading fails when this is not
    /// empty (see [`Manifest::check_target_keys`]): an older cmod ignored
    /// them, so a misspelt block did nothing.
    #[serde(flatten, skip_serializing)]
    pub unknown: BTreeMap<String, toml::Value>,
}

/// The top-level keys of `cmod.toml`: one per field of [`Manifest`], as
/// spelt in the file. Any other is refused when the manifest is parsed, so
/// a misspelt table is not silently ignored. A new field adds its key here.
pub const MANIFEST_KEYS: &[&str] = &[
    "package",
    "module",
    "dependencies",
    "dev-dependencies",
    "build-dependencies",
    "features",
    "compat",
    "toolchain",
    "build",
    "test",
    "format",
    "lint",
    "workspace",
    "cache",
    "metadata",
    "security",
    "publish",
    "hooks",
    "ide",
    "plugins",
    "abi",
    "target",
    "configure",
    "generate",
];

/// Serde names an unknown key as "unknown field `typ`, expected one of
/// `type`, ...": add the nearest expected key when it looks like a typo.
fn suggest_known_field(message: &str) -> String {
    const MARK: &str = "unknown field `";
    let Some(start) = message.find(MARK) else {
        return message.to_string();
    };
    let after = start + MARK.len();
    // The field name, up to its closing backtick; a quoted TOML key may hold
    // a newline or a backtick, so anything unexpected leaves the message as
    // it is.
    let Some(end) = message[after..].find('`').map(|e| after + e) else {
        return message.to_string();
    };
    let field = &message[after..end];
    if field.contains('\n') {
        return message.to_string();
    }
    let line_end = message[end..].find('\n').map_or(message.len(), |e| end + e);
    let Some(list) = message.get(end + 1..line_end) else {
        return message.to_string();
    };
    let expected: Vec<&str> = list.split('`').skip(1).step_by(2).collect();
    match crate::cfg::suggest(field, &expected) {
        Some(near) => format!(
            "{} (did you mean `{}`?){}",
            &message[..line_end],
            near,
            &message[line_end..]
        ),
        None => message.to_string(),
    }
}

/// The keys a `[target.*]` table may have.
pub const TARGET_KEYS: &[&str] = &["dependencies", "build", "configure", "generate"];

/// A `[configure]` or `[target.*.configure]` table: variable name to value.
///
/// A value that is not a boolean, an integer or a string is kept in
/// [`ConfigureTable::invalid`] rather than failing the parse, so loading
/// can name every such variable, and its block, at once (see
/// [`Manifest::check`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigureTable {
    /// The variables and their values.
    pub values: BTreeMap<String, ConfigValue>,
    /// Variables whose value has another type, with that type ("a float").
    /// Loading fails when this is not empty.
    pub invalid: BTreeMap<String, &'static str>,
}

impl ConfigureTable {
    /// Whether the table sets nothing.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.invalid.is_empty()
    }
}

impl Serialize for ConfigureTable {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.values.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ConfigureTable {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, toml::Value>::deserialize(deserializer)?;
        let mut table = ConfigureTable::default();
        for (name, value) in raw {
            match ConfigValue::from_toml(&value) {
                Ok(v) => {
                    table.values.insert(name, v);
                }
                Err(kind) => {
                    table.invalid.insert(name, kind);
                }
            }
        }
        Ok(table)
    }
}

impl<const N: usize> From<[(&str, ConfigValue); N]> for ConfigureTable {
    fn from(pairs: [(&str, ConfigValue); N]) -> Self {
        ConfigureTable {
            values: pairs
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
            invalid: BTreeMap::new(),
        }
    }
}

/// One `[[generate]]` entry: a template cmod renders (ADR 0003), or a step
/// that runs a host tool (ADR 0006). An entry has exactly one of `template`
/// and `tool`; the keys of the other form are an error, so neither form is
/// half-read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateStep {
    /// `template` + `output`.
    Template(GenerateEntry),
    /// `tool` + `args`, `inputs`, `outputs`, `depfile`.
    Tool(ToolStep),
}

impl GenerateStep {
    /// The headers the entry writes, as written in the manifest.
    pub fn outputs(&self) -> Vec<&str> {
        match self {
            GenerateStep::Template(entry) => vec![entry.output.as_str()],
            GenerateStep::Tool(step) => step.outputs.iter().map(String::as_str).collect(),
        }
    }

    /// [`GenerateStep::outputs`] with `.` components and repeated `/`
    /// dropped, as [`GenerateEntry::normalized_output`].
    pub fn normalized_outputs(&self) -> Vec<String> {
        self.outputs().into_iter().map(normalize_relative).collect()
    }
}

impl Serialize for GenerateStep {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            GenerateStep::Template(entry) => entry.serialize(serializer),
            GenerateStep::Tool(step) => step.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GenerateStep {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        /// Every key either form may have; which form it is is decided
        /// below, so an unknown key is still named as before.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            template: Option<String>,
            output: Option<String>,
            tool: Option<String>,
            args: Option<Vec<String>>,
            inputs: Option<Vec<String>>,
            outputs: Option<Vec<String>>,
            depfile: Option<bool>,
        }
        let raw = Raw::deserialize(deserializer)?;
        match (raw.template, raw.tool) {
            (Some(_), Some(_)) => Err(D::Error::custom(
                "a [[generate]] entry has either `template` (a template cmod renders, ADR \
                 0003) or `tool` (a step that runs a [build-dependencies] tool, ADR 0006), \
                 not both",
            )),
            (Some(template), None) => {
                let tool_keys: Vec<&str> = [
                    ("args", raw.args.is_some()),
                    ("inputs", raw.inputs.is_some()),
                    ("outputs", raw.outputs.is_some()),
                    ("depfile", raw.depfile.is_some()),
                ]
                .into_iter()
                .filter_map(|(key, set)| set.then_some(key))
                .collect();
                if !tool_keys.is_empty() {
                    return Err(D::Error::custom(format!(
                        "the [[generate]] entry for template `{}` sets {}, which only a step \
                         with `tool` has; a template is rendered into its `output`",
                        template,
                        tool_keys
                            .iter()
                            .map(|k| format!("`{}`", k))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
                let output = raw
                    .output
                    .ok_or_else(|| D::Error::missing_field("output"))?;
                Ok(GenerateStep::Template(GenerateEntry { template, output }))
            }
            (None, Some(tool)) => {
                if raw.output.is_some() {
                    return Err(D::Error::custom(format!(
                        "the [[generate]] step running `{}` sets `output`; a step with `tool` \
                         lists the files it writes in `outputs`",
                        tool
                    )));
                }
                let outputs = raw
                    .outputs
                    .ok_or_else(|| D::Error::missing_field("outputs"))?;
                Ok(GenerateStep::Tool(ToolStep {
                    tool,
                    args: raw.args.unwrap_or_default(),
                    inputs: raw.inputs.unwrap_or_default(),
                    outputs,
                    depfile: raw.depfile.unwrap_or(false),
                    block: None,
                }))
            }
            // An entry with one form's other keys misses that form's key,
            // as ADR 0003 reported it.
            (None, None) if raw.output.is_some() => Err(D::Error::missing_field("template")),
            (None, None)
                if raw.args.is_some()
                    || raw.inputs.is_some()
                    || raw.outputs.is_some()
                    || raw.depfile.is_some() =>
            {
                Err(D::Error::missing_field("tool"))
            }
            (None, None) => Err(D::Error::custom(
                "a [[generate]] entry needs `template` (with `output`, ADR 0003) or `tool` \
                 (with `outputs`, ADR 0006)",
            )),
        }
    }
}

/// A `[[generate]]` step that runs a host tool (ADR 0006 section 2):
/// `tool`, a key of the package's `[build-dependencies]`, run with `args`
/// (no shell), reading `inputs` and writing `outputs`.
///
/// Arguments may use placeholders, which expand to absolute paths when the
/// step runs: `{input}`, `{inputs}`, `{output}`, `{outputs}`, `{depfile}`,
/// `{root}`, `{dep:<name>}` and `{gen}`; `{{` and `}}` are literal braces.
/// [`Manifest::check_generate`] checks them when the manifest is loaded.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ToolStep {
    /// The `[build-dependencies]` key of the tool to run.
    pub tool: String,
    /// The argument vector.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Files the step reads: relative to the package root, or starting
    /// with `{dep:<name>}/` for a file of another package.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// The headers the step writes, relative to the generated include
    /// directory, like a template's `output`.
    pub outputs: Vec<String>,
    /// Whether the tool writes a Make-format depfile at `{depfile}`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub depfile: bool,
    /// Where a step of a `[[target.*.generate]]` block was declared, for
    /// its label: set on the steps [`Manifest::effective_generate`] and
    /// [`Manifest::all_generate`] return, `None` for `[[generate]]`'s own.
    #[serde(skip)]
    pub block: Option<BlockPlace>,
}

/// A step's place in a `[[target.'<key>'.generate]]` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockPlace {
    /// The block's `[target]` key.
    pub key: String,
    /// The step's place among the block's entries, from 0.
    pub position: usize,
}

impl ToolStep {
    /// How messages name the step: its place among the package's
    /// `[[generate]]` entries (`index`, from 0, shown from 1), or among its
    /// block's (see [`ToolStep::block`]), and its first output.
    pub fn label(&self, index: usize) -> String {
        let place = match &self.block {
            Some(block) => format!(
                "[target.'{}'.generate] step {}",
                block.key,
                block.position + 1
            ),
            None => format!("[[generate]] step {}", index + 1),
        };
        match self.outputs.first() {
            Some(output) => format!("{} (`{}`)", place, output),
            None => format!("{} (no outputs)", place),
        }
    }
}

/// One `[[generate]]` template: render `template` into `output`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GenerateEntry {
    /// The template, relative to the package root, in CMake
    /// `configure_file` syntax (see [`crate::configure`]).
    pub template: String,
    /// The header to write, relative to the package's generated include
    /// directory ([`generated_include_dir`]), and so the path sources
    /// `#include`.
    pub output: String,
}

impl GenerateEntry {
    /// `output` with `.` components and repeated `/` dropped: two entries
    /// with the same normalised output write the same file.
    pub fn normalized_output(&self) -> String {
        normalize_relative(&self.output)
    }
}

/// The directory a package's `[[generate]]` headers are written to, for a
/// build in `profile`: `<package root>/build/<profile>/gen/include`. It goes
/// on the package's include path before `include_dirs`, and on its
/// consumers' like its `include_dirs`.
pub fn generated_include_dir(package_root: &Path, profile: crate::types::Profile) -> PathBuf {
    let profile_name = match profile {
        crate::types::Profile::Debug => "debug",
        crate::types::Profile::Release => "release",
    };
    package_root
        .join("build")
        .join(profile_name)
        .join("gen")
        .join("include")
}

/// `path` without `.` components or empty ones (`a//b`, a trailing `/`).
fn normalize_relative(path: &str) -> String {
    path.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// What is wrong with `path` as a relative path that must stay inside its
/// directory, or `None`. Manifests are shared between platforms, so
/// directories are separated by `/` only.
fn relative_path_problem(path: &str) -> Option<&'static str> {
    let bytes = path.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if path.is_empty() {
        Some("is empty")
    } else if path.contains('\\') {
        Some("contains `\\`; separate directories with `/`")
    } else if path.starts_with('/') || has_drive || Path::new(path).is_absolute() {
        Some("is absolute; it must be relative")
    } else if path.split('/').any(|c| c == "..") {
        Some("contains `..`")
    } else if path.ends_with('/') || normalize_relative(path).is_empty() {
        Some("does not name a file")
    } else {
        None
    }
}

/// The placeholders a tool step's arguments may use, as messages list them.
const PLACEHOLDERS: &str = "`{input}`, `{inputs}`, `{output}`, `{outputs}`, `{depfile}`, \
                            `{root}`, `{dep:<name>}` and `{gen}`";

/// The placeholders in `arg`, a tool step's argument, by name (`input`,
/// `dep:llvm`), in order. `{{` and `}}` are literal braces; a brace with
/// no partner is an error, as is an empty name.
fn placeholders(arg: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = arg;
    while let Some(at) = rest.find(['{', '}']) {
        let after = &rest[at + 1..];
        if rest[at..].starts_with("{{") || rest[at..].starts_with("}}") {
            rest = &after[1..];
            continue;
        }
        if rest[at..].starts_with('}') {
            return Err(
                "has a `}` with no opening `{`; write `}}` for a literal brace".to_string(),
            );
        }
        let Some(end) = after.find('}') else {
            return Err(
                "has a `{` with no closing `}`; write `{{` for a literal brace".to_string(),
            );
        };
        let name = &after[..end];
        if name.is_empty() || name.contains('{') {
            return Err(format!(
                "has `{{{}}}`, which is not a placeholder; write `{{{{` and `}}}}` for literal \
                 braces",
                name
            ));
        }
        names.push(name);
        rest = &after[end + 1..];
    }
    Ok(names)
}

/// The directory a tool step's staging directory gives the tool for its
/// temporary files (`TMPDIR`); nothing under it is an output.
pub const STEP_TMP_DIR: &str = "tmp";

/// The file in a tool step's staging directory that `{depfile}` names.
pub const STEP_DEPFILE: &str = ".cmod-depfile.d";

/// `arg`, a tool step's argument, with each placeholder replaced by what
/// `value` gives for its name (`input`, `dep:llvm`) and `{{`, `}}` turned
/// into braces: the grammar [`Manifest::check_generate`] checks when the
/// manifest is loaded. `{inputs}` and `{outputs}`, which expand to several
/// arguments, are the caller's to handle before this.
pub fn expand_placeholders(
    arg: &str,
    mut value: impl FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if rest[at..].starts_with("{{") || rest[at..].starts_with("}}") {
            out.push_str(&rest[at..at + 1]);
            rest = &after[1..];
            continue;
        }
        if rest[at..].starts_with('}') {
            return Err(format!(
                "argument `{}` has a `}}` with no opening `{{`",
                arg
            ));
        }
        let Some(end) = after.find('}') else {
            return Err(format!(
                "argument `{}` has a `{{` with no closing `}}`",
                arg
            ));
        };
        out.push_str(&value(&after[..end])?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The entries of the `[[target.'<key>'.generate]]` block `entries`, each
/// tool step marked with its place in the block ([`ToolStep::block`]).
fn block_entries(key: &str, entries: &[GenerateStep]) -> Vec<GenerateStep> {
    entries
        .iter()
        .enumerate()
        .map(|(position, entry)| match entry {
            GenerateStep::Tool(step) => GenerateStep::Tool(ToolStep {
                block: Some(BlockPlace {
                    key: key.to_string(),
                    position,
                }),
                ..step.clone()
            }),
            GenerateStep::Template(_) => entry.clone(),
        })
        .collect()
}

/// Who writes a `[[generate]]` output: a template, or a tool step by its
/// [`ToolStep::label`].
#[derive(Clone)]
enum Writer {
    Template(String),
    Step(String),
}

impl std::fmt::Display for Writer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Writer::Template(template) => write!(f, "template `{}`", template),
            Writer::Step(label) => f.write_str(label),
        }
    }
}

/// The error for `output`, written by `first` and again by `second`.
fn written_twice(output: &str, first: &Writer, second: &Writer) -> String {
    format!(
        "[[generate]] output `{}` is written by two entries ({} and {}; outputs that differ \
         only in case are one file on macOS and Windows); each output must come from one \
         entry",
        output, first, second
    )
}

/// A flag a package may pass to the compiles of the packages that use it
/// (ADR 0008, section 3), and the compilers that get it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicFlag {
    /// The flag, as a manifest writes it and the compiler receives it.
    pub flag: &'static str,
    /// The compilers it is passed to; the others get nothing.
    pub compilers: &'static [Compiler],
}

/// The flags `public_flags` accepts (ADR 0008, section 3). Anything that
/// could add code to a consumer's compile (`/FI`, `-include`, `-fplugin=`)
/// must never be here.
pub const PUBLIC_FLAGS: &[PublicFlag] = &[
    // Sources and the execution character set are UTF-8. Clang and GCC
    // read and write UTF-8 already.
    PublicFlag {
        flag: "/utf-8",
        compilers: &[Compiler::Msvc],
    },
];

/// The [`PUBLIC_FLAGS`] entry for `flag`, if there is one.
pub fn public_flag(flag: &str) -> Option<&'static PublicFlag> {
    PUBLIC_FLAGS.iter().find(|f| f.flag == flag)
}

/// Why `define` cannot be a `public_defines` entry (ADR 0008, section 2).
/// It must be `NAME` or `NAME=VALUE`: `NAME` an identifier of ASCII
/// letters, digits and `_` that does not start with a digit, at most 128
/// characters; `VALUE` printable ASCII without spaces, at most 256. So
/// `-D<entry>` can only define a macro.
pub fn check_public_define(define: &str) -> Result<(), &'static str> {
    let (name, value) = match define.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (define, None),
    };
    let Some(first) = name.chars().next() else {
        return Err("has no macro name");
    };
    if name.len() > 128 {
        return Err("has a name longer than 128 characters");
    }
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err("must start with a letter or `_`");
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("has a name that holds a character other than ASCII letters, digits and `_`");
    }
    if let Some(value) = value {
        if value.len() > 256 {
            return Err("has a value longer than 256 characters");
        }
        if !value.chars().all(|c| c.is_ascii_graphic()) {
            return Err(
                "has a value that holds a space or a character that is not printable ASCII",
            );
        }
    }
    Ok(())
}

/// Why `name` cannot be a `system_libs` or `frameworks` entry (ADR 0007,
/// section 2): it must start with an ASCII letter, digit or `_`, hold only
/// ASCII letters, digits and `_ . + -`, and be at most 128 characters, so
/// it can only become a library or framework name, never a linker option
/// or a path.
pub fn check_link_name(name: &str) -> Result<(), &'static str> {
    let Some(first) = name.chars().next() else {
        return Err("is empty");
    };
    if name.len() > 128 {
        return Err("is longer than 128 characters");
    }
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return Err("must start with a letter, a digit or `_`");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'))
    {
        return Err("may hold only ASCII letters, digits and `_ . + -`");
    }
    Ok(())
}

/// A configure value as it is written in TOML, for messages.
fn toml_repr(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Bool(b) => b.to_string(),
        ConfigValue::Int(n) => n.to_string(),
        ConfigValue::Str(s) => format!("{:?}", s),
    }
}

/// The keys a `[target.*.build]` block may set. Each list is appended to
/// the `[build]` list of the same name when the block matches.
///
/// Any other key (`type`, `optimization`, `lto`, ...) is kept in
/// [`TargetBuild::unknown`] so that loading can reject it and name the
/// block (see [`Manifest::check_target_keys`]): a predicate never changes
/// what kind of artifact a package is.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TargetBuild {
    /// Source directories to add.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Exclude patterns to add.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Include directories to add.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_dirs: Vec<String>,
    /// Compiler flags to add.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_flags: Vec<String>,
    /// Assembly file patterns to add (ADR 0005).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assembly: Vec<String>,
    /// System libraries to add (ADR 0007).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_libs: Vec<String>,
    /// Apple frameworks to add (ADR 0007).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frameworks: Vec<String>,
    /// Public defines to add (ADR 0008).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_defines: Vec<String>,
    /// Public flags to add (ADR 0008).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_flags: Vec<String>,
    /// Keys a target build block may not set. Loading fails when this is
    /// not empty.
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
}

/// The keys a `[target.*.build]` block may set.
pub const TARGET_BUILD_KEYS: &[&str] = &[
    "sources",
    "exclude",
    "include_dirs",
    "extra_flags",
    "assembly",
    "system_libs",
    "frameworks",
    "public_defines",
    "public_flags",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub edition: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub name: String,
    pub root: PathBuf,
}

/// A dependency can be specified as a simple version string or an expanded table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Dependency {
    /// Simple version string: `"^1.2"`
    Simple(String),
    /// Expanded dependency specification.
    Detailed(DetailedDependency),
}

/// A string is a version requirement; a table is read strictly, so an
/// unknown key in it is named (an untagged enum would only say that no form
/// matched).
impl<'de> Deserialize<'de> for Dependency {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match toml::Value::deserialize(deserializer)? {
            toml::Value::String(version) => Ok(Dependency::Simple(version)),
            value @ toml::Value::Table(_) => value
                .try_into::<DetailedDependency>()
                .map(Dependency::Detailed)
                .map_err(|e| D::Error::custom(e.message())),
            other => Err(D::Error::custom(format!(
                "a dependency is a version requirement (\"^1.2\") or a table, not a {}",
                other.type_str()
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailedDependency {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub git: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    /// Whether to use default features (defaults to true).
    #[serde(default = "default_true")]
    pub default_features: bool,
    /// Inherit from workspace dependencies.
    #[serde(default)]
    pub workspace: bool,
}

fn default_true() -> bool {
    true
}

impl Dependency {
    /// Extract the version constraint string, if any.
    pub fn version_req(&self) -> Option<&str> {
        match self {
            Dependency::Simple(v) => Some(v.as_str()),
            Dependency::Detailed(d) => d.version.as_deref(),
        }
    }

    /// Extract the Git URL. For simple dependencies, the key itself is the URL.
    pub fn git_url(&self) -> Option<&str> {
        match self {
            Dependency::Simple(_) => None,
            Dependency::Detailed(d) => d.git.as_deref(),
        }
    }

    /// Check whether this is a path dependency.
    pub fn is_path(&self) -> bool {
        matches!(self, Dependency::Detailed(d) if d.path.is_some())
    }

    /// Extract the local path, if this is a path dependency.
    pub fn path(&self) -> Option<&std::path::Path> {
        match self {
            Dependency::Detailed(d) => d.path.as_deref(),
            _ => None,
        }
    }

    /// Check whether this is a workspace dependency reference.
    pub fn is_workspace(&self) -> bool {
        matches!(self, Dependency::Detailed(d) if d.workspace)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compat {
    #[serde(default)]
    pub cpp: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Refused ([`Manifest::check_removed_keys`]), whatever its value.
    #[serde(default, skip_serializing)]
    pub llvm: Option<toml::Value>,
    /// Refused ([`Manifest::check_removed_keys`]), whatever its value.
    #[serde(default, skip_serializing)]
    pub abi: Option<toml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toolchain {
    #[serde(default)]
    pub compiler: Option<Compiler>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub cxx_standard: Option<String>,
    #[serde(default)]
    pub stdlib: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub sysroot: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Build {
    #[serde(default, rename = "type")]
    pub build_type: Option<BuildType>,
    #[serde(default)]
    pub optimization: Option<OptimizationLevel>,
    #[serde(default)]
    pub lto: Option<bool>,
    #[serde(default)]
    pub parallel: Option<bool>,
    #[serde(default)]
    pub incremental: Option<bool>,
    /// Additional include directories (relative to project root).
    #[serde(default)]
    pub include_dirs: Vec<String>,
    /// Extra compiler flags.
    #[serde(default)]
    pub extra_flags: Vec<String>,
    /// Source directories (relative to project root). Defaults to `["src"]`.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Glob patterns for files to exclude from source discovery.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// The assembly files to build (ADR 0005): patterns with `exclude`'s
    /// syntax, matched against each file's path relative to a source
    /// directory and against its name. Assembly is never discovered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assembly: Vec<String>,
    /// System libraries the linker finds on its own path, linked into
    /// every executable, shared library and test that uses this package
    /// (ADR 0007): `-l<name>`, or `<name>.lib` with MSVC.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_libs: Vec<String>,
    /// Apple frameworks linked like [`Build::system_libs`], on Apple
    /// targets only (ADR 0007): `-framework <name>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frameworks: Vec<String>,
    /// Preprocessor definitions, `NAME` or `NAME=VALUE`, for this
    /// package's compiles and those of every package that uses it
    /// (ADR 0008).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_defines: Vec<String>,
    /// Compiler flags from [`PUBLIC_FLAGS`], for this package's compiles
    /// and those of every package that uses it (ADR 0008).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_flags: Vec<String>,
    /// Distributed build configuration.
    #[serde(default)]
    pub distributed: Option<DistributedBuildConfig>,
    /// Source directories named only by `[target.*.build]` blocks that do
    /// not match. [`Manifest::effective_build`] sets it; it is never read
    /// from or written to `cmod.toml`. See [`Build::is_active_source`].
    #[serde(skip)]
    pub inactive_sources: Vec<String>,
}

impl Build {
    /// The compile flags `public_defines` and `public_flags` give a
    /// compile with `compiler` (ADR 0008): `-D<entry>` for each define,
    /// then each flag the compiler gets, each once, in manifest order.
    /// Entries were checked when the manifest loaded.
    pub fn public_compile_flags(&self, compiler: &Compiler) -> Vec<String> {
        let mut flags: Vec<String> = Vec::new();
        let defines = self.public_defines.iter().map(|d| format!("-D{}", d));
        let options = self
            .public_flags
            .iter()
            .filter(|f| public_flag(f).is_some_and(|p| p.compilers.contains(compiler)))
            .cloned();
        for flag in defines.chain(options) {
            if !flags.contains(&flag) {
                flags.push(flag);
            }
        }
        flags
    }

    /// The source directories under `root`: `sources`, or `src` when there
    /// are none.
    pub fn source_dirs(&self, root: &Path) -> Vec<PathBuf> {
        if self.sources.is_empty() {
            vec![root.join("src")]
        } else {
            self.sources.iter().map(|s| root.join(s)).collect()
        }
    }

    /// Whether `file`, found under one of [`Build::source_dirs`], is
    /// compiled. The deepest source directory that holds it decides: a file
    /// under `src/windows`, which only a `cfg(windows)` block names, is not
    /// compiled on Linux even though the default `src` holds it too. With
    /// no non-matching block naming sources, every file is.
    pub fn is_active_source(&self, root: &Path, file: &Path) -> bool {
        if self.inactive_sources.is_empty() {
            return true;
        }
        let deepest = |dirs: Vec<PathBuf>| {
            dirs.into_iter()
                .filter(|d| file.starts_with(d))
                .map(|d| {
                    d.components()
                        .filter(|c| !matches!(c, std::path::Component::CurDir))
                        .count()
                })
                .max()
        };
        let inactive = self.inactive_sources.iter().map(|d| root.join(d)).collect();
        match (deepest(self.source_dirs(root)), deepest(inactive)) {
            (_, None) => true,
            (None, Some(_)) => false,
            (Some(active), Some(inactive)) => active >= inactive,
        }
    }
}

/// Configuration for distributed builds in cmod.toml `[build.distributed]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistributedBuildConfig {
    /// Whether distributed builds are enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Worker endpoint URLs.
    #[serde(default)]
    pub workers: Vec<String>,
    /// Scheduling strategy: "least_loaded", "round_robin", "target_affinity".
    #[serde(default)]
    pub scheduler: Option<String>,
    /// Environment variable name containing the authentication token for worker
    /// communication (e.g., `"CMOD_DISTRIBUTED_AUTH_TOKEN"`).  The actual secret
    /// is read from the environment at runtime — never store tokens in the manifest.
    #[serde(default)]
    pub auth_token_env: Option<String>,
    /// Timeout for individual compilation tasks (seconds).
    #[serde(default)]
    pub task_timeout: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    #[serde(default)]
    pub framework: Option<String>,
    #[serde(default)]
    pub test_patterns: Vec<String>,
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    /// Custom test runner command: a program, or a program and its
    /// arguments (#252).
    #[serde(default)]
    pub runner: Option<TestRunner>,
    /// Additional compiler flags for test compilation.
    #[serde(default)]
    pub extra_flags: Vec<String>,
    /// Default per-test timeout in seconds (overridden by CLI --timeout).
    #[serde(default)]
    pub timeout: Option<u64>,
}

/// `[test] runner`: a string, or an array of the program and its arguments.
/// Each test runs as the runner's words followed by the test binary's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum TestRunner {
    /// `runner = "valgrind --leak-check=full"`. Split into words at
    /// whitespace, a word quoted in `'` or `"` kept whole, unless the
    /// whole string names a file, which beta.1 ran as one program.
    Command(String),
    /// `runner = ["valgrind", "--leak-check=full"]`, used as it is.
    Words(Vec<String>),
}

impl TestRunner {
    /// The program and arguments to run before the test binary's path;
    /// empty when the runner is `""` or `[]`, which runs the test directly.
    /// `exists` says whether a string names a program as it is, a file or a
    /// program on `PATH`. An unclosed quote is an error.
    pub fn words(&self, exists: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
        match self {
            TestRunner::Words(words) => Ok(words.clone()),
            TestRunner::Command(command) => {
                let command = command.trim();
                let plain = !command.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"');
                if command.is_empty() {
                    Ok(Vec::new())
                } else if plain || exists(command) {
                    Ok(vec![command.to_string()])
                } else {
                    split_words(command).ok_or_else(|| {
                        format!("[test] runner `{command}` has a quote that is not closed")
                    })
                }
            }
        }
    }
}

impl<'de> Deserialize<'de> for TestRunner {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = TestRunner;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string, or an array of strings")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<TestRunner, E> {
                Ok(TestRunner::Command(v.to_string()))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<TestRunner, A::Error> {
                let mut words = Vec::new();
                while let Some(word) = seq.next_element::<String>()? {
                    words.push(word);
                }
                Ok(TestRunner::Words(words))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// `command` split at whitespace, as a shell would without running one: a
/// part quoted in `'` or `"` keeps its whitespace. A backslash is kept as it
/// is, so Windows paths need no escaping. `None` when a quote is not closed.
fn split_words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            None => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// Formatting configuration (`[format]` section in cmod.toml).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Format {
    /// Additional directories to format (merged with src_dirs).
    #[serde(default)]
    pub include_dirs: Vec<String>,
    /// Glob patterns to exclude from formatting.
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// Linting configuration (`[lint]` section in cmod.toml).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lint {
    /// Additional directories to lint (merged with src_dirs).
    #[serde(default)]
    pub include_dirs: Vec<String>,
    /// Glob patterns to exclude from linting.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Maximum line length for the "line too long" rule. Default: 120.
    #[serde(default)]
    pub max_line_length: Option<usize>,
    /// Enable clang-tidy integration.
    #[serde(default)]
    pub clang_tidy: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    #[serde(default)]
    pub name: Option<String>,
    /// Unified version for all workspace members (optional).
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
    /// Refused ([`Manifest::check_removed_keys`]), whatever its value.
    #[serde(default, skip_serializing)]
    pub resolver: Option<toml::Value>,
    /// Dependency overrides for development (replace git deps with local paths).
    ///
    /// ```toml
    /// [workspace.patch]
    /// fmt = { path = "../my-local-fmt" }
    /// ```
    #[serde(default)]
    pub patch: BTreeMap<String, Dependency>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    #[serde(default)]
    pub local_path: Option<PathBuf>,
    #[serde(default)]
    pub shared_url: Option<String>,
    /// Time-to-live for cache entries (e.g., "7d", "24h", "30m").
    #[serde(default)]
    pub ttl: Option<String>,
    /// Maximum total cache size in human-readable form (e.g., "1G", "500M").
    #[serde(default)]
    pub max_size: Option<String>,
    /// Environment variable name containing the bearer token for remote cache
    /// authentication (e.g., `"CMOD_CACHE_AUTH_TOKEN"`).  The actual secret is
    /// read from the environment at runtime.
    #[serde(default)]
    pub auth_token_env: Option<String>,
    /// HTTP timeout in seconds for remote cache operations (default: 30).
    #[serde(default)]
    pub timeout: Option<u64>,
    /// Number of retry attempts for remote cache operations (default: 3).
    #[serde(default)]
    pub retries: Option<u32>,
    /// Whether to compress artifacts with zstd before uploading (default: true).
    #[serde(default)]
    pub compression: Option<bool>,
}

/// Project metadata for discoverability and documentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub links: BTreeMap<String, String>,
    #[serde(default)]
    pub documentation: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
}

/// IDE integration configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Ide {
    /// LSP server mode: "auto", "on", "off".
    #[serde(default)]
    pub lsp_server: Option<String>,
    /// Enable code completion integration.
    #[serde(default)]
    pub code_completion: Option<bool>,
    /// Enable real-time diagnostics.
    #[serde(default)]
    pub diagnostics: Option<bool>,
    /// Enable format-on-save.
    #[serde(default)]
    pub format_on_save: Option<bool>,
}

/// Plugin entry in the `[plugins]` section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginEntry {
    /// Path to the plugin directory or executable.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Plugin capabilities.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// ABI compatibility configuration for BMI distribution and version tracking.
///
/// Used to track ABI compatibility between modules and detect breaking
/// changes during dependency resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbiConfig {
    /// ABI version string for this module (e.g., "1.0").
    /// Bumped when ABI-breaking changes are made.
    #[serde(default)]
    pub version: Option<String>,
    /// ABI variant: "itanium" or "msvc".
    #[serde(default)]
    pub variant: Option<Abi>,
    /// Whether this module provides a stable ABI guarantee.
    #[serde(default)]
    pub stable: bool,
    /// Minimum required C++ standard for ABI compatibility (e.g., "20").
    #[serde(default)]
    pub min_cpp_standard: Option<String>,
    /// Platforms with verified ABI compatibility.
    #[serde(default)]
    pub verified_platforms: Vec<String>,
    /// Notes on ABI-breaking changes (changelog-like).
    #[serde(default)]
    pub breaking_changes: Vec<String>,
}

/// Security configuration for the project.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Security {
    /// Signing configuration (GPG key ID, SSH key path, etc.).
    #[serde(default)]
    pub signing_key: Option<String>,
    /// Signing backend: "pgp", "ssh", "sigstore".
    #[serde(default)]
    pub signing_backend: Option<String>,
    /// Whether to verify content hashes on dependency fetch.
    #[serde(default)]
    pub verify_checksums: Option<bool>,
    /// Trusted source URLs/patterns.
    #[serde(default)]
    pub trusted_sources: Vec<String>,
    /// Required signature policy: "none", "warn", "require".
    #[serde(default)]
    pub signature_policy: Option<String>,
    /// OIDC issuer for Sigstore keyless signing.
    #[serde(default)]
    pub oidc_issuer: Option<String>,
    /// Certificate identity (email) for Sigstore verification.
    #[serde(default)]
    pub certificate_identity: Option<String>,
    /// The repositories whose packages may run code at build time (ADR
    /// 0006 section 9): a fetched package that declares a `[[generate]]`
    /// tool step, provides a tool, or is in a tool's host closure needs its
    /// repository here. Each entry is one repository URL, compared after
    /// [`crate::types::normalize_repo_url`] with the URL the package was
    /// resolved from; no patterns. Only the root manifest's list counts
    /// ([`Security::check_build_tools`] is checked when the root is
    /// loaded); a dependency's is ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub build_tools: Vec<String>,
}

impl Security {
    /// Check that every `build_tools` entry names one repository: it parses
    /// as a repository URL ([`crate::types::normalize_repo_url`]) and has no
    /// `*`, as consent is never given by pattern. The error names the entry.
    pub fn check_build_tools(&self) -> Result<(), CmodError> {
        for entry in &self.build_tools {
            let invalid = |why: String| CmodError::InvalidManifest {
                reason: format!(
                    "[security] build_tools entry '{}' {}; write one repository URL, \
                     such as \"github.com/org/repo\"",
                    entry.escape_debug(),
                    why
                ),
            };
            if entry.contains('*') {
                return Err(invalid(
                    "is a pattern: consent names repositories one by one".into(),
                ));
            }
            if entry.trim().is_empty() {
                return Err(invalid("is empty".into()));
            }
            crate::types::normalize_repo_url(entry)
                .map_err(|e| invalid(format!("is not a repository URL ({})", e)))?;
        }
        Ok(())
    }
}

/// Publish configuration for distributing the module.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    /// Target registry (Git URL or custom server).
    #[serde(default)]
    pub registry: Option<String>,
    /// File patterns to include in published package.
    #[serde(default)]
    pub include: Vec<String>,
    /// File patterns to exclude from published package.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Tags for the release.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Build lifecycle hooks.
///
/// Shell commands executed at specific points in the build lifecycle.
/// Hooks run in the project root directory and fail the build on non-zero exit.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    /// Command to run before building starts.
    #[serde(default, rename = "pre-build")]
    pub pre_build: Option<String>,
    /// Command to run after a successful build.
    #[serde(default, rename = "post-build")]
    pub post_build: Option<String>,
    /// Command to run before publishing.
    #[serde(default, rename = "pre-publish")]
    pub pre_publish: Option<String>,
    /// Command to run before testing.
    #[serde(default, rename = "pre-test")]
    pub pre_test: Option<String>,
    /// Command to run after testing completes.
    #[serde(default, rename = "post-test")]
    pub post_test: Option<String>,
    /// Command to run before dependency resolution.
    #[serde(default, rename = "pre-resolve")]
    pub pre_resolve: Option<String>,
}

impl Manifest {
    /// Load a manifest from a `cmod.toml` file path.
    ///
    /// Like [`Manifest::from_str`], this rejects invalid `[target.*]` keys,
    /// configure values and `[[generate]]` entries; the error names the
    /// file.
    pub fn load(path: &Path) -> Result<Self, CmodError> {
        let content = std::fs::read_to_string(path).map_err(|_| CmodError::ManifestNotFound {
            path: path.display().to_string(),
        })?;
        let manifest = Self::parse_toml(&content)?;
        manifest
            .check()
            .map_err(|reason| CmodError::InvalidManifest {
                reason: format!("{}: {}", path.display(), reason),
            })?;
        Ok(manifest)
    }

    /// Parse a manifest from a TOML string.
    ///
    /// Fails on invalid TOML and on what [`Manifest::check`] rejects.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(content: &str) -> Result<Self, CmodError> {
        let manifest = Self::parse_toml(content)?;
        manifest
            .check()
            .map_err(|reason| CmodError::InvalidManifest { reason })?;
        Ok(manifest)
    }

    /// The checks loading runs, every problem reported at once: the
    /// dependency names ([`crate::types::check_dependency_name`]), the
    /// `[target.*]` keys ([`Manifest::check_target_keys`]), the keys cmod no
    /// longer has ([`Manifest::check_removed_keys`]), the
    /// generated headers ([`Manifest::check_generate`]) and the names of
    /// system libraries and frameworks ([`Manifest::check_link_names`]).
    pub fn check(&self) -> Result<(), String> {
        let mut errors: Vec<String> = Vec::new();
        // A dependency's name names its checkout directory.
        let names = self
            .dependencies
            .keys()
            .chain(self.dev_dependencies.keys())
            .chain(self.build_dependencies.keys())
            .chain(
                self.target
                    .values()
                    .flat_map(|spec| spec.dependencies.keys()),
            )
            .chain(self.workspace.iter().flat_map(|ws| ws.dependencies.keys()));
        errors.extend(names.filter_map(|name| crate::types::check_dependency_name(name).err()));
        if let Err(e) = self.check_target_keys() {
            errors.push(e);
        }
        errors.extend(self.check_removed_keys());
        errors.extend(self.check_build_dependencies());
        errors.extend(self.check_generate());
        errors.extend(self.check_link_names());
        errors.extend(self.check_public_settings());
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    /// Every `system_libs` and `frameworks` entry that is not a plain name
    /// (ADR 0007, section 2), in `[build]` and in each `[target.*.build]`
    /// block: a fetched package may name a library for its consumers'
    /// links, never pass the linker an option.
    pub fn check_link_names(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut check = |at: &str, key: &str, names: &[String]| {
            for name in names {
                if let Err(why) = check_link_name(name) {
                    errors.push(format!("{}: `{}` entry {:?} {}", at, key, name, why));
                }
            }
        };
        if let Some(build) = &self.build {
            check("[build]", "system_libs", &build.system_libs);
            check("[build]", "frameworks", &build.frameworks);
        }
        for (key, spec) in &self.target {
            if let Some(block) = &spec.build {
                let at = format!("[target.'{}'.build]", key);
                check(&at, "system_libs", &block.system_libs);
                check(&at, "frameworks", &block.frameworks);
            }
        }
        errors
    }

    /// Every `public_defines` entry that is not `NAME` or `NAME=VALUE`, and
    /// every `public_flags` entry not in [`PUBLIC_FLAGS`] (ADR 0008), in
    /// `[build]` and in each `[target.*.build]` block: a fetched package
    /// may define macros for its consumers' compiles, never pass them an
    /// arbitrary option.
    pub fn check_public_settings(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut check = |at: &str, defines: &[String], flags: &[String]| {
            for define in defines {
                if let Err(why) = check_public_define(define) {
                    errors.push(format!(
                        "{}: `public_defines` entry {:?} {}",
                        at, define, why
                    ));
                }
            }
            for flag in flags {
                if public_flag(flag).is_none() {
                    errors.push(format!(
                        "{}: `public_flags` entry {:?} is not one cmod passes to a \
                         package's users; it accepts {}",
                        at,
                        flag,
                        PUBLIC_FLAGS
                            .iter()
                            .map(|f| format!("`{}`", f.flag))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
        };
        if let Some(build) = &self.build {
            check("[build]", &build.public_defines, &build.public_flags);
        }
        for (key, spec) in &self.target {
            if let Some(block) = &spec.build {
                let at = format!("[target.'{}'.build]", key);
                check(&at, &block.public_defines, &block.public_flags);
            }
        }
        errors
    }

    /// The `[[generate]]` templates (ADR 0003), in manifest order.
    pub fn templates(&self) -> Vec<GenerateEntry> {
        self.generate
            .iter()
            .filter_map(|step| match step {
                GenerateStep::Template(entry) => Some(entry.clone()),
                GenerateStep::Tool(_) => None,
            })
            .collect()
    }

    /// The `[[generate]]` steps that run a tool (ADR 0006), each with its
    /// index among all `[[generate]]` entries (see [`ToolStep::label`]).
    pub fn tool_steps(&self) -> impl Iterator<Item = (usize, &ToolStep)> {
        self.generate
            .iter()
            .enumerate()
            .filter_map(|(index, step)| match step {
                GenerateStep::Tool(step) => Some((index, step)),
                GenerateStep::Template(_) => None,
            })
    }

    /// Whether `[[generate]]` or any `[[target.*.generate]]` block has an
    /// entry, matching or not (ADR 0006, Amendment 1, section 3): such a
    /// package has a generated include directory in every build, so its
    /// consumers' include paths do not depend on the context.
    pub fn has_generate(&self) -> bool {
        !self.generate.is_empty() || self.target.values().any(|t| !t.generate.is_empty())
    }

    /// Whether any `[[target.*.generate]]` block has an entry.
    pub fn has_target_generate_blocks(&self) -> bool {
        self.target.values().any(|t| !t.generate.is_empty())
    }

    /// `[[generate]]`'s entries, then those of every `[[target.*.generate]]`
    /// block, matching or not, blocks in key order, each tool step marked
    /// with its block ([`ToolStep::block`]): for consent, `cmod audit` and
    /// `cmod tidy`, which must see what any build may run or write.
    pub fn all_generate(&self) -> Vec<GenerateStep> {
        let mut entries = self.generate.clone();
        for (key, spec) in &self.target {
            entries.extend(block_entries(key, &spec.generate));
        }
        entries
    }

    /// The tool steps of [`Manifest::all_generate`], each with its index
    /// in that list.
    pub fn all_tool_steps(&self) -> Vec<(usize, ToolStep)> {
        self.all_generate()
            .into_iter()
            .enumerate()
            .filter_map(|(index, step)| match step {
                GenerateStep::Tool(step) => Some((index, step)),
                GenerateStep::Template(_) => None,
            })
            .collect()
    }

    /// The keys of the `[[target.*.generate]]` blocks that have entries and
    /// match `ctx`, in key order.
    pub fn matched_generate_blocks(&self, ctx: &CfgContext) -> Result<Vec<&str>, CmodError> {
        let mut matched = Vec::new();
        for (key, spec) in &self.target {
            if !spec.generate.is_empty() && target_key_matches(key, ctx)? {
                matched.push(key.as_str());
            }
        }
        Ok(matched)
    }

    /// The `[[generate]]` entries of a build in `ctx` (ADR 0006, Amendment
    /// 1): `[[generate]]`'s, then those of every matching
    /// `[[target.*.generate]]` block, blocks in key order, each tool step
    /// marked with its block ([`ToolStep::block`]).
    ///
    /// Loading has checked that no block writes an output `[[generate]]`
    /// writes. Two matching blocks that write one output are an error
    /// naming both, so the result never depends on which comes first. It
    /// also fails when a key cannot be evaluated in `ctx`.
    pub fn effective_generate(&self, ctx: &CfgContext) -> Result<Vec<GenerateStep>, CmodError> {
        let mut entries = self.generate.clone();
        let mut written_by: BTreeMap<String, &str> = BTreeMap::new();
        let mut conflicts = Vec::new();
        for key in self.matched_generate_blocks(ctx)? {
            let block = &self.target[key].generate;
            for entry in block {
                for output in entry.normalized_outputs() {
                    let folded = output.to_lowercase();
                    match written_by.get(folded.as_str()) {
                        Some(first) if *first != key => conflicts.push(format!(
                            "[[generate]] output `{}` is written by [target.'{}'.generate] and \
                             by [target.'{}'.generate], and both blocks match this build; \
                             make their conditions exclusive",
                            output, first, key
                        )),
                        Some(_) => {}
                        None => {
                            written_by.insert(folded, key);
                        }
                    }
                }
            }
            entries.extend(block_entries(key, block));
        }
        if conflicts.is_empty() {
            Ok(entries)
        } else {
            Err(CmodError::Other(format!(
                "{}: {}",
                self.package.name,
                conflicts.join("; ")
            )))
        }
    }

    /// This manifest with `generate` set to [`Manifest::effective_generate`]
    /// in `ctx` and no `[[target.*.generate]]` blocks: what a build in
    /// `ctx` renders and runs, for the code that reads `generate`,
    /// [`Manifest::templates`] and [`Manifest::tool_steps`].
    pub fn with_effective_generate(&self, ctx: &CfgContext) -> Result<Manifest, CmodError> {
        let mut manifest = self.clone();
        manifest.generate = self.effective_generate(ctx)?;
        for spec in manifest.target.values_mut() {
            spec.generate.clear();
        }
        Ok(manifest)
    }

    /// Problems with `[build-dependencies]` (ADR 0006 section 1), one
    /// message each:
    ///
    /// - a name it shares with `[dependencies]` or a
    ///   `[target.*.dependencies]` block must name the same package there:
    ///   the same repository or path (`cmod.lock` holds one package per
    ///   name; the resolver checks the versions agree);
    /// - an entry cannot be `optional`: no feature selects a tool.
    pub fn check_build_dependencies(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let blocks = std::iter::once(("[dependencies]".to_string(), &self.dependencies)).chain(
            self.target.iter().map(|(key, spec)| {
                (
                    format!("[target.'{}'.dependencies]", key),
                    &spec.dependencies,
                )
            }),
        );
        let blocks: Vec<_> = blocks.collect();
        for (name, dep) in &self.build_dependencies {
            if matches!(dep, Dependency::Detailed(d) if d.optional) {
                errors.push(format!(
                    "[build-dependencies]: `{}` is `optional`; a build-dependency is a tool \
                     the package's [[generate]] steps run, and no feature selects it",
                    name
                ));
            }
            for (at, deps) in &blocks {
                let Some(other) = deps.get(name) else {
                    continue;
                };
                if !same_package(name, dep, other) {
                    errors.push(format!(
                        "dependency `{}` is declared as different packages in \
                         [build-dependencies] and {}: a name is one package (one checkout, \
                         one cmod.lock entry), so both must name the same repository or \
                         path; give one of them another name",
                        name, at
                    ));
                }
            }
        }
        errors
    }

    /// Problems with `[configure]`, `[target.*.configure]` and
    /// `[[generate]]`, one message each:
    ///
    /// - a configure value must be a boolean, an integer or a string;
    /// - a `template` is a relative path inside the package: not absolute,
    ///   no `..`, `/` between directories;
    /// - an `output` is a relative path inside the generated include
    ///   directory, under the same rules, and no two entries write the same
    ///   one, ignoring case (one file on a case-insensitive filesystem).
    ///
    /// Whether a template exists, and whether it uses only defined
    /// variables, is checked when the build renders it.
    pub fn check_generate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let tables = std::iter::once(("[configure]".to_string(), Some(&self.configure))).chain(
            self.target.iter().map(|(key, spec)| {
                (
                    format!("[target.'{}'.configure]", key),
                    spec.configure.as_ref(),
                )
            }),
        );
        for (at, table) in tables {
            for (name, kind) in table.into_iter().flat_map(|t| &t.invalid) {
                errors.push(format!(
                    "{}: `{}` is {}; a configure value must be {}",
                    at, name, kind, CONFIG_VALUE_EXPECTED
                ));
            }
        }
        // Who writes each output: one namespace for templates and steps.
        // Each block is checked against `[[generate]]`, which is in every
        // build, and itself; two blocks may write one output when their
        // conditions exclude each other, which `effective_generate` checks.
        let mut outputs: BTreeMap<String, Writer> = BTreeMap::new();
        errors.extend(self.check_entries(&self.generate, "[[generate]]", &mut outputs));
        for (key, spec) in &self.target {
            let mut block_outputs = outputs.clone();
            errors.extend(self.check_entries(
                &block_entries(key, &spec.generate),
                &format!("[target.'{}'.generate]", key),
                &mut block_outputs,
            ));
        }
        errors
    }

    /// The problems with `entries`, `[[generate]]`'s or a block's (`at`
    /// names which, for templates; a step's label names its block), their
    /// outputs added to `outputs`.
    fn check_entries(
        &self,
        entries: &[GenerateStep],
        at: &str,
        outputs: &mut BTreeMap<String, Writer>,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        for (index, step) in entries.iter().enumerate() {
            let entry = match step {
                GenerateStep::Template(entry) => entry,
                GenerateStep::Tool(step) => {
                    errors.extend(self.check_tool_step(index, step, outputs));
                    continue;
                }
            };
            if let Some(problem) = relative_path_problem(&entry.template) {
                errors.push(format!(
                    "{} template `{}` {}: a template is a path relative to the \
                     package root, inside it",
                    at, entry.template, problem
                ));
            }
            if let Some(problem) = relative_path_problem(&entry.output) {
                errors.push(format!(
                    "{} output `{}` {}: an output is a path relative to the \
                     generated include directory (build/<profile>/gen/include), inside it",
                    at, entry.output, problem
                ));
                continue;
            }
            // Case folded: on a case-insensitive filesystem (the default
            // on macOS and Windows) outputs that differ only in case are one
            // file, and a manifest is shared across platforms.
            let key = entry.normalized_output().to_lowercase();
            match outputs.get(key.as_str()) {
                Some(Writer::Template(first)) => errors.push(format!(
                    "{} output `{}` is written by two entries (templates `{}` and \
                     `{}`; outputs that differ only in case are one file on macOS and \
                     Windows); each output must come from one template",
                    at, entry.output, first, entry.template
                )),
                Some(first) => errors.push(written_twice(
                    &entry.output,
                    first,
                    &Writer::Template(entry.template.clone()),
                )),
                None => {
                    outputs.insert(key, Writer::Template(entry.template.clone()));
                }
            }
        }
        errors
    }

    /// The problems with the tool step `step`, the `index`th `[[generate]]`
    /// entry (ADR 0006 section 2), one message each, naming the step
    /// ([`ToolStep::label`]) and the offending value. Its outputs are added
    /// to `outputs`, which templates share.
    fn check_tool_step(
        &self,
        index: usize,
        step: &ToolStep,
        outputs: &mut BTreeMap<String, Writer>,
    ) -> Vec<String> {
        let label = step.label(index);
        let mut errors = Vec::new();
        if !self.build_dependencies.contains_key(&step.tool) {
            errors.push(format!(
                "{}: tool `{}` is not a key of [build-dependencies]; a step runs a tool its \
                 own package declares there",
                label, step.tool
            ));
        }
        if step.outputs.is_empty() {
            errors.push(format!(
                "{}: `outputs` is empty; a step with `tool` writes at least one header",
                label
            ));
        }
        for output in &step.outputs {
            if let Some(problem) = relative_path_problem(output) {
                errors.push(format!(
                    "{}: output `{}` {}: an output is a path relative to the generated \
                     include directory (build/<profile>/gen/include), inside it",
                    label, output, problem
                ));
                continue;
            }
            let key = normalize_relative(output).to_lowercase();
            let first = key.split('/').next().unwrap_or_default();
            if first == STEP_TMP_DIR || key == STEP_DEPFILE.to_lowercase() {
                errors.push(format!(
                    "{}: output `{}` is a name the step's staging directory keeps for \
                     itself (`{}/` and `{}`); choose another",
                    label, output, STEP_TMP_DIR, STEP_DEPFILE
                ));
                continue;
            }
            let this = Writer::Step(label.clone());
            match outputs.get(&key) {
                Some(first) => errors.push(written_twice(output, first, &this)),
                None => {
                    outputs.insert(key, this);
                }
            }
        }
        for input in &step.inputs {
            if let Err(problem) = self.check_step_input(input) {
                errors.push(format!("{}: input `{}` {}", label, input, problem));
            }
        }
        let mut uses_depfile = false;
        for arg in &step.args {
            let names = match placeholders(arg) {
                Ok(names) => names,
                Err(problem) => {
                    errors.push(format!("{}: argument `{}` {}", label, arg, problem));
                    continue;
                }
            };
            for name in names {
                let problem = match name {
                    "input" | "output" => {
                        let (count, plural) = if name == "input" {
                            (step.inputs.len(), "inputs")
                        } else {
                            (step.outputs.len(), "outputs")
                        };
                        (count != 1).then(|| {
                            format!(
                                "uses `{{{}}}`, which is the only declared {}, and the step \
                                 declares {}; use `{{{}}}` for each as its own argument",
                                name, name, count, plural
                            )
                        })
                    }
                    "inputs" | "outputs" => (arg != &format!("{{{}}}", name)).then(|| {
                        format!(
                            "uses `{{{}}}` inside a longer argument; it expands to one \
                             argument per file, so it must be a whole argument",
                            name
                        )
                    }),
                    "depfile" => {
                        uses_depfile = true;
                        (!step.depfile).then(|| {
                            "uses `{depfile}`, but the step does not set `depfile = true`"
                                .to_string()
                        })
                    }
                    "root" | "gen" => None,
                    _ => match name.strip_prefix("dep:") {
                        Some(dep) => self.check_step_dep(dep).err(),
                        None => Some(format!(
                            "uses the unknown placeholder `{{{}}}`; the placeholders are \
                             {}, and `{{{{` and `}}}}` are literal braces",
                            name, PLACEHOLDERS
                        )),
                    },
                };
                if let Some(problem) = problem {
                    errors.push(format!("{}: argument `{}` {}", label, arg, problem));
                }
            }
        }
        if step.depfile && !uses_depfile {
            errors.push(format!(
                "{}: sets `depfile = true`, but no argument passes `{{depfile}}`, where the \
                 tool writes it",
                label
            ));
        }
        errors
    }

    /// What is wrong with `input`, an input of a tool step: a path
    /// relative to the package root, or `{dep:<name>}/` and a path relative
    /// to that package's root, with no globs, `..`, absolute path or `\`,
    /// and not under `build/`. Whether it exists is checked when the step
    /// runs: a `{dep:<name>}` root is not known before that.
    fn check_step_input(&self, input: &str) -> Result<(), String> {
        let rel = match input.strip_prefix("{dep:") {
            Some(rest) => {
                let Some((dep, rel)) = rest.split_once('}') else {
                    return Err("has a `{` with no closing `}`".to_string());
                };
                self.check_step_dep(dep)?;
                match rel.strip_prefix('/') {
                    Some(rel) => rel,
                    None => {
                        return Err(format!(
                            "must name a file under `{{dep:{}}}`, as `{{dep:{}}}/<path>`",
                            dep, dep
                        ))
                    }
                }
            }
            None => input,
        };
        if rel.contains(['{', '}']) {
            return Err(
                "has a placeholder; an input is a path relative to the package root, or \
                 starts with `{dep:<name>}/`"
                    .to_string(),
            );
        }
        if rel.contains(['*', '?', '[', ']']) {
            return Err("has a glob character; list each input file".to_string());
        }
        if let Some(problem) = relative_path_problem(rel) {
            return Err(format!(
                "{}: an input is a path relative to the package root, inside it",
                problem
            ));
        }
        if normalize_relative(rel)
            .split('/')
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("build"))
        {
            return Err(
                "is under `build/`, which cmod writes; an input is a source file".to_string(),
            );
        }
        Ok(())
    }

    /// Whether `{dep:<name>}` may name `name`: a key of this manifest's
    /// `[dependencies]` or `[build-dependencies]`. A dependency only
    /// `[target.*.dependencies]` declares is refused: a step runs for every
    /// target, and such a package is not there for every target.
    fn check_step_dep(&self, name: &str) -> Result<(), String> {
        if self.dependencies.contains_key(name) || self.build_dependencies.contains_key(name) {
            return Ok(());
        }
        let target_only = self
            .target
            .values()
            .any(|spec| spec.dependencies.contains_key(name));
        Err(if target_only {
            format!(
                "uses `{{dep:{}}}`, but `{}` is declared only in [target.*.dependencies]; a \
                 step runs for every target, so it can read only a package declared in \
                 [dependencies] or [build-dependencies]",
                name, name
            )
        } else {
            format!(
                "uses `{{dep:{}}}`, but `{}` is not a key of this package's [dependencies] \
                 or [build-dependencies]",
                name, name
            )
        })
    }

    /// The keys of the `[target.*.configure]` blocks that match `ctx`, in
    /// key order.
    pub fn matched_configure_blocks(&self, ctx: &CfgContext) -> Result<Vec<&str>, CmodError> {
        let mut matched = Vec::new();
        for (key, spec) in &self.target {
            if spec.configure.is_some() && target_key_matches(key, ctx)? {
                matched.push(key.as_str());
            }
        }
        Ok(matched)
    }

    /// The configure variables for a build in `ctx`: `[configure]`, with the
    /// variables of every matching `[target.*.configure]` block set over
    /// it. A block may also set a variable `[configure]` does not have.
    ///
    /// Two matching blocks that set one variable to different values are an
    /// error naming both blocks and the variable, so the result never
    /// depends on which block comes first. Like
    /// [`Manifest::effective_build`], it also fails when a key cannot be
    /// evaluated in `ctx`.
    pub fn effective_configure(
        &self,
        ctx: &CfgContext,
    ) -> Result<BTreeMap<String, ConfigValue>, CmodError> {
        let mut vars = self.configure.values.clone();
        let mut set_by: BTreeMap<&str, (&str, &ConfigValue)> = BTreeMap::new();
        let mut conflicts = Vec::new();
        for (key, spec) in &self.target {
            let Some(block) = &spec.configure else {
                continue;
            };
            if !target_key_matches(key, ctx)? {
                continue;
            }
            for (name, value) in &block.values {
                match set_by.get(name.as_str()) {
                    Some((first, first_value)) if *first_value != value => {
                        conflicts.push(format!(
                            "configure variable `{}` is set to {} by [target.'{}'.configure] \
                             and to {} by [target.'{}'.configure], and both blocks match this \
                             build; set it in one of them, or make their conditions exclusive",
                            name,
                            toml_repr(first_value),
                            first,
                            toml_repr(value),
                            key
                        ));
                    }
                    Some(_) => {}
                    None => {
                        set_by.insert(name, (key, value));
                    }
                }
                vars.insert(name.clone(), value.clone());
            }
        }
        if conflicts.is_empty() {
            Ok(vars)
        } else {
            Err(CmodError::InvalidManifest {
                reason: format!("{}: {}", self.package.name, conflicts.join("\n")),
            })
        }
    }

    /// Parse `content`, refusing a top-level key that is not one of
    /// [`MANIFEST_KEYS`] before anything else, so a misspelt `[pakage]` is
    /// named as such rather than as a missing `[package]`.
    fn parse_toml(content: &str) -> Result<Self, CmodError> {
        let invalid = |reason: String| CmodError::InvalidManifest { reason };
        let table: toml::Table = content
            .parse()
            .map_err(|e: toml::de::Error| invalid(e.to_string()))?;
        let unknown: Vec<String> = table
            .keys()
            .filter(|k| !MANIFEST_KEYS.contains(&k.as_str()))
            .map(|k| match crate::cfg::suggest(k, MANIFEST_KEYS) {
                Some(s) => format!("`{}` is not a key of cmod.toml (did you mean `{}`?)", k, s),
                None => format!(
                    "`{}` is not a key of cmod.toml; it may have {}",
                    k,
                    MANIFEST_KEYS
                        .iter()
                        .map(|k| format!("`{}`", k))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })
            .collect();
        if !unknown.is_empty() {
            return Err(invalid(unknown.join("\n")));
        }
        toml::from_str(content)
            .map_err(|e: toml::de::Error| invalid(suggest_known_field(&e.to_string())))
    }

    /// Check every `[target.*]` key, reporting all problems at once:
    ///
    /// - the key must be a valid `cfg(...)` expression or a target triple,
    ///   with no unknown key, bare word, `profile` or `compiler` value;
    /// - a `feature` it names must be declared in `[features]`. The name of an
    ///   optional dependency, which `--features` also accepts, is not enough:
    ///   such a feature is visible to `cfg` only once declared, as in
    ///   `opt = ["dep:opt"]`;
    /// - a `build` block may only set `sources`, `exclude`, `include_dirs`,
    ///   `extra_flags` and `assembly` ([`TARGET_BUILD_KEYS`]);
    /// - a block with dependencies may only use platform keys, so the set of
    ///   packages to fetch never depends on the profile, the compiler or the
    ///   features (optional dependencies go under `[features]` and `dep:`);
    /// - a dependency declared in more than one of `[dependencies]` and the
    ///   `[target.*.dependencies]` blocks must name the same package each
    ///   time: the same source, version requirement, pin, `optional` and
    ///   `default_features` (only `features` may differ). `cmod.lock` holds
    ///   one package per name for every target, so it could not honour a
    ///   block that asks for another.
    pub fn check_target_keys(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        errors.extend(self.conflicting_declarations());
        for (key, spec) in &self.target {
            let at = format!("[target.'{}']", key);
            for name in spec.unknown.keys() {
                errors.push(format!(
                    "{}: `{}` is not a key of a target table; it may have {}",
                    at,
                    name,
                    TARGET_KEYS
                        .iter()
                        .map(|k| format!("`{}`", k))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if let Some(build) = &spec.build {
                for name in build.unknown.keys() {
                    errors.push(format!(
                        "[target.'{}'.build]: `{}` cannot be set in a target build block; it \
                         may only add to {} (set `{}` in [build])",
                        key,
                        name,
                        TARGET_BUILD_KEYS
                            .iter()
                            .map(|k| format!("`{}`", k))
                            .collect::<Vec<_>>()
                            .join(", "),
                        name
                    ));
                }
            }
            let expr = match TargetSelector::parse(key) {
                Ok(TargetSelector::Cfg(expr)) => expr,
                Ok(TargetSelector::Triple(_)) => continue,
                Err(e) => {
                    errors.push(format!("{}: {}", at, e));
                    continue;
                }
            };
            for p in expr.predicates() {
                if let crate::cfg::CfgPredicate::Feature(f) = p {
                    if !self.features.contains_key(f) {
                        let mut msg =
                            format!("{}: feature `{}` is not declared in [features]", at, f);
                        let optional_dep = matches!(
                            self.dependencies.get(f),
                            Some(Dependency::Detailed(d)) if d.optional
                        );
                        if optional_dep {
                            msg.push_str(&format!(
                                " (`{}` is an optional dependency; to test it in `cfg`, \
                                 declare `{} = [\"dep:{}\"]` in [features])",
                                f, f, f
                            ));
                        }
                        errors.push(msg);
                    }
                }
            }
            if !spec.dependencies.is_empty() && expr.uses_config_keys() {
                errors.push(format!(
                    "{}.dependencies: `profile`, `compiler` and `feature` cannot select \
                     dependencies; declare the dependency `optional = true` and enable it \
                     from [features] with `dep:` instead",
                    at
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    /// One message per dependency declared differently in two places (see
    /// [`Manifest::check_target_keys`]).
    fn conflicting_declarations(&self) -> Vec<String> {
        let mut first: BTreeMap<&str, (String, &Dependency)> = BTreeMap::new();
        let mut errors = Vec::new();
        let blocks = std::iter::once(("[dependencies]".to_string(), &self.dependencies)).chain(
            self.target.iter().map(|(key, spec)| {
                (
                    format!("[target.'{}'.dependencies]", key),
                    &spec.dependencies,
                )
            }),
        );
        for (at, deps) in blocks {
            for (name, dep) in deps {
                match first.get(name.as_str()) {
                    None => {
                        first.insert(name, (at.clone(), dep));
                    }
                    Some((first_at, first_dep)) => {
                        if declaration_identity(first_dep) != declaration_identity(dep) {
                            errors.push(format!(
                                "dependency `{}` is declared differently in {} and {}: \
                                 cmod.lock holds one `{}` for every target, so each declaration \
                                 must name the same source, version and pin (only `features` \
                                 may differ); declare it once, or give one of them another name",
                                name, first_at, at, name
                            ));
                        }
                    }
                }
            }
        }
        errors
    }

    /// One message per key this manifest sets that cmod no longer has
    /// (#249). Nothing ever read them: each warned from 0.1.0-alpha.22 and
    /// is an error since 0.1.0-rc.1 (ADR 0011, C4).
    pub fn check_removed_keys(&self) -> Vec<String> {
        let gone = |key: &str, extra: &str| {
            format!("`{key}` {NO_LONGER_ACCEPTED}: it did nothing, so delete it{extra}")
        };
        let mut errors = Vec::new();
        if self
            .workspace
            .as_ref()
            .is_some_and(|w| w.resolver.is_some())
        {
            errors.push(gone(
                "[workspace] resolver",
                " (`cmod init --workspace` wrote it before 0.1.0-alpha.22)",
            ));
        }
        if let Some(compat) = &self.compat {
            if compat.llvm.is_some() {
                errors.push(gone("[compat] llvm", ""));
            }
            if compat.abi.is_some() {
                errors.push(gone("[compat] abi", ""));
            }
        }
        errors
    }

    /// Notes about `[target.*]` keys that match but should change, such as
    /// `target_arch = "arm64"`. Keys that do not parse are skipped; loading
    /// reports them.
    pub fn cfg_warnings(&self) -> Vec<String> {
        self.target
            .keys()
            .filter_map(|key| Some((key, TargetSelector::parse(key).ok()?)))
            .flat_map(|(key, sel)| {
                sel.warnings()
                    .into_iter()
                    .map(move |w| format!("[target.'{}']: {}", key, w))
            })
            .collect()
    }

    /// Whether any `[target.*]` table has a `build` block.
    pub fn has_target_build_blocks(&self) -> bool {
        self.target.values().any(|spec| spec.build.is_some())
    }

    /// The keys of the `[target.*.build]` blocks that match `ctx`, in the
    /// order they are applied (the order of their key strings).
    pub fn matched_build_blocks(&self, ctx: &CfgContext) -> Result<Vec<&str>, CmodError> {
        let mut matched = Vec::new();
        for (key, spec) in &self.target {
            if spec.build.is_some() && target_key_matches(key, ctx)? {
                matched.push(key.as_str());
            }
        }
        Ok(matched)
    }

    /// The `[build]` settings for a build in `ctx`: the base `[build]` table
    /// with the `sources`, `exclude`, `include_dirs`, `extra_flags`,
    /// `assembly`, `system_libs`, `frameworks`, `public_defines` and
    /// `public_flags` of every matching `[target.*.build]` block appended
    /// to it.
    ///
    /// Blocks are applied in the order of their key strings, so the result
    /// does not depend on how the file is laid out. When `[build]` names no
    /// `sources` (meaning `src`) and a matching block adds some, `src` is
    /// kept first. The source directories of blocks that do not match are
    /// recorded in [`Build::inactive_sources`].
    ///
    /// `manifest.build` itself is never changed: every reader of those four
    /// lists goes through this. It fails when a key cannot be evaluated in
    /// `ctx`, such as `profile` in a context without one.
    pub fn effective_build(&self, ctx: &CfgContext) -> Result<Build, CmodError> {
        let mut build = self.build.clone().unwrap_or_default();
        let mut inactive = Vec::new();
        for (key, spec) in &self.target {
            let Some(block) = &spec.build else {
                continue;
            };
            if !target_key_matches(key, ctx)? {
                inactive.extend(block.sources.iter().cloned());
                continue;
            }
            if build.sources.is_empty() && !block.sources.is_empty() {
                build.sources.push("src".to_string());
            }
            build.sources.extend(block.sources.iter().cloned());
            build.exclude.extend(block.exclude.iter().cloned());
            build
                .include_dirs
                .extend(block.include_dirs.iter().cloned());
            build.extra_flags.extend(block.extra_flags.iter().cloned());
            build.assembly.extend(block.assembly.iter().cloned());
            build.system_libs.extend(block.system_libs.iter().cloned());
            build.frameworks.extend(block.frameworks.iter().cloned());
            build
                .public_defines
                .extend(block.public_defines.iter().cloned());
            build
                .public_flags
                .extend(block.public_flags.iter().cloned());
        }
        inactive.retain(|dir| !build.sources.contains(dir));
        build.inactive_sources = inactive;
        Ok(build)
    }

    /// The `[build]` settings outside a build (`cmod status`, `cmod graph`,
    /// the LSP): [`Manifest::effective_build`] in
    /// [`Manifest::default_cfg_context`].
    pub fn default_build(&self) -> Result<Build, CmodError> {
        self.effective_build(&self.default_cfg_context())
    }

    /// The `[build]` settings of every context at once, for commands that
    /// must see every platform's files (`cmod tidy`, `fmt`, `lint`,
    /// `check`): the base `[build]` with the `sources`, `include_dirs` and
    /// `extra_flags` of every `[target.*.build]` block appended, matching or
    /// not, in key order. When `[build]` names no `sources` and a block
    /// adds some, `src` is kept first, as [`Manifest::effective_build`]
    /// does. Only the base `exclude` is kept: a block's excludes apply to
    /// the files of that block's own directories (see
    /// [`Manifest::target_source_scans`]).
    pub fn all_contexts_build(&self) -> Build {
        let mut build = self.build.clone().unwrap_or_default();
        for block in self.target.values().filter_map(|spec| spec.build.as_ref()) {
            if build.sources.is_empty() && !block.sources.is_empty() {
                build.sources.push("src".to_string());
            }
            for dir in &block.sources {
                if !build.sources.contains(dir) {
                    build.sources.push(dir.clone());
                }
            }
            build
                .include_dirs
                .extend(block.include_dirs.iter().cloned());
            build.extra_flags.extend(block.extra_flags.iter().cloned());
        }
        build.inactive_sources = Vec::new();
        build
    }

    /// Every `assembly` pattern of the manifest, whether or not its block
    /// matches a given build, with where it is set (`[build]` or
    /// `[target.'<key>'.build]`), base first, then the blocks in key order
    /// (ADR 0005: a pattern must match a file in every context).
    pub fn assembly_patterns(&self) -> Vec<(String, String)> {
        let base = self.build.iter().flat_map(|b| {
            b.assembly
                .iter()
                .map(|p| ("[build]".to_string(), p.clone()))
        });
        let blocks = self.target.iter().flat_map(|(key, spec)| {
            spec.build.iter().flat_map(move |b| {
                b.assembly
                    .iter()
                    .map(move |p| (format!("[target.'{}'.build]", key), p.clone()))
            })
        });
        base.chain(blocks).collect()
    }

    /// The source directories that only `[target.*.build]` blocks name
    /// (not the base `[build] sources`, nor `src` when that is the
    /// default), each with the exclude patterns its files are scanned with
    /// when every context is read at once: the base `exclude` and those of
    /// the blocks naming that directory, block by block. A directory named
    /// by two blocks appears once per block.
    pub fn target_source_scans(&self) -> Vec<(String, Vec<String>)> {
        let base = self.build.clone().unwrap_or_default();
        let base_dirs: Vec<String> = if base.sources.is_empty() {
            vec!["src".to_string()]
        } else {
            base.sources.clone()
        };
        let mut scans = Vec::new();
        for block in self.target.values().filter_map(|spec| spec.build.as_ref()) {
            for dir in &block.sources {
                if base_dirs.contains(dir) {
                    continue;
                }
                let exclude = base.exclude.iter().chain(&block.exclude).cloned().collect();
                scans.push((dir.clone(), exclude));
            }
        }
        scans
    }

    /// The context for reading this manifest outside a build: the host
    /// triple, the debug profile, the configured compiler (clang when none
    /// is) and the default features.
    pub fn default_cfg_context(&self) -> CfgContext {
        let compiler = self
            .toolchain
            .as_ref()
            .and_then(|tc| tc.compiler.clone())
            .unwrap_or(Compiler::Clang);
        CfgContext::new(
            &crate::types::ToolchainSpec::host_target(),
            crate::types::Profile::Debug,
            compiler,
            self.activated_features(&[], true),
        )
    }

    /// The features active when `requested` are enabled, plus `default`
    /// when `default_features` is set: every feature they enable through
    /// `[features]`, transitively. `dep:` and `dep/feature` entries enable
    /// dependencies and their features, not features of this package, and
    /// are left out.
    pub fn activated_features(
        &self,
        requested: &[String],
        default_features: bool,
    ) -> std::collections::BTreeSet<String> {
        let mut todo: Vec<String> = requested.to_vec();
        if default_features && self.features.contains_key("default") {
            todo.push("default".to_string());
        }
        let mut active = std::collections::BTreeSet::new();
        while let Some(feature) = todo.pop() {
            if feature.starts_with("dep:") || feature.contains('/') {
                continue;
            }
            if let Some(enables) = self.features.get(&feature) {
                if !active.contains(&feature) {
                    todo.extend(enables.iter().cloned());
                }
            }
            active.insert(feature);
        }
        active
    }

    /// Serialize manifest back to TOML.
    pub fn to_toml_string(&self) -> Result<String, CmodError> {
        toml::to_string_pretty(self).map_err(|e| CmodError::InvalidManifest {
            reason: e.to_string(),
        })
    }

    /// Write manifest to a file.
    ///
    /// This writes the whole manifest anew: to change part of a manifest
    /// someone wrote, use [`Manifest::save_dependencies`] or
    /// [`edit_toml_file`], which keep the rest as written.
    pub fn save(&self, path: &Path) -> Result<(), CmodError> {
        let content = self.to_toml_string()?;
        std::fs::write(path, content)?;
        Ok(())
    }

    /// Write this manifest's `[dependencies]` to the manifest at `path`,
    /// leaving the rest of the file as written (see
    /// [`sync_dependency_table`]).
    pub fn save_dependencies(&self, path: &Path) -> Result<(), CmodError> {
        edit_toml_file(path, |doc| {
            sync_dependency_table(doc, &["dependencies"], &self.dependencies)
        })
    }

    /// [`Manifest::save_dependencies`] for `[dev-dependencies]`.
    pub fn save_dev_dependencies(&self, path: &Path) -> Result<(), CmodError> {
        edit_toml_file(path, |doc| {
            sync_dependency_table(doc, &["dev-dependencies"], &self.dev_dependencies)
        })
    }

    /// Find the manifest file by searching upward from the given directory.
    pub fn find(start_dir: &Path) -> Option<PathBuf> {
        let mut dir = start_dir.to_path_buf();
        loop {
            let candidate = dir.join("cmod.toml");
            if candidate.exists() {
                return Some(candidate);
            }
            if !dir.pop() {
                return None;
            }
        }
    }

    /// Check if this manifest defines a workspace.
    pub fn is_workspace(&self) -> bool {
        self.workspace.is_some()
    }

    /// Validate the manifest for common issues.
    pub fn validate(&self) -> Result<(), CmodError> {
        // Package name must be non-empty
        if self.package.name.is_empty() {
            return Err(CmodError::InvalidManifest {
                reason: "package.name must not be empty".to_string(),
            });
        }

        // Package name must be a valid identifier
        if !self
            .package
            .name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            return Err(CmodError::InvalidManifest {
                reason: format!(
                    "package.name '{}' contains invalid characters (only alphanumeric, _, -)",
                    self.package.name
                ),
            });
        }

        // Version must parse as semver
        if semver::Version::parse(&self.package.version).is_err() {
            return Err(CmodError::InvalidManifest {
                reason: format!(
                    "package.version '{}' is not valid semver",
                    self.package.version
                ),
            });
        }

        // Module name, if specified, should match reverse-domain format
        if let Some(ref module) = self.module {
            if module.name.is_empty() {
                return Err(CmodError::InvalidManifest {
                    reason: "module.name must not be empty".to_string(),
                });
            }
        }

        // Check for duplicate dependency keys
        for (name, dep) in self.dependencies.iter().chain(&self.build_dependencies) {
            if let Dependency::Detailed(d) = dep {
                // A dep can't be both git and path
                if d.git.is_some() && d.path.is_some() {
                    return Err(CmodError::InvalidManifest {
                        reason: format!("dependency '{}' specifies both `git` and `path`", name),
                    });
                }
            }
        }

        // Security policy must be valid if specified
        if let Some(ref sec) = self.security {
            if let Some(ref policy) = sec.signature_policy {
                if !["none", "warn", "require"].contains(&policy.as_str()) {
                    return Err(CmodError::InvalidManifest {
                        reason: format!(
                            "security.signature_policy '{}' must be 'none', 'warn', or 'require'",
                            policy
                        ),
                    });
                }
            }
        }

        Ok(())
    }

    /// Every dependency the manifest can name: `[dependencies]` and every
    /// `[target.*.dependencies]` block, whatever they match.
    ///
    /// This is what the resolver locks (Cargo's rule), so `cmod.lock` does
    /// not depend on `--target` or the host. A name declared more than once
    /// names the same package each time (loading rejects anything else, see
    /// [`Manifest::check_target_keys`]); its declarations' features add up.
    pub fn all_dependencies(&self) -> BTreeMap<String, Dependency> {
        let mut deps = self.dependencies.clone();
        for spec in self.target.values() {
            for (name, dep) in &spec.dependencies {
                merge_declaration(&mut deps, name, dep);
            }
        }
        deps
    }

    /// The dependencies a build in `ctx` uses: `[dependencies]` and the
    /// `[target.*.dependencies]` blocks whose key matches `ctx`.
    ///
    /// Dependency blocks may only use platform keys (see
    /// [`Manifest::check_target_keys`]), so [`CfgContext::platform`] of the
    /// build's triple is enough. A key that cannot be evaluated does not
    /// match. As in [`Manifest::all_dependencies`], the features of a name's
    /// matching declarations add up.
    pub fn dependencies_for(&self, ctx: &CfgContext) -> BTreeMap<String, Dependency> {
        let mut deps = self.dependencies.clone();
        for (key, spec) in &self.target {
            if spec.dependencies.is_empty() {
                continue;
            }
            let matches = TargetSelector::parse(key)
                .and_then(|sel| sel.eval(ctx))
                .unwrap_or(false);
            if !matches {
                continue;
            }
            for (name, dep) in &spec.dependencies {
                merge_declaration(&mut deps, name, dep);
            }
        }
        deps
    }

    /// Whether any `[target.*]` block declares dependencies.
    pub fn has_target_dependencies(&self) -> bool {
        self.target.values().any(|s| !s.dependencies.is_empty())
    }

    /// The dependencies a build for `target_triple` uses: shorthand for
    /// [`Manifest::dependencies_for`] in [`CfgContext::platform`].
    pub fn effective_dependencies(&self, target_triple: &str) -> BTreeMap<String, Dependency> {
        self.dependencies_for(&CfgContext::platform(target_triple))
    }

    /// Resolve a dependency key to a Git URL.
    ///
    /// For simple deps where the key is a Git path like `github.com/fmtlib/fmt`,
    /// construct the full https URL. For detailed deps with an explicit `git` field,
    /// use that directly.
    pub fn resolve_dep_url(key: &str, dep: &Dependency) -> String {
        // Keys are canonically bare (`github.com/owner/repo`), but tolerate
        // hand-edited manifests that already carry a scheme.
        let to_url = |key: &str| {
            if key.contains("://") {
                key.to_string()
            } else {
                format!("https://{}", key)
            }
        };
        match dep {
            Dependency::Simple(_) => to_url(key),
            Dependency::Detailed(d) => {
                if let Some(git) = &d.git {
                    git.clone()
                } else {
                    to_url(key)
                }
            }
        }
    }
}

/// What makes two declarations of a dependency name the same package, the
/// same way: everything but `features`. `"^1"` and `{ version = "^1" }` are
/// the same.
#[derive(PartialEq)]
struct DeclarationIdentity<'a> {
    version: Option<&'a str>,
    git: Option<&'a str>,
    path: Option<&'a Path>,
    branch: Option<&'a str>,
    tag: Option<&'a str>,
    rev: Option<&'a str>,
    optional: bool,
    default_features: bool,
    workspace: bool,
}

fn declaration_identity(dep: &Dependency) -> DeclarationIdentity<'_> {
    match dep {
        Dependency::Simple(v) => DeclarationIdentity {
            version: Some(v),
            git: None,
            path: None,
            branch: None,
            tag: None,
            rev: None,
            optional: false,
            default_features: true,
            workspace: false,
        },
        Dependency::Detailed(d) => DeclarationIdentity {
            version: d.version.as_deref(),
            git: d.git.as_deref(),
            path: d.path.as_deref(),
            branch: d.branch.as_deref(),
            tag: d.tag.as_deref(),
            rev: d.rev.as_deref(),
            optional: d.optional,
            default_features: d.default_features,
            workspace: d.workspace,
        },
    }
}

/// Whether two declarations of `name` name the same package: the same path,
/// or the same repository ([`crate::types::normalize_repo_url`]). Version
/// requirements and pins are left to the resolver, which checks every
/// declaration accepts the commit it chose.
fn same_package(name: &str, a: &Dependency, b: &Dependency) -> bool {
    match (a.path(), b.path()) {
        (Some(a), Some(b)) => {
            normalize_relative(&a.to_string_lossy().replace('\\', "/"))
                == normalize_relative(&b.to_string_lossy().replace('\\', "/"))
        }
        (None, None) => {
            let url = |dep| {
                let url = Manifest::resolve_dep_url(name, dep);
                crate::types::normalize_repo_url(&url).unwrap_or(url)
            };
            url(a) == url(b)
        }
        _ => false,
    }
}

/// Add `dep`, a declaration of `name`, to `deps`. A name already there is the
/// same package ([`Manifest::check_target_keys`]), so only `dep`'s features
/// are added to it.
fn merge_declaration(deps: &mut BTreeMap<String, Dependency>, name: &str, dep: &Dependency) {
    let Some(existing) = deps.get_mut(name) else {
        deps.insert(name.to_string(), dep.clone());
        return;
    };
    let Dependency::Detailed(extra) = dep else {
        return;
    };
    if extra.features.is_empty() {
        return;
    }
    if let Dependency::Simple(version) = existing {
        *existing = Dependency::Detailed(DetailedDependency {
            version: Some(version.clone()),
            git: None,
            branch: None,
            rev: None,
            tag: None,
            path: None,
            features: Vec::new(),
            optional: false,
            default_features: true,
            workspace: false,
        });
    }
    if let Dependency::Detailed(d) = existing {
        for f in &extra.features {
            if !d.features.contains(f) {
                d.features.push(f.clone());
            }
        }
    }
}

/// Whether the `[target.*]` key `key` matches `ctx`. A key that does not
/// parse (which loading already rejects) or that `ctx` cannot decide is an
/// error naming the block.
fn target_key_matches(key: &str, ctx: &CfgContext) -> Result<bool, CmodError> {
    TargetSelector::parse(key)
        .and_then(|sel| sel.eval(ctx))
        .map_err(|e| CmodError::InvalidManifest {
            reason: format!("[target.'{}']: {}", key, e),
        })
}

/// Evaluate a `[target.*]` key against a target triple alone.
///
/// The key is a `cfg(...)` expression or a literal triple, as parsed by
/// [`TargetSelector`], and is evaluated in [`CfgContext::platform`]. Anything
/// that cannot be decided from the triple is `false`: a key that does not
/// parse (which [`Manifest::from_str`] already rejects) and a key that uses
/// `profile`, `compiler` or `feature`. Use [`TargetSelector::eval`] to tell
/// those cases apart.
pub fn eval_cfg(expr: &str, target_triple: &str) -> bool {
    let ctx = CfgContext::platform(target_triple);
    TargetSelector::parse(expr)
        .and_then(|sel| sel.eval(&ctx))
        .unwrap_or(false)
}

/// Create a minimal default manifest for `cmod init`.
pub fn default_manifest(name: &str) -> Manifest {
    Manifest {
        package: Package {
            name: name.to_string(),
            version: "0.1.0".to_string(),
            edition: Some("2023".to_string()),
            description: None,
            authors: vec![],
            license: None,
            repository: None,
            homepage: None,
        },
        module: Some(Module {
            name: format!("local.{}", name.replace('-', "_")),
            root: PathBuf::from("src/lib.cppm"),
        }),
        dependencies: BTreeMap::new(),
        dev_dependencies: BTreeMap::new(),
        build_dependencies: BTreeMap::new(),
        features: BTreeMap::new(),
        compat: Some(Compat {
            cpp: Some(">=20".to_string()),
            llvm: None,
            abi: None,
            platforms: vec![],
        }),
        toolchain: Some(Toolchain {
            compiler: Some(Compiler::Clang),
            version: None,
            cxx_standard: Some("20".to_string()),
            stdlib: None,
            target: None,
            sysroot: None,
        }),
        build: Some(Build {
            build_type: Some(BuildType::Binary),
            // No `optimization`: it would override the profile, so a
            // `--release` build would compile as a debug one (#246).
            lto: Some(false),
            parallel: Some(true),
            incremental: Some(true),
            ..Build::default()
        }),
        test: None,
        format: None,
        lint: None,
        workspace: None,
        cache: None,
        metadata: None,
        security: None,
        publish: None,
        hooks: None,
        ide: None,
        plugins: None,
        abi: None,
        target: BTreeMap::new(),
        configure: Default::default(),
        generate: Vec::new(),
    }
}

/// Create a workspace manifest for `cmod init --workspace`.
pub fn default_workspace_manifest(name: &str) -> Manifest {
    Manifest {
        package: Package {
            name: name.to_string(),
            version: "0.1.0".to_string(),
            edition: Some("2023".to_string()),
            description: None,
            authors: vec![],
            license: None,
            repository: None,
            homepage: None,
        },
        module: None,
        dependencies: BTreeMap::new(),
        dev_dependencies: BTreeMap::new(),
        build_dependencies: BTreeMap::new(),
        features: BTreeMap::new(),
        compat: None,
        toolchain: None,
        build: None,
        test: None,
        format: None,
        lint: None,
        workspace: Some(Workspace {
            name: Some(name.to_string()),
            version: None,
            members: vec![],
            exclude: vec![],
            dependencies: BTreeMap::new(),
            resolver: None,
            patch: BTreeMap::new(),
        }),
        cache: None,
        metadata: None,
        security: None,
        publish: None,
        hooks: None,
        ide: None,
        plugins: None,
        abi: None,
        target: BTreeMap::new(),
        configure: Default::default(),
        generate: Vec::new(),
    }
}

/// Make the string array `key` of `table` hold `list`: entries no longer
/// listed are dropped and new ones appended, so those kept keep their
/// place and comments. An absent array is only created to hold entries.
pub fn sync_string_array(table: &mut dyn toml_edit::TableLike, key: &str, list: &[String]) {
    match table.get_mut(key).and_then(|item| item.as_array_mut()) {
        Some(array) => {
            let mut i = 0;
            while i < array.len() {
                let listed = array
                    .get(i)
                    .and_then(|v| v.as_str())
                    .is_some_and(|entry| list.iter().any(|l| l == entry));
                if listed {
                    i += 1;
                } else {
                    remove_entry(array, i);
                }
            }
            for entry in list {
                if !array.iter().any(|v| v.as_str() == Some(entry)) {
                    push_entry(array, entry);
                }
            }
        }
        None if list.is_empty() => {}
        None => {
            let array: toml_edit::Array = list.iter().map(String::as_str).collect();
            table.insert(key, toml_edit::value(array));
        }
    }
}

/// The text before a value in an array: the rest of the line of the
/// entry before it (its comment), then the lines leading to this one.
fn value_prefix(value: &toml_edit::Value) -> String {
    value
        .decor()
        .prefix()
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string()
}

/// `text` split at its first line break: the end of a line, and the lines
/// after it (`""` when there is none).
fn split_line_end(text: &str) -> (&str, &str) {
    match text.find('\n') {
        Some(at) => text.split_at(at),
        None => (text, ""),
    }
}

/// Give what follows the last entry of `array` (without a trailing comma,
/// the last value holds it) to the array, which prints the same.
fn take_last_suffix(array: &mut toml_edit::Array) {
    if array.trailing_comma() || array.is_empty() {
        return;
    }
    let last = array.len() - 1;
    if let Some(value) = array.get_mut(last) {
        let suffix = value
            .decor()
            .suffix()
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        value.decor_mut().set_suffix("");
        let trailing = array.trailing().as_str().unwrap_or("").to_string();
        array.set_trailing(suffix + &trailing);
    }
}

/// Append `entry` to `array`; in an array written one entry per line, on
/// a line of its own, indented as the first, after any comment ending the
/// last.
fn push_entry(array: &mut toml_edit::Array, entry: &str) {
    if !array.iter().any(|v| value_prefix(v).contains('\n')) {
        array.push(entry);
        return;
    }
    let indent = array
        .get(0)
        .map(value_prefix)
        .and_then(|p| p.rsplit_once('\n').map(|(_, indent)| indent.to_string()))
        .unwrap_or_default();
    take_last_suffix(array);
    let trailing = array.trailing().as_str().unwrap_or("").to_string();
    let (before, after) = trailing
        .rsplit_once('\n')
        .unwrap_or((trailing.as_str(), ""));
    let mut value = toml_edit::Value::from(entry);
    value
        .decor_mut()
        .set_prefix(format!("{}\n{}", before, indent));
    let after = format!("\n{}", after);
    array.push_formatted(value);
    array.set_trailing_comma(true);
    array.set_trailing(after);
}

/// Remove entry `index` of `array` with its line: the comment ending its
/// line and those above it go, the comment ending the line before stays.
fn remove_entry(array: &mut toml_edit::Array, index: usize) {
    take_last_suffix(array);
    let Some(removed) = array.get(index).map(value_prefix) else {
        return;
    };
    // The end of the line before it, kept; on one line, the space before it.
    let (kept, _) = split_line_end(&removed);
    let kept = kept.to_string();
    let multiline = removed.contains('\n');
    if index + 1 < array.len() {
        if let Some(next) = array.get_mut(index + 1) {
            let prefix = value_prefix(next);
            let (_, lines) = split_line_end(&prefix);
            let lines = lines.to_string();
            next.decor_mut().set_prefix(kept + &lines);
        }
    } else if multiline {
        let trailing = array.trailing().as_str().unwrap_or("").to_string();
        let (_, lines) = split_line_end(&trailing);
        let lines = lines.to_string();
        array.set_trailing(kept + &lines);
    }
    array.remove(index);
}

/// Edit the TOML file at `path` in place: parse it, let `edit` change the
/// document, and write it back with everything `edit` left alone as it
/// was. Lines end as most of the file's did; the file is replaced at once,
/// so it is never left half written.
pub fn edit_toml_file(
    path: &Path,
    edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), CmodError>,
) -> Result<(), CmodError> {
    let text = std::fs::read_to_string(path)?;
    let mut doc: toml_edit::DocumentMut =
        text.parse()
            .map_err(|e: toml_edit::TomlError| CmodError::InvalidManifest {
                reason: format!("{}: {}", path.display(), e),
            })?;
    edit(&mut doc).map_err(|e| match e {
        CmodError::InvalidManifest { reason } => CmodError::InvalidManifest {
            reason: format!("{}: {}", path.display(), reason),
        },
        e => e,
    })?;
    // toml_edit writes `\n`.
    let mut out = doc.to_string();
    let crlf = text.matches("\r\n").count();
    if crlf * 2 > text.matches('\n').count() {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".cmod-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Make the dependency table at `table_path` of `doc` (`["dependencies"]`)
/// hold `deps`, leaving the rest of the document as written:
///
/// - a dependency no longer listed is removed with its line and the
///   comments right above it; comments above a blank line before it stay,
///   with the line after it;
/// - a changed dependency is rewritten in place, keeping its comments,
///   and a table (`[dependencies.fmt]`) stays a table;
/// - a new one is written as a version string, or an inline table of the
///   fields that differ from their defaults;
/// - an unchanged one is not touched.
///
/// The table is only created to hold dependencies.
pub fn sync_dependency_table(
    doc: &mut toml_edit::DocumentMut,
    table_path: &[&str],
    deps: &BTreeMap<String, Dependency>,
) -> Result<(), CmodError> {
    let not_a_table = || CmodError::InvalidManifest {
        reason: format!("[{}] is not a table", table_path.join(".")),
    };
    let mut item = doc.as_item_mut();
    for (depth, key) in table_path.iter().enumerate() {
        let table = item.as_table_like_mut().ok_or_else(not_a_table)?;
        if table.get(key).is_none() {
            if deps.is_empty() {
                return Ok(());
            }
            let mut new = toml_edit::Table::new();
            new.set_implicit(depth + 1 < table_path.len());
            table.insert(key, toml_edit::Item::Table(new));
        }
        item = table.get_mut(key).ok_or_else(not_a_table)?;
    }
    let table = item.as_table_like_mut().ok_or_else(not_a_table)?;

    let gone: Vec<String> = table
        .iter()
        .map(|(key, _)| key.to_string())
        .filter(|key| !deps.contains_key(key))
        .collect();
    for key in gone {
        remove_dependency_entry(table, &key);
    }
    for (key, dep) in deps {
        let value = dependency_value(dep)?;
        match table.get_mut(key) {
            Some(item) if parse_dependency_item(item).as_ref() == Some(dep) => {}
            Some(item) => replace_dependency_item(item, value),
            None => {
                table.insert(key, toml_edit::Item::Value(value));
            }
        }
    }
    Ok(())
}

/// The dependency `item` declares, if it declares one.
fn parse_dependency_item(item: &toml_edit::Item) -> Option<Dependency> {
    #[derive(Deserialize)]
    struct Entry {
        d: Dependency,
    }
    let mut value = item.clone().into_value().ok()?;
    value.decor_mut().clear();
    if let toml_edit::Value::InlineTable(table) = &mut value {
        table.fmt();
    }
    toml::from_str::<Entry>(&format!("d = {}", value))
        .ok()
        .map(|e| e.d)
}

/// Make `item` declare what `value` does, keeping its comments: a table
/// (`[dependencies.fmt]`) keeps its form and the fields that stay, with
/// theirs; a value (inline tables hold no comments) keeps the comment
/// after it.
fn replace_dependency_item(item: &mut toml_edit::Item, value: toml_edit::Value) {
    if let (Some(table), toml_edit::Value::InlineTable(fields)) = (item.as_table_mut(), &value) {
        let gone: Vec<String> = table
            .iter()
            .map(|(key, _)| key.to_string())
            .filter(|key| !fields.contains_key(key))
            .collect();
        for key in gone {
            table.remove(&key);
        }
        for (key, field) in fields.iter() {
            let mut field = field.clone();
            match table.get_mut(key).and_then(|i| i.as_value_mut()) {
                Some(old) => {
                    *field.decor_mut() = old.decor().clone();
                    *old = field;
                }
                None => {
                    field.decor_mut().clear();
                    table.insert(key, toml_edit::Item::Value(field));
                }
            }
        }
        return;
    }
    let mut value = value;
    if let Some(old) = item.as_value() {
        *value.decor_mut() = old.decor().clone();
    }
    *item = toml_edit::Item::Value(value);
}

/// Remove dependency `key` of `table` with its line and the comments right
/// above it. What is above a blank line before it is about the lines that
/// follow, so it moves to the next entry.
fn remove_dependency_entry(table: &mut dyn toml_edit::TableLike, key: &str) {
    let prefix = table
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let lines: Vec<&str> = prefix.split_inclusive('\n').collect();
    let section: String = match lines
        .iter()
        .rposition(|l| l.trim().is_empty() && l.ends_with('\n'))
    {
        Some(blank) => lines[..=blank].concat(),
        None => String::new(),
    };
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    let next = keys
        .iter()
        .position(|k| k == key)
        .and_then(|at| keys.get(at + 1))
        .cloned();
    table.remove(key);
    if section.is_empty() {
        return;
    }
    if let Some(mut next_key) = next.as_deref().and_then(|n| table.key_mut(n)) {
        let old = next_key
            .leaf_decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .to_string();
        next_key.leaf_decor_mut().set_prefix(section + &old);
    }
}

/// `dep` as it is written in `[dependencies]`: a version string, or an
/// inline table of the fields that differ from their defaults.
fn dependency_value(dep: &Dependency) -> Result<toml_edit::Value, CmodError> {
    let detailed = match dep {
        Dependency::Simple(version) => return Ok(version.as_str().into()),
        Dependency::Detailed(detailed) => detailed,
    };
    let mut table = toml_edit::InlineTable::new();
    let strings = [
        ("version", detailed.version.as_deref()),
        ("git", detailed.git.as_deref()),
        ("branch", detailed.branch.as_deref()),
        ("rev", detailed.rev.as_deref()),
        ("tag", detailed.tag.as_deref()),
    ];
    for (key, value) in strings {
        if let Some(value) = value {
            table.insert(key, value.into());
        }
    }
    if let Some(path) = &detailed.path {
        let path = path.to_str().ok_or_else(|| CmodError::InvalidManifest {
            reason: format!("dependency path {} is not UTF-8", path.display()),
        })?;
        table.insert("path", path.into());
    }
    if !detailed.features.is_empty() {
        let features: toml_edit::Array = detailed.features.iter().map(String::as_str).collect();
        table.insert("features", features.into());
    }
    if detailed.optional {
        table.insert("optional", true.into());
    }
    if !detailed.default_features {
        table.insert("default_features", false.into());
    }
    if detailed.workspace {
        table.insert("workspace", true.into());
    }
    table.fmt();
    Ok(table.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_entry_follows_the_array_layout() {
        let cases = [
            ("a = [\"x\"]", "a = [\"x\", \"y\"]"),
            ("a = []", "a = [\"y\"]"),
            ("a = [\n  \"x\"\n]", "a = [\n  \"x\",\n  \"y\",\n]"),
            (
                "a = [\n  \"x\", # x\n  # end\n]",
                "a = [\n  \"x\", # x\n  # end\n  \"y\",\n]",
            ),
        ];
        for (before, after) in cases {
            let mut doc: toml_edit::DocumentMut = before.parse().unwrap();
            push_entry(doc["a"].as_array_mut().unwrap(), "y");
            assert_eq!(doc.to_string().trim_end(), after, "from {:?}", before);
        }
    }

    #[test]
    fn test_remove_entry_takes_its_line_and_comment() {
        let cases = [
            ("a = [\"x\", \"y\"]", 0, "a = [\"y\"]"),
            ("a = [\"x\", \"y\"]", 1, "a = [\"x\"]"),
            ("a = [\"x\", \"y\", \"z\"]", 1, "a = [\"x\", \"z\"]"),
            (
                "a = [\n  \"x\", # X\n  \"y\", # Y\n  \"z\", # Z\n]",
                1,
                "a = [\n  \"x\", # X\n  \"z\", # Z\n]",
            ),
            (
                "a = [\n  \"x\", # X\n  \"y\", # Y\n]",
                0,
                "a = [\n  \"y\", # Y\n]",
            ),
            (
                "a = [\n  \"x\", # X\n  # about y\n  \"y\", # Y\n]",
                1,
                "a = [\n  \"x\", # X\n]",
            ),
            ("a = [\n  \"x\",\n  \"y\"\n]", 1, "a = [\n  \"x\"\n]"),
        ];
        for (before, index, after) in cases {
            let mut doc: toml_edit::DocumentMut = before.parse().unwrap();
            remove_entry(doc["a"].as_array_mut().unwrap(), index);
            assert_eq!(doc.to_string().trim_end(), after, "from {:?}", before);
        }
    }

    #[test]
    fn test_save_dependencies_keeps_the_manifest_as_written() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("cmod.toml");
        let written = "# My package.\n[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n\
                       [dependencies]\n# Formatting.\n\"github.com/fmtlib/fmt\" = \"^10\" # pinned\n\
                       old = { path = \"../old\" }\n\n[build]\ntype = \"binary\"\n";
        std::fs::write(&path, written).unwrap();

        let mut manifest = Manifest::load(&path).unwrap();
        manifest.dependencies.remove("old");
        manifest.dependencies.insert(
            "util".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: None,
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("../util")),
                features: vec!["fast".to_string()],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );
        manifest.save_dependencies(&path).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# My package.\n[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\n# Formatting.\n\"github.com/fmtlib/fmt\" = \"^10\" # pinned\n\
             util = { path = \"../util\", features = [\"fast\"] }\n\n[build]\ntype = \"binary\"\n"
        );
        let reloaded = Manifest::load(&path).unwrap();
        assert_eq!(reloaded.dependencies.len(), 2);
        assert!(reloaded.dependencies["util"].is_path());

        // A changed dependency is rewritten; the manifest gains no table.
        let mut manifest = reloaded;
        manifest.dependencies.insert(
            "github.com/fmtlib/fmt".to_string(),
            Dependency::Simple("^11".to_string()),
        );
        manifest.save_dependencies(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("\"github.com/fmtlib/fmt\" = \"^11\""),
            "{}",
            text
        );
        assert!(!text.contains("[features]"), "{}", text);
    }

    /// `deps` synced into the `[dependencies]` of `before`.
    fn synced(before: &str, deps: &[(&str, Dependency)]) -> String {
        let mut doc: toml_edit::DocumentMut = before.parse().unwrap();
        let deps: BTreeMap<String, Dependency> = deps
            .iter()
            .map(|(k, d)| (k.to_string(), d.clone()))
            .collect();
        sync_dependency_table(&mut doc, &["dependencies"], &deps).unwrap();
        doc.to_string()
    }

    fn simple(version: &str) -> Dependency {
        Dependency::Simple(version.to_string())
    }

    #[test]
    fn test_a_changed_dependency_keeps_its_comments() {
        assert_eq!(
            synced(
                "[dependencies]\n# Formatting lib\nfmt = \"^10\" # pinned for ABI\n",
                &[("fmt", simple("^11"))]
            ),
            "[dependencies]\n# Formatting lib\nfmt = \"^11\" # pinned for ABI\n"
        );
        // A table stays one, with the fields that stay.
        let detailed = Dependency::Detailed(DetailedDependency {
            version: Some("^11".to_string()),
            git: Some("https://example.com/fmt".to_string()),
            branch: None,
            rev: None,
            tag: None,
            path: None,
            features: vec![],
            optional: false,
            default_features: true,
            workspace: false,
        });
        assert_eq!(
            synced(
                "[dependencies.fmt]\n# Where from.\ngit = \"https://example.com/fmt\"\nversion = \"^10\" # was\noptional = true\n",
                &[("fmt", detailed)]
            ),
            "[dependencies.fmt]\n# Where from.\ngit = \"https://example.com/fmt\"\nversion = \"^11\" # was\n"
        );
    }

    #[test]
    fn test_a_removed_dependency_leaves_the_section_comment() {
        let before = "[dependencies]\n# Runtime dependencies, keep sorted\n\n# The formatter.\n\
                      fmt = \"^10\"\nb = \"^2\"\n";
        assert_eq!(
            synced(before, &[("b", simple("^2"))]),
            "[dependencies]\n# Runtime dependencies, keep sorted\n\nb = \"^2\"\n"
        );
        // Without a blank line, the comment is the dependency's.
        assert_eq!(
            synced(
                "[dependencies]\n# The formatter.\nfmt = \"^10\"\nb = \"^2\"\n",
                &[("b", simple("^2"))]
            ),
            "[dependencies]\nb = \"^2\"\n"
        );
        // A table goes with its header.
        assert_eq!(
            synced(
                "[package]\nname = \"p\"\n\n[dependencies.fmt]\nversion = \"^10\"\n\n[dependencies.b]\nversion = \"^2\"\n",
                &[("b", Dependency::Detailed(DetailedDependency {
                    version: Some("^2".to_string()),
                    git: None,
                    branch: None,
                    rev: None,
                    tag: None,
                    path: None,
                    features: vec![],
                    optional: false,
                    default_features: true,
                    workspace: false,
                }))]
            ),
            "[package]\nname = \"p\"\n\n[dependencies.b]\nversion = \"^2\"\n"
        );
    }

    #[test]
    fn test_no_dependencies_add_no_table() {
        let before = "[package]\nname = \"p\"\n";
        assert_eq!(synced(before, &[]), before);
    }

    #[test]
    fn test_edit_toml_file_keeps_the_usual_line_ending() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("cmod.toml");
        // Mostly LF, with one CRLF line: written with LF throughout.
        std::fs::write(&path, "a = 1\nb = 2\r\nc = 3\n").unwrap();
        edit_toml_file(&path, |doc| {
            doc["d"] = toml_edit::value(4);
            Ok(())
        })
        .unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.starts_with("a = 1\n"), "{:?}", out);
        assert!(out.ends_with("d = 4\n"), "{:?}", out);
        assert!(!tmp.path().join("cmod.toml.cmod-tmp").exists());
    }

    #[test]
    fn test_save_dependencies_adds_the_table_when_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("cmod.toml");
        std::fs::write(
            &path,
            "[package]\r\nname = \"p\"\r\nversion = \"0.1.0\"\r\n",
        )
        .unwrap();
        let mut manifest = Manifest::load(&path).unwrap();
        manifest
            .dependencies
            .insert("a".to_string(), Dependency::Simple("^1".to_string()));
        manifest.save_dependencies(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[package]\r\nname = \"p\"\r\nversion = \"0.1.0\"\r\n\r\n[dependencies]\r\na = \"^1\"\r\n"
        );
    }

    #[test]
    fn test_parse_minimal_manifest() {
        let toml_str = r#"
[package]
name = "my_math"
version = "1.0.0"

[module]
name = "github.user.my_math"
root = "src/lib.cppm"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        assert_eq!(manifest.package.name, "my_math");
        assert_eq!(manifest.package.version, "1.0.0");
        assert_eq!(
            manifest.module.as_ref().unwrap().name,
            "github.user.my_math"
        );
    }

    #[test]
    fn test_parse_full_manifest() {
        let toml_str = r#"
[package]
name = "my_math"
version = "1.4.2"
edition = "2023"
description = "Math utilities"
authors = ["Jane Doe <jane@example.com>"]
license = "MIT"

[module]
name = "com.github.user.my_math"
root = "src/lib.cppm"

[dependencies]
"github.com/fmtlib/fmt" = "^10.2"
"github.com/acme/math" = { version = ">=1.0.0", features = ["simd"] }
local_utils = { path = "./utils", version = "0.1.0" }

[dev-dependencies]
"github.com/catchorg/Catch2" = "^3.4"

[toolchain]
compiler = "clang"
version = "18.1.0"
cxx_standard = "23"

[build]
type = "binary"
optimization = "release"
lto = true
parallel = true
incremental = true
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        assert_eq!(manifest.dependencies.len(), 3);
        assert_eq!(manifest.dev_dependencies.len(), 1);
        assert!(manifest.toolchain.is_some());
    }

    #[test]
    fn test_parse_workspace_manifest() {
        let toml_str = r#"
[package]
name = "engine"
version = "0.1.0"

[workspace]
name = "github.com/acme/engine"
members = ["core", "math", "render"]
exclude = ["experimental/*"]

[workspace.dependencies]
"github.com/fmtlib/fmt" = "^10.2"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        assert!(manifest.is_workspace());
        let ws = manifest.workspace.unwrap();
        assert_eq!(ws.members.len(), 3);
        assert_eq!(ws.dependencies.len(), 1);
    }

    #[test]
    fn test_resolve_dep_url() {
        let dep = Dependency::Simple("^10.2".to_string());
        assert_eq!(
            Manifest::resolve_dep_url("github.com/fmtlib/fmt", &dep),
            "https://github.com/fmtlib/fmt"
        );

        let dep = Dependency::Detailed(DetailedDependency {
            version: Some("^1.0".to_string()),
            git: Some("https://github.com/acme/math.git".to_string()),
            branch: None,
            rev: None,
            tag: None,
            path: None,
            features: vec![],
            optional: false,
            default_features: true,
            workspace: false,
        });
        assert_eq!(
            Manifest::resolve_dep_url("math", &dep),
            "https://github.com/acme/math.git"
        );
    }

    #[test]
    fn test_default_manifest() {
        let manifest = default_manifest("hello");
        assert_eq!(manifest.package.name, "hello");
        assert_eq!(manifest.package.version, "0.1.0");
        let module = manifest.module.unwrap();
        assert_eq!(module.name, "local.hello");
    }

    #[test]
    fn test_parse_metadata_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[metadata]
category = "math"
keywords = ["linear-algebra", "simd"]
documentation = "https://docs.example.com"

[metadata.links]
homepage = "https://example.com"
issues = "https://example.com/issues"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let meta = manifest.metadata.unwrap();
        assert_eq!(meta.category.as_deref(), Some("math"));
        assert_eq!(meta.keywords, vec!["linear-algebra", "simd"]);
        assert_eq!(meta.links.len(), 2);
        assert_eq!(
            meta.documentation.as_deref(),
            Some("https://docs.example.com")
        );
    }

    #[test]
    fn test_parse_security_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[security]
signing_key = "ABCD1234"
verify_checksums = true
trusted_sources = ["github.com/*", "gitlab.com/myorg/*"]
signature_policy = "require"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let sec = manifest.security.unwrap();
        assert_eq!(sec.signing_key.as_deref(), Some("ABCD1234"));
        assert_eq!(sec.verify_checksums, Some(true));
        assert_eq!(sec.trusted_sources.len(), 2);
        assert_eq!(sec.signature_policy.as_deref(), Some("require"));
    }

    #[test]
    fn test_parse_publish_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[publish]
registry = "https://registry.example.com"
include = ["src/**", "cmod.toml", "LICENSE"]
exclude = ["tests/**", ".git"]
tags = ["v0.1.0", "latest"]
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let pub_config = manifest.publish.unwrap();
        assert_eq!(
            pub_config.registry.as_deref(),
            Some("https://registry.example.com")
        );
        assert_eq!(pub_config.include.len(), 3);
        assert_eq!(pub_config.exclude.len(), 2);
        assert_eq!(pub_config.tags, vec!["v0.1.0", "latest"]);
    }

    #[test]
    fn test_validate_valid_manifest() {
        let manifest = default_manifest("hello");
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn test_validate_empty_name() {
        let mut manifest = default_manifest("hello");
        manifest.package.name = String::new();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn test_validate_invalid_name_chars() {
        let mut manifest = default_manifest("hello");
        manifest.package.name = "my lib!".to_string();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn test_validate_invalid_version() {
        let mut manifest = default_manifest("hello");
        manifest.package.version = "not-semver".to_string();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn test_validate_git_and_path_conflict() {
        let mut manifest = default_manifest("hello");
        manifest.dependencies.insert(
            "dep".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: None,
                git: Some("https://github.com/test/dep".to_string()),
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./dep")),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn test_validate_invalid_security_policy() {
        let mut manifest = default_manifest("hello");
        manifest.security = Some(Security {
            signing_key: None,
            signing_backend: None,
            verify_checksums: None,
            trusted_sources: vec![],
            signature_policy: Some("invalid_policy".to_string()),
            oidc_issuer: None,
            certificate_identity: None,
            build_tools: vec![],
        });
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn test_parse_toolchain_with_sysroot() {
        let toml_str = r#"
[package]
name = "cross-proj"
version = "0.1.0"

[toolchain]
compiler = "clang"
target = "aarch64-unknown-linux-gnu"
sysroot = "/opt/aarch64-sysroot"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let tc = manifest.toolchain.unwrap();
        assert_eq!(tc.target.as_deref(), Some("aarch64-unknown-linux-gnu"));
        assert_eq!(
            tc.sysroot.as_deref(),
            Some(Path::new("/opt/aarch64-sysroot"))
        );
    }

    #[test]
    fn test_parse_build_sources_and_exclude() {
        let toml_str = r#"
[package]
name = "jolt"
version = "0.1.0"

[build]
type = "static-lib"
sources = ["Jolt/", "extra/src/"]
exclude = ["*_test.cc", "test/**"]
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let build = manifest.build.unwrap();
        assert_eq!(build.sources, vec!["Jolt/", "extra/src/"]);
        assert_eq!(build.exclude, vec!["*_test.cc", "test/**"]);
    }

    #[test]
    fn test_parse_build_sources_defaults_empty() {
        let toml_str = r#"
[package]
name = "simple"
version = "0.1.0"

[build]
type = "binary"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let build = manifest.build.unwrap();
        assert!(build.sources.is_empty());
        assert!(build.exclude.is_empty());
    }

    // --- cfg() evaluator tests ---

    #[test]
    fn test_eval_cfg_target_os() {
        assert!(eval_cfg(
            r#"cfg(target_os = "linux")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            r#"cfg(target_os = "linux")"#,
            "x86_64-apple-darwin"
        ));
    }

    #[test]
    fn test_eval_cfg_target_arch() {
        assert!(eval_cfg(
            r#"cfg(target_arch = "x86_64")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            r#"cfg(target_arch = "aarch64")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(eval_cfg(
            r#"cfg(target_arch = "aarch64")"#,
            "aarch64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_eval_cfg_family() {
        assert!(eval_cfg(
            r#"cfg(target_family = "unix")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(eval_cfg(
            r#"cfg(target_family = "unix")"#,
            "arm64-apple-darwin"
        ));
        assert!(eval_cfg(
            r#"cfg(target_family = "windows")"#,
            "x86_64-pc-windows-msvc"
        ));
        assert!(!eval_cfg(
            r#"cfg(target_family = "unix")"#,
            "x86_64-pc-windows-msvc"
        ));
    }

    #[test]
    fn test_eval_cfg_shorthand() {
        assert!(eval_cfg("cfg(unix)", "x86_64-unknown-linux-gnu"));
        assert!(!eval_cfg("cfg(unix)", "x86_64-pc-windows-msvc"));
        assert!(eval_cfg("cfg(windows)", "x86_64-pc-windows-msvc"));
        assert!(!eval_cfg("cfg(windows)", "x86_64-unknown-linux-gnu"));
    }

    #[test]
    fn test_eval_cfg_all() {
        assert!(eval_cfg(
            r#"cfg(all(target_os = "linux", target_arch = "x86_64"))"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            r#"cfg(all(target_os = "linux", target_arch = "aarch64"))"#,
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_eval_cfg_any() {
        assert!(eval_cfg(
            r#"cfg(any(target_os = "linux", target_os = "macos"))"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            r#"cfg(any(target_os = "macos", target_os = "windows"))"#,
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_eval_cfg_not() {
        assert!(eval_cfg(
            r#"cfg(not(target_os = "windows"))"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            r#"cfg(not(target_os = "linux"))"#,
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_eval_cfg_literal_triple() {
        assert!(eval_cfg(
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!eval_cfg(
            "aarch64-unknown-linux-gnu",
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_effective_dependencies() {
        let toml_str = r#"
[package]
name = "mylib"
version = "0.1.0"

[dependencies]
common = "^1.0"

[target.'cfg(target_os = "linux")'.dependencies]
linux-only = "^2.0"

[target.'cfg(windows)'.dependencies]
win-only = "^3.0"
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();

        let linux_deps = manifest.effective_dependencies("x86_64-unknown-linux-gnu");
        assert!(linux_deps.contains_key("common"));
        assert!(linux_deps.contains_key("linux-only"));
        assert!(!linux_deps.contains_key("win-only"));

        let win_deps = manifest.effective_dependencies("x86_64-pc-windows-msvc");
        assert!(win_deps.contains_key("common"));
        assert!(!win_deps.contains_key("linux-only"));
        assert!(win_deps.contains_key("win-only"));
    }

    #[test]
    fn test_eval_cfg_normalises_apple_silicon() {
        // `arm64-apple-darwin` is the default triple on Apple Silicon.
        for triple in ["arm64-apple-darwin", "aarch64-apple-darwin"] {
            assert!(eval_cfg(r#"cfg(target_arch = "aarch64")"#, triple));
            assert!(eval_cfg(r#"cfg(target_os = "macos")"#, triple));
        }
        assert!(eval_cfg(
            r#"cfg(target_os = "macos")"#,
            "x86_64-apple-darwin23.1.0"
        ));
    }

    #[test]
    fn test_eval_cfg_is_false_when_it_cannot_decide() {
        let linux = "x86_64-unknown-linux-gnu";
        assert!(!eval_cfg(r#"cfg(taget_os = "linux")"#, linux));
        assert!(!eval_cfg(r#"cfg(profile = "debug")"#, linux));
        assert!(!eval_cfg(r#"cfg(not(profile = "release"))"#, linux));
        assert!(!eval_cfg(r#"cfg(feature = "simd")"#, linux));
        assert!(!eval_cfg("cfg(unix", linux));
    }

    fn manifest_with(target: &str) -> String {
        format!(
            r#"
[package]
name = "mylib"
version = "0.1.0"

[features]
default = []
simd = []

{}
"#,
            target
        )
    }

    fn load_err(toml_str: &str) -> String {
        match Manifest::from_str(toml_str) {
            Err(CmodError::InvalidManifest { reason }) => reason,
            other => panic!("expected an invalid manifest, got {:?}", other.map(|_| ())),
        }
    }

    /// A dependency name names its directory in `build/deps/`: one that
    /// cannot (`..`, a drive) stops the manifest from loading, in every
    /// dependency table.
    #[test]
    fn test_load_rejects_dependency_names_that_are_not_a_directory() {
        for table in [
            "[dependencies]",
            "[dev-dependencies]",
            "[target.'cfg(unix)'.dependencies]",
        ] {
            for name in ["..", ".", "C:", "a/../b", "", "caf\u{e9}"] {
                let err = load_err(&format!(
                    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{table}\n\
                     \"{name}\" = {{ git = \"https://example.com/x\", version = \"^1\" }}\n"
                ));
                assert!(
                    err.contains(&format!("'{name}'")) && err.contains("dependency name"),
                    "{table} {name}: {err}"
                );
            }
        }
        assert!(Manifest::from_str(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             \"github.com/fmtlib/fmt\" = \"^10\"\n"
        )
        .is_ok());
    }

    #[test]
    fn test_load_rejects_unknown_cfg_key() {
        let msg = load_err(&manifest_with(
            r#"[target.'cfg(target_vendor = "apple")'.dependencies]
dep = "^1.0""#,
        ));
        assert!(
            msg.contains(r#"[target.'cfg(target_vendor = "apple")']"#),
            "{}",
            msg
        );
        assert!(msg.contains("unknown cfg key `target_vendor`"), "{}", msg);
    }

    #[test]
    fn test_load_rejects_typo_in_cfg_key() {
        let msg = load_err(&manifest_with(
            r#"[target.'cfg(taget_os = "linux")'.dependencies]
dep = "^1.0""#,
        ));
        assert!(msg.contains("unknown cfg key `taget_os`"), "{}", msg);
        assert!(msg.contains("did you mean `target_os`"), "{}", msg);
    }

    #[test]
    fn test_load_rejects_unknown_word_and_malformed_key() {
        let msg = load_err(&manifest_with(
            r#"[target.'cfg(linux)'.dependencies]
a = "^1.0"

[target.'cfg(all(unix, windows)'.dependencies]
b = "^1.0""#,
        ));
        // Both problems are reported at once.
        assert!(msg.contains("unknown cfg word `linux`"), "{}", msg);
        assert!(msg.contains("[target.'cfg(all(unix, windows)']"), "{}", msg);
    }

    #[test]
    fn test_load_rejects_undeclared_feature() {
        let msg = load_err(&manifest_with(r#"[target.'cfg(feature = "gpu")']"#));
        assert!(
            msg.contains("feature `gpu` is not declared in [features]"),
            "{}",
            msg
        );
        // A declared feature in a block without dependencies is fine.
        assert!(Manifest::from_str(&manifest_with(r#"[target.'cfg(feature = "simd")']"#)).is_ok());
    }

    /// An optional dependency's name is a feature for `--features`, but not
    /// for `cfg` until it is declared in [features]; the error says how.
    #[test]
    fn test_load_rejects_optional_dependency_as_cfg_feature() {
        let manifest = |features: &str| {
            format!(
                r#"[package]
name = "x"
version = "0.1.0"

[dependencies]
opt = {{ git = "https://github.com/a/b", version = "^1", optional = true }}

[features]
{}

[target.'cfg(feature = "opt")']
"#,
                features
            )
        };
        let msg = load_err(&manifest(""));
        assert!(
            msg.contains("feature `opt` is not declared in [features]"),
            "{}",
            msg
        );
        assert!(msg.contains(r#"declare `opt = ["dep:opt"]`"#), "{}", msg);
        assert!(Manifest::from_str(&manifest(r#"opt = ["dep:opt"]"#)).is_ok());
    }

    #[test]
    fn test_load_rejects_config_keys_selecting_dependencies() {
        for key in [
            r#"cfg(feature = "simd")"#,
            r#"cfg(profile = "debug")"#,
            r#"cfg(all(unix, not(compiler = "msvc")))"#,
        ] {
            let msg = load_err(&manifest_with(&format!(
                "[target.'{}'.dependencies]\ndep = \"^1.0\"",
                key
            )));
            assert!(
                msg.contains(&format!("[target.'{}'].dependencies", key)),
                "{}",
                msg
            );
            assert!(msg.contains("cannot select dependencies"), "{}", msg);
            assert!(msg.contains("dep:"), "{}", msg);
        }
        // Config keys in a block without dependencies are accepted.
        assert!(
            Manifest::from_str(&manifest_with(r#"[target.'cfg(profile = "release")']"#)).is_ok()
        );
    }

    #[test]
    fn test_load_accepts_literal_triples_and_platform_keys() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.x86_64-unknown-linux-gnu.dependencies]
linux-x64 = "^1.0"

[target.'cfg(all(target_arch = "aarch64", target_os = "macos"))'.dependencies]
apple-silicon = "^1.0""#,
        ))
        .unwrap();
        let linux = manifest.effective_dependencies("x86_64-unknown-linux-gnu");
        assert!(linux.contains_key("linux-x64"));
        assert!(!linux.contains_key("apple-silicon"));
        let mac = manifest.effective_dependencies("arm64-apple-darwin");
        assert!(!mac.contains_key("linux-x64"));
        assert!(mac.contains_key("apple-silicon"));
        assert!(manifest.cfg_warnings().is_empty());

        let msg = load_err(&manifest_with(
            r#"[target.unix.dependencies]
dep = "^1.0""#,
        ));
        assert!(msg.contains("did you mean `cfg(unix)`"), "{}", msg);
    }

    #[test]
    fn test_all_dependencies_is_every_targets() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[dependencies]
base = "^1.0"

[target.'cfg(unix)'.dependencies]
base = { version = "^1.0", features = ["posix"] }
unixy = "^1.0"

[target.'cfg(windows)'.dependencies]
base = { version = "^1.0", features = ["win32"] }
win = "^1.0"

[target.'cfg(windows)'.build]"#,
        ))
        .unwrap();
        assert!(manifest.has_target_dependencies());
        let features = |dep: &Dependency| match dep {
            Dependency::Detailed(d) => d.features.clone(),
            Dependency::Simple(_) => vec![],
        };
        let all = manifest.all_dependencies();
        assert_eq!(
            all.keys().map(String::as_str).collect::<Vec<_>>(),
            ["base", "unixy", "win"]
        );
        // One package, with every declaration's features.
        assert_eq!(all["base"].version_req(), Some("^1.0"));
        assert_eq!(features(&all["base"]), ["posix", "win32"]);

        let linux = manifest.dependencies_for(&CfgContext::platform("x86_64-unknown-linux-gnu"));
        assert_eq!(
            linux.keys().map(String::as_str).collect::<Vec<_>>(),
            ["base", "unixy"]
        );
        assert_eq!(features(&linux["base"]), ["posix"]);
        let windows = manifest.dependencies_for(&CfgContext::platform("x86_64-pc-windows-msvc"));
        assert_eq!(
            windows.keys().map(String::as_str).collect::<Vec<_>>(),
            ["base", "win"]
        );
        assert_eq!(features(&windows["base"]), ["win32"]);

        let plain = Manifest::from_str(&manifest_with(
            "[dependencies]\nbase = \"^1.0\"\n\n[target.'cfg(unix)']",
        ))
        .unwrap();
        assert!(!plain.has_target_dependencies());
        assert_eq!(plain.all_dependencies(), plain.dependencies);
    }

    /// `cmod.lock` holds one package per name for every target, so a name
    /// declared in two places must name the same package both times.
    #[test]
    fn test_dependency_declared_differently_is_rejected() {
        for (table, other) in [
            // Another version in a target block than in [dependencies].
            ("[dependencies]", "\"^2.0\""),
            // Another pin in each of two target blocks.
            (
                "[target.'cfg(windows)'.dependencies]",
                "{ git = \"https://github.com/acme/lib\", tag = \"v2.0.0\" }",
            ),
            // Another source.
            ("[dependencies]", "{ path = \"../lib\" }"),
        ] {
            let first = if table == "[dependencies]" {
                "\"^1.0\""
            } else {
                "{ git = \"https://github.com/acme/lib\", tag = \"v1.0.0\" }"
            };
            let text = manifest_with(&format!(
                "{table}\nlib = {first}\n\n[target.'cfg(unix)'.dependencies]\nlib = {other}\n"
            ));
            let err = Manifest::from_str(&text).unwrap_err().to_string();
            assert!(
                err.contains("dependency `lib` is declared differently in")
                    && err.contains(table)
                    && err.contains("[target.'cfg(unix)'.dependencies]"),
                "{}",
                err
            );
        }

        // The same package, written either way, with other features: fine.
        Manifest::from_str(&manifest_with(
            "[dependencies]\nlib = \"^1.0\"\n\n\
             [target.'cfg(unix)'.dependencies]\nlib = { version = \"^1.0\", features = [\"x\"] }\n\n\
             [target.'cfg(windows)'.dependencies]\nlib = \"^1.0\"\n",
        ))
        .unwrap();
    }

    #[test]
    fn test_load_names_the_manifest_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("cmod.toml");
        std::fs::write(
            &path,
            manifest_with(
                r#"[target.'cfg(taget_os = "linux")'.dependencies]
dep = "^1.0""#,
            ),
        )
        .unwrap();
        let err = Manifest::load(&path).unwrap_err().to_string();
        assert!(err.contains(&path.display().to_string()), "{}", err);
        assert!(err.contains("taget_os"), "{}", err);
    }

    /// ADR 0011, C4: `[workspace] resolver`, `[compat] llvm` and `[compat]
    /// abi` (#249) are errors that say to delete the key, whatever its value.
    #[test]
    fn test_removed_keys_are_errors() {
        let package = "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n";
        for (key, rest) in [
            ("[workspace] resolver", "[workspace]\nresolver = \"2\"\n"),
            ("[workspace] resolver", "[workspace]\nresolver = 2\n"),
            ("[compat] llvm", "[compat]\nllvm = \">=17\"\n"),
            ("[compat] llvm", "[compat]\nllvm = 17\n"),
            ("[compat] abi", "[compat]\nabi = \"itanium\"\n"),
        ] {
            let err = load_err(&format!("{package}{rest}"));
            assert!(
                err.starts_with(&format!("`{key}` is no longer accepted"))
                    && err.contains("delete it"),
                "{rest}: {err}"
            );
        }
        // All of them at once.
        let err = load_err(&format!(
            "{package}[compat]\nllvm = \"17\"\nabi = \"msvc\"\n\n[workspace]\nresolver = \"2\"\n"
        ));
        assert_eq!(err.lines().count(), 3, "{err}");

        // What `cmod init` writes has none of them.
        for manifest in [default_manifest("a"), default_workspace_manifest("ws")] {
            assert!(Manifest::from_str(&toml::to_string(&manifest).unwrap()).is_ok());
        }
        assert!(Manifest::from_str(&format!("{package}[compat]\ncpp = \">=20\"\n")).is_ok());
    }

    /// ADR 0011, C4: `target_os = "darwin"` is an error that names the
    /// table and `macos`.
    #[test]
    fn test_load_rejects_darwin() {
        let err = load_err(&manifest_with(
            r#"[target.'cfg(target_os = "darwin")'.dependencies]
dep = "^1.0""#,
        ));
        assert!(
            err.starts_with(r#"[target.'cfg(target_os = "darwin")']: "#),
            "{}",
            err
        );
        assert!(err.contains(r#"write `target_os = "macos"`"#), "{}", err);
    }

    #[test]
    fn test_target_env() {
        assert!(eval_cfg(
            r#"cfg(target_env = "gnu")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(eval_cfg(
            r#"cfg(target_env = "msvc")"#,
            "x86_64-pc-windows-msvc"
        ));
        assert!(!eval_cfg(
            r#"cfg(target_env = "musl")"#,
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn test_parse_format_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[format]
include_dirs = ["benchmarks", "examples"]
exclude = ["generated/**"]
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let fmt = manifest.format.unwrap();
        assert_eq!(fmt.include_dirs, vec!["benchmarks", "examples"]);
        assert_eq!(fmt.exclude, vec!["generated/**"]);
    }

    #[test]
    fn test_parse_lint_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[lint]
include_dirs = ["benchmarks"]
exclude = ["vendor/**"]
max_line_length = 100
clang_tidy = true
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let lint = manifest.lint.unwrap();
        assert_eq!(lint.include_dirs, vec!["benchmarks"]);
        assert_eq!(lint.exclude, vec!["vendor/**"]);
        assert_eq!(lint.max_line_length, Some(100));
        assert_eq!(lint.clang_tidy, Some(true));
    }

    #[test]
    fn test_parse_lint_defaults() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[lint]
"#;
        let manifest = Manifest::from_str(toml_str).unwrap();
        let lint = manifest.lint.unwrap();
        assert!(lint.include_dirs.is_empty());
        assert!(lint.exclude.is_empty());
        assert_eq!(lint.max_line_length, None);
        assert_eq!(lint.clang_tidy, None);
    }

    #[test]
    fn test_format_and_lint_absent_by_default() {
        let manifest = default_manifest("hello");
        assert!(manifest.format.is_none());
        assert!(manifest.lint.is_none());
    }

    // --- [target.*.build] (ADR 0003 section 2) ---

    fn ctx(triple: &str, profile: crate::types::Profile, features: &[&str]) -> CfgContext {
        CfgContext::new(
            triple,
            profile,
            Compiler::Clang,
            features.iter().map(|f| f.to_string()),
        )
    }

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const MAC: &str = "arm64-apple-darwin";
    const WINDOWS: &str = "x86_64-pc-windows-msvc";
    use crate::types::Profile::{Debug, Release};

    #[test]
    fn test_effective_build_appends_matching_blocks() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[build]
type = "static-lib"
include_dirs = ["include"]
extra_flags = ["-Wall"]

[target.'cfg(unix)'.build]
sources = ["src/unix"]
extra_flags = ["-pthread"]

[target.'cfg(windows)'.build]
sources = ["src/windows"]
exclude = ["*_posix.cpp"]

[target.'cfg(profile = "debug")'.build]
extra_flags = ["-DMODE=1"]
include_dirs = ["debug/include"]"#,
        ))
        .unwrap();

        let linux = manifest.effective_build(&ctx(LINUX, Debug, &[])).unwrap();
        // The base `src` is kept ahead of the added directory.
        assert_eq!(linux.sources, vec!["src", "src/unix"]);
        assert!(linux.exclude.is_empty());
        assert_eq!(linux.include_dirs, vec!["include", "debug/include"]);
        // `cfg(profile = ...)` sorts before `cfg(unix)`.
        assert_eq!(linux.extra_flags, vec!["-Wall", "-DMODE=1", "-pthread"]);
        assert_eq!(linux.inactive_sources, vec!["src/windows"]);
        assert_eq!(linux.build_type, Some(BuildType::StaticLib));

        let win = manifest
            .effective_build(&ctx(WINDOWS, Release, &[]))
            .unwrap();
        assert_eq!(win.sources, vec!["src", "src/windows"]);
        assert_eq!(win.exclude, vec!["*_posix.cpp"]);
        assert_eq!(win.include_dirs, vec!["include"]);
        assert_eq!(win.extra_flags, vec!["-Wall"]);
        assert_eq!(win.inactive_sources, vec!["src/unix"]);

        // The manifest itself is untouched.
        let base = manifest.build.as_ref().unwrap();
        assert!(base.sources.is_empty());
        assert_eq!(base.extra_flags, vec!["-Wall"]);
        assert_eq!(
            manifest
                .matched_build_blocks(&ctx(LINUX, Debug, &[]))
                .unwrap(),
            vec!["cfg(profile = \"debug\")", "cfg(unix)"]
        );
    }

    #[test]
    fn test_effective_build_order_is_key_order_not_file_order() {
        // Written z, then a: applied a, then z.
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(target_os = "macos")'.build]
extra_flags = ["-DZ"]

[target.'cfg(any(unix, windows))'.build]
extra_flags = ["-DA"]"#,
        ))
        .unwrap();
        let build = manifest.effective_build(&ctx(MAC, Debug, &[])).unwrap();
        assert_eq!(build.extra_flags, vec!["-DA", "-DZ"]);
    }

    #[test]
    fn test_effective_build_without_base_build() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(feature = "simd")'.build]
extra_flags = ["-DSIMD"]
sources = ["simd"]"#,
        ))
        .unwrap();
        assert!(manifest.build.is_none());
        let off = manifest.effective_build(&ctx(LINUX, Debug, &[])).unwrap();
        assert!(off.extra_flags.is_empty());
        assert!(off.sources.is_empty());
        assert_eq!(off.inactive_sources, vec!["simd"]);
        let on = manifest
            .effective_build(&ctx(LINUX, Debug, &["simd"]))
            .unwrap();
        assert_eq!(on.extra_flags, vec!["-DSIMD"]);
        assert_eq!(on.sources, vec!["src", "simd"]);
        assert!(on.inactive_sources.is_empty());
    }

    #[test]
    fn test_effective_build_keeps_explicit_base_sources() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[build]
sources = ["lib"]

[target.'cfg(unix)'.build]
sources = ["lib/posix"]"#,
        ))
        .unwrap();
        let build = manifest.effective_build(&ctx(LINUX, Debug, &[])).unwrap();
        assert_eq!(build.sources, vec!["lib", "lib/posix"]);
    }

    #[test]
    fn test_effective_build_needs_config_keys_in_context() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(profile = "release")'.build]
extra_flags = ["-DNDEBUG"]"#,
        ))
        .unwrap();
        let err = manifest
            .effective_build(&CfgContext::platform(LINUX))
            .unwrap_err()
            .to_string();
        assert!(err.contains("cfg(profile = \"release\")"), "{}", err);
        assert!(err.contains("profile"), "{}", err);
    }

    #[test]
    fn test_inactive_sources_hide_nested_directories() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(windows)'.build]
sources = ["src/windows"]

[target.'cfg(unix)'.build]
sources = ["src/unix"]"#,
        ))
        .unwrap();
        let root = Path::new("/pkg");
        let linux = manifest.effective_build(&ctx(LINUX, Debug, &[])).unwrap();
        assert!(linux.is_active_source(root, Path::new("/pkg/src/main.cpp")));
        assert!(linux.is_active_source(root, Path::new("/pkg/src/unix/io.cpp")));
        assert!(!linux.is_active_source(root, Path::new("/pkg/src/windows/io.cpp")));
        assert!(!linux.is_active_source(root, Path::new("/pkg/src/windows/sub/x.cpp")));
        let win = manifest.effective_build(&ctx(WINDOWS, Debug, &[])).unwrap();
        assert!(win.is_active_source(root, Path::new("/pkg/src/windows/io.cpp")));
        assert!(!win.is_active_source(root, Path::new("/pkg/src/unix/io.cpp")));
    }

    #[test]
    fn test_target_build_rejects_other_keys() {
        for key in [
            "type = \"shared-lib\"",
            "optimization = \"speed\"",
            "lto = true",
        ] {
            let msg = load_err(&manifest_with(&format!(
                "[target.'cfg(unix)'.build]\n{}\nextra_flags = [\"-x\"]",
                key
            )));
            let name = key.split(' ').next().unwrap();
            assert!(msg.contains("[target.'cfg(unix)'.build]"), "{}", msg);
            assert!(msg.contains(&format!("`{}`", name)), "{}", msg);
            assert!(msg.contains("extra_flags"), "{}", msg);
        }
    }

    // --- assembly (ADR 0005) ---

    /// LLVM's choice of BLAKE3 flavour, as the llvm-blake3-asm fixture
    /// writes it.
    const BLAKE3_FLAVOURS: &str = r#"[target.'cfg(not(target_arch = "x86_64"))'.build]
extra_flags = ["-DBLAKE3_NO_AVX512", "-DBLAKE3_NO_AVX2", "-DBLAKE3_NO_SSE41", "-DBLAKE3_NO_SSE2"]

[target.'cfg(all(target_arch = "x86_64", compiler = "msvc"))'.build]
assembly = ["blake3_*_x86-64_windows_msvc.asm"]

[target.'cfg(all(target_arch = "x86_64", not(compiler = "msvc"), any(windows, target_os = "cygwin")))'.build]
assembly = ["blake3_*_x86-64_windows_gnu.S"]

[target.'cfg(all(target_arch = "x86_64", not(any(compiler = "msvc", windows, target_os = "cygwin"))))'.build]
assembly = ["blake3_*_x86-64_unix.S"]
"#;

    /// Acceptance 5: for each triple and compiler, exactly one of the four
    /// blocks matches, and it is the flavour LLVM's CMake picks.
    #[test]
    fn test_blake3_flavour_blocks_match_once() {
        let manifest = Manifest::from_str(&manifest_with(BLAKE3_FLAVOURS)).unwrap();
        let cases = [
            ("x86_64-unknown-linux-gnu", Compiler::Clang, "unix.S"),
            ("x86_64-apple-darwin", Compiler::Clang, "unix.S"),
            ("x86_64-w64-mingw32", Compiler::Clang, "windows_gnu.S"),
            ("x86_64-pc-cygwin", Compiler::Clang, "windows_gnu.S"),
            ("x86_64-pc-windows-msvc", Compiler::Clang, "windows_gnu.S"),
            (
                "x86_64-unknown-linux-gnu",
                Compiler::Msvc,
                "windows_msvc.asm",
            ),
            ("x86_64-apple-darwin", Compiler::Msvc, "windows_msvc.asm"),
            ("x86_64-w64-mingw32", Compiler::Msvc, "windows_msvc.asm"),
            ("x86_64-pc-cygwin", Compiler::Msvc, "windows_msvc.asm"),
            ("x86_64-pc-windows-msvc", Compiler::Msvc, "windows_msvc.asm"),
            ("aarch64-apple-darwin", Compiler::Clang, "BLAKE3_NO"),
            ("aarch64-unknown-linux-gnu", Compiler::Clang, "BLAKE3_NO"),
            ("aarch64-apple-darwin", Compiler::Msvc, "BLAKE3_NO"),
            ("aarch64-unknown-linux-gnu", Compiler::Msvc, "BLAKE3_NO"),
        ];
        for (triple, compiler, flavour) in cases {
            let ctx = CfgContext::new(triple, Debug, compiler.clone(), Vec::<String>::new());
            let matched = manifest.matched_build_blocks(&ctx).unwrap();
            assert_eq!(matched.len(), 1, "{triple} {compiler}: {matched:?}");
            let build = manifest.effective_build(&ctx).unwrap();
            let chosen = build
                .assembly
                .iter()
                .chain(build.extra_flags.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            assert!(chosen.contains(flavour), "{triple} {compiler}: {chosen}");
        }
    }

    /// `assembly` is a `[build]` key, and a target block adds to it.
    #[test]
    fn test_assembly_patterns_fold_and_list() {
        let manifest = Manifest::from_str(&manifest_with(
            "[build]\nassembly = [\"common.S\"]\n\n[target.'cfg(unix)'.build]\nassembly = [\"x/*.S\"]\n\n[target.'cfg(windows)'.build]\nassembly = [\"w.asm\"]",
        ))
        .unwrap();
        let build = manifest.effective_build(&ctx(LINUX, Debug, &[])).unwrap();
        assert_eq!(build.assembly, ["common.S", "x/*.S"]);
        let build = manifest.effective_build(&ctx(WINDOWS, Debug, &[])).unwrap();
        assert_eq!(build.assembly, ["common.S", "w.asm"]);
        assert_eq!(
            manifest.assembly_patterns(),
            [
                ("[build]".to_string(), "common.S".to_string()),
                (
                    "[target.'cfg(unix)'.build]".to_string(),
                    "x/*.S".to_string()
                ),
                (
                    "[target.'cfg(windows)'.build]".to_string(),
                    "w.asm".to_string()
                ),
            ]
        );
        // Written back only when set.
        let text = manifest.to_toml_string().unwrap();
        assert!(text.contains("assembly = [\"common.S\"]"), "{text}");
        let plain = Manifest::from_str(&manifest_with("")).unwrap();
        assert!(!plain.to_toml_string().unwrap().contains("assembly"));
    }

    #[test]
    fn test_target_build_with_config_keys_and_no_dependencies_loads() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(all(compiler = "clang", feature = "simd", profile = "release"))'.build]
extra_flags = ["-O3"]"#,
        ))
        .unwrap();
        assert!(manifest.has_target_build_blocks());
        let build = manifest
            .effective_build(&ctx(LINUX, Release, &["simd"]))
            .unwrap();
        assert_eq!(build.extra_flags, vec!["-O3"]);
    }

    #[test]
    fn test_target_build_round_trips() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(unix)'.build]
extra_flags = ["-pthread"]"#,
        ))
        .unwrap();
        let again = Manifest::from_str(&manifest.to_toml_string().unwrap()).unwrap();
        assert_eq!(
            again.target["cfg(unix)"]
                .build
                .as_ref()
                .unwrap()
                .extra_flags,
            vec!["-pthread"]
        );
    }

    #[test]
    fn test_activated_features_follow_feature_entries() {
        let manifest = Manifest::from_str(
            r#"
[package]
name = "f"
version = "0.1.0"

[features]
default = ["std"]
std = ["alloc"]
alloc = []
fast = ["simd", "dep:opt", "other/feat"]
simd = []
"#,
        )
        .unwrap();
        let names = |set: std::collections::BTreeSet<String>| set.into_iter().collect::<Vec<_>>();
        assert_eq!(
            names(manifest.activated_features(&[], true)),
            vec!["alloc", "default", "std"]
        );
        assert!(manifest.activated_features(&[], false).is_empty());
        assert_eq!(
            names(manifest.activated_features(&["fast".to_string()], false)),
            vec!["fast", "simd"]
        );
    }

    // --- [configure], [target.*.configure], [[generate]] (ADR 0003 section 3) ---

    const ABIBREAK: &str = r#"[configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = false
LLVM_ENABLE_REVERSE_ITERATION = false
NAME = "x"
LEVEL = 2

[target.'cfg(profile = "debug")'.configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = true

[[generate]]
template = "include/llvm/Config/abi-breaking.h.cmake"
output = "llvm/Config/abi-breaking.h""#;

    #[test]
    fn test_configure_and_generate_parse() {
        let manifest = Manifest::from_str(&manifest_with(ABIBREAK)).unwrap();
        assert_eq!(
            manifest.configure.values["LLVM_ENABLE_ABI_BREAKING_CHECKS"],
            ConfigValue::Bool(false)
        );
        assert_eq!(manifest.configure.values["NAME"], ConfigValue::from("x"));
        assert_eq!(manifest.configure.values["LEVEL"], ConfigValue::Int(2));
        assert_eq!(
            manifest.templates(),
            vec![GenerateEntry {
                template: "include/llvm/Config/abi-breaking.h.cmake".to_string(),
                output: "llvm/Config/abi-breaking.h".to_string(),
            }]
        );
        assert_eq!(manifest.tool_steps().count(), 0);
        let again = Manifest::from_str(&manifest.to_toml_string().unwrap()).unwrap();
        assert_eq!(again.configure, manifest.configure);
        assert_eq!(again.generate, manifest.generate);
        assert_eq!(
            again.target[r#"cfg(profile = "debug")"#].configure,
            manifest.target[r#"cfg(profile = "debug")"#].configure
        );
    }

    #[test]
    fn test_manifest_without_configure_serializes_without_it() {
        let text = default_manifest("hello").to_toml_string().unwrap();
        assert!(!text.contains("configure"), "{text}");
        assert!(!text.contains("generate"), "{text}");
    }

    #[test]
    fn test_effective_configure_overrides_with_matching_blocks() {
        let manifest = Manifest::from_str(&manifest_with(ABIBREAK)).unwrap();
        let debug = manifest
            .effective_configure(&ctx(LINUX, Debug, &[]))
            .unwrap();
        let release = manifest
            .effective_configure(&ctx(LINUX, Release, &[]))
            .unwrap();
        assert_eq!(
            debug["LLVM_ENABLE_ABI_BREAKING_CHECKS"],
            ConfigValue::Bool(true)
        );
        assert_eq!(
            release["LLVM_ENABLE_ABI_BREAKING_CHECKS"],
            ConfigValue::Bool(false)
        );
        assert_eq!(debug["LLVM_ENABLE_REVERSE_ITERATION"], false.into());
        assert_eq!(
            manifest
                .matched_configure_blocks(&ctx(LINUX, Debug, &[]))
                .unwrap(),
            vec![r#"cfg(profile = "debug")"#]
        );
        assert!(manifest
            .matched_configure_blocks(&ctx(LINUX, Release, &[]))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_effective_configure_block_can_add_a_variable() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(target_arch = "aarch64")'.configure]
LLVM_NATIVE_ARCH = "AArch64"

[target.'cfg(target_arch = "x86_64")'.configure]
LLVM_NATIVE_ARCH = "X86""#,
        ))
        .unwrap();
        assert_eq!(
            manifest.effective_configure(&ctx(MAC, Debug, &[])).unwrap()["LLVM_NATIVE_ARCH"],
            "AArch64".into()
        );
        assert_eq!(
            manifest
                .effective_configure(&ctx(LINUX, Debug, &[]))
                .unwrap()["LLVM_NATIVE_ARCH"],
            "X86".into()
        );
        assert!(!manifest
            .effective_configure(&ctx("riscv64gc-unknown-linux-gnu", Debug, &[]))
            .unwrap()
            .contains_key("LLVM_NATIVE_ARCH"));
    }

    #[test]
    fn test_effective_configure_conflicting_blocks_are_an_error() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[configure]
A = 0

[target.'cfg(unix)'.configure]
A = 1
SAME = "s"

[target.'cfg(target_os = "linux")'.configure]
A = 2
SAME = "s""#,
        ))
        .unwrap();
        let err = manifest
            .effective_configure(&ctx(LINUX, Debug, &[]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("`A`"), "{err}");
        assert!(err.contains("[target.'cfg(unix)'.configure]"), "{err}");
        assert!(
            err.contains(r#"[target.'cfg(target_os = "linux")'.configure]"#),
            "{err}"
        );
        assert!(!err.contains("`SAME`"), "{err}");
        // Only one of them matches on macOS: no conflict.
        assert_eq!(
            manifest.effective_configure(&ctx(MAC, Debug, &[])).unwrap()["A"],
            ConfigValue::Int(1)
        );
    }

    #[test]
    fn test_configure_value_of_another_type_names_the_variable_and_block() {
        let err = Manifest::from_str(&manifest_with(
            r#"[configure]
RATIO = 1.5
OK = true

[target.'cfg(unix)'.configure]
LIST = ["a"]"#,
        ))
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(
                "[configure]: `RATIO` is a float; a configure value must be a boolean, \
                 integer or string"
            ),
            "{err}"
        );
        assert!(
            err.contains("[target.'cfg(unix)'.configure]: `LIST` is an array"),
            "{err}"
        );
        assert!(!err.contains("`OK`"), "{err}");
    }

    #[test]
    fn test_target_configure_with_config_keys_loads() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[target.'cfg(all(compiler = "gcc", feature = "simd"))'.configure]
X = 1"#,
        ))
        .unwrap();
        let gcc = CfgContext::new(LINUX, Debug, Compiler::Gcc, ["simd".to_string()]);
        assert_eq!(
            manifest.effective_configure(&gcc).unwrap()["X"],
            ConfigValue::Int(1)
        );
    }

    #[test]
    fn test_generate_paths_must_stay_inside() {
        let bad = [
            ("../t.h.in", "x.h", "template `../t.h.in` contains `..`"),
            ("/abs/t.h.in", "x.h", "template `/abs/t.h.in` is absolute"),
            ("t.h.in", "../x.h", "output `../x.h` contains `..`"),
            (
                "t.h.in",
                "a/../../x.h",
                "output `a/../../x.h` contains `..`",
            ),
            ("t.h.in", "/x.h", "output `/x.h` is absolute"),
            ("t.h.in", "C:/x.h", "output `C:/x.h` is absolute"),
            ("t.h.in", "a\\x.h", "contains `\\`"),
            ("t.h.in", "", "output `` is empty"),
            ("t.h.in", "dir/", "output `dir/` does not name a file"),
            ("t.h.in", "./.", "output `./.` does not name a file"),
        ];
        for (template, output, message) in bad {
            let err = Manifest::from_str(&manifest_with(&format!(
                "[[generate]]\ntemplate = {:?}\noutput = {:?}",
                template, output
            )))
            .unwrap_err()
            .to_string();
            assert!(err.contains(message), "{template} -> {output}: {err}");
        }
        Manifest::from_str(&manifest_with(
            "[[generate]]\ntemplate = \"./include/t.h.in\"\noutput = \"./cfg/t.h\"",
        ))
        .unwrap();
    }

    #[test]
    fn test_generate_output_written_twice_is_an_error() {
        let err = Manifest::from_str(&manifest_with(
            r#"[[generate]]
template = "a.h.in"
output = "cfg/x.h"

[[generate]]
template = "b.h.in"
output = "./cfg//x.h""#,
        ))
        .unwrap_err()
        .to_string();
        assert!(err.contains("is written by two entries"), "{err}");
        assert!(
            err.contains("`a.h.in`") && err.contains("`b.h.in`"),
            "{err}"
        );

        // Outputs that differ only in case are one file on macOS and Windows.
        let err = Manifest::from_str(&manifest_with(
            r#"[[generate]]
template = "a.h.in"
output = "cfg/Config.h"

[[generate]]
template = "b.h.in"
output = "cfg/config.h""#,
        ))
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("output `cfg/config.h` is written by two entries")
                && err.contains("differ only in case"),
            "{err}"
        );
    }

    #[test]
    fn test_generate_entry_rejects_unknown_keys() {
        let err = Manifest::from_str(&manifest_with(
            "[[generate]]\ntemplate = \"a.h.in\"\noutput = \"a.h\"\noutptu = \"b\"",
        ))
        .unwrap_err()
        .to_string();
        assert!(err.contains("outptu"), "{err}");
    }

    // --- [build-dependencies] and tool steps (ADR 0006 sections 1, 2) ---

    /// A manifest with `mkinc` as a build-dependency, `llvm` as a
    /// dependency, `extra` after them, and the step `step`.
    fn with_step(step: &str, extra: &str) -> String {
        manifest_with(&format!(
            r#"[dependencies]
llvm = {{ path = "../llvm" }}

[build-dependencies]
mkinc = {{ path = "../mkinc" }}

{}

[[generate]]
{}"#,
            extra, step
        ))
    }

    const CALC_STEP: &str = r#"tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["ops.def"]
outputs = ["calc/ops.inc"]"#;

    #[test]
    fn test_tool_step_parses_and_round_trips() {
        let manifest = Manifest::from_str(&with_step(CALC_STEP, "")).unwrap();
        let steps: Vec<_> = manifest.tool_steps().collect();
        assert_eq!(steps.len(), 1);
        let (index, step) = steps[0];
        assert_eq!(index, 0);
        assert_eq!(step.tool, "mkinc");
        assert_eq!(step.args, vec!["{input}", "{output}"]);
        assert_eq!(step.inputs, vec!["ops.def"]);
        assert_eq!(step.outputs, vec!["calc/ops.inc"]);
        assert!(!step.depfile);
        assert!(manifest.templates().is_empty());
        assert_eq!(step.label(index), "[[generate]] step 1 (`calc/ops.inc`)");

        let text = manifest.to_toml_string().unwrap();
        assert!(!text.contains("depfile"), "{text}");
        let again = Manifest::from_str(&text).unwrap();
        assert_eq!(again.generate, manifest.generate);
    }

    /// The `llvm-tblgen` example of ADR 0006 section 2 loads, with a
    /// template before it: both forms in one table, in order.
    #[test]
    fn test_tblgen_step_with_a_template_loads() {
        let step = r#"tool = "mkinc"
args = ["-gen-intrinsic-enums", "-I", "{root}/include/llvm/IR", "-I", "{root}/include",
        "-I", "{dep:llvm}/include", "{input}", "-o", "{output}", "-d", "{depfile}",
        "--x={{literal}}", "{gen}"]
inputs = ["include/llvm/IR/Intrinsics.td", "{dep:llvm}/include/llvm/CodeGen/ValueTypes.td"]
outputs = ["llvm/IR/IntrinsicEnums.inc"]
depfile = true"#;
        let manifest = Manifest::from_str(&with_step(
            &step.replace("{input}", "{inputs}"),
            "[[generate]]\ntemplate = \"cfg.h.in\"\noutput = \"cfg.h\"",
        ))
        .unwrap();
        assert_eq!(manifest.templates().len(), 1);
        let (index, step) = manifest.tool_steps().next().unwrap();
        assert_eq!(index, 1);
        assert!(step.depfile);
        let again = Manifest::from_str(&manifest.to_toml_string().unwrap()).unwrap();
        assert_eq!(again.generate, manifest.generate);
    }

    /// Acceptance 5 (ADR 0006): an unknown placeholder and a tool not in
    /// [build-dependencies] fail loading, naming the step and the value.
    #[test]
    fn test_tool_step_errors_name_the_step_and_the_value() {
        let cases: &[(&str, &str)] = &[
            (
                r#"tool = "mkinc"
args = ["{inptu}"]
inputs = ["ops.def"]
outputs = ["calc/ops.inc"]"#,
                "[[generate]] step 1 (`calc/ops.inc`): argument `{inptu}` uses the unknown \
                 placeholder `{inptu}`",
            ),
            (
                r#"tool = "yacc"
outputs = ["calc/ops.inc"]"#,
                "[[generate]] step 1 (`calc/ops.inc`): tool `yacc` is not a key of \
                 [build-dependencies]",
            ),
            (
                r#"tool = "mkinc"
args = ["-o{outputs}"]
outputs = ["a.inc"]"#,
                "argument `-o{outputs}` uses `{outputs}` inside a longer argument",
            ),
            (
                r#"tool = "mkinc"
args = ["{input}"]
inputs = ["a.def", "b.def"]
outputs = ["a.inc"]"#,
                "argument `{input}` uses `{input}`, which is the only declared input, and \
                 the step declares 2",
            ),
            (
                r#"tool = "mkinc"
args = ["{output}"]
outputs = ["a.inc", "b.inc"]"#,
                "uses `{output}`, which is the only declared output, and the step declares 2",
            ),
            (
                r#"tool = "mkinc"
args = ["-d", "{depfile}"]
outputs = ["a.inc"]"#,
                "argument `{depfile}` uses `{depfile}`, but the step does not set \
                 `depfile = true`",
            ),
            (
                r#"tool = "mkinc"
outputs = ["a.inc"]
depfile = true"#,
                "sets `depfile = true`, but no argument passes `{depfile}`",
            ),
            (
                r#"tool = "mkinc"
args = ["{dep:zlib}/include"]
outputs = ["a.inc"]"#,
                "uses `{dep:zlib}`, but `zlib` is not a key of this package's",
            ),
            (
                r#"tool = "mkinc"
args = ["{dep:winonly}/x"]
outputs = ["a.inc"]"#,
                "`winonly` is declared only in [target.*.dependencies]",
            ),
            (
                r#"tool = "mkinc"
args = ["a{b"]
outputs = ["a.inc"]"#,
                "argument `a{b` has a `{` with no closing `}`",
            ),
            (
                r#"tool = "mkinc"
args = ["a}b"]
outputs = ["a.inc"]"#,
                "argument `a}b` has a `}` with no opening `{`",
            ),
            (
                r#"tool = "mkinc"
outputs = []"#,
                "[[generate]] step 1 (no outputs): `outputs` is empty",
            ),
            (
                r#"tool = "mkinc"
outputs = ["../x.inc"]"#,
                "step 1 (`../x.inc`): output `../x.inc` contains `..`",
            ),
            (
                r#"tool = "mkinc"
outputs = ["tmp/x.inc"]"#,
                "output `tmp/x.inc` is a name the step's staging directory keeps for itself",
            ),
            (
                r#"tool = "mkinc"
outputs = ["TMP"]"#,
                "output `TMP` is a name the step's staging directory keeps for itself",
            ),
            (
                r#"tool = "mkinc"
outputs = [".cmod-depfile.d"]"#,
                "output `.cmod-depfile.d` is a name the step's staging directory keeps",
            ),
            (
                r#"tool = "mkinc"
inputs = ["/etc/x.def"]
outputs = ["a.inc"]"#,
                "input `/etc/x.def` is absolute",
            ),
            (
                r#"tool = "mkinc"
inputs = ["src/../../x.def"]
outputs = ["a.inc"]"#,
                "input `src/../../x.def` contains `..`",
            ),
            (
                r#"tool = "mkinc"
inputs = ["defs/*.def"]
outputs = ["a.inc"]"#,
                "input `defs/*.def` has a glob character",
            ),
            (
                r#"tool = "mkinc"
inputs = ["build/debug/x.def"]
outputs = ["a.inc"]"#,
                "input `build/debug/x.def` is under `build/`",
            ),
            (
                r#"tool = "mkinc"
inputs = ["{dep:llvm}/build/x.td"]
outputs = ["a.inc"]"#,
                "input `{dep:llvm}/build/x.td` is under `build/`",
            ),
            (
                r#"tool = "mkinc"
inputs = ["{dep:nope}/x.td"]
outputs = ["a.inc"]"#,
                "input `{dep:nope}/x.td` uses `{dep:nope}`, but `nope` is not a key",
            ),
            (
                r#"tool = "mkinc"
inputs = ["{root}/x.td"]
outputs = ["a.inc"]"#,
                "input `{root}/x.td` has a placeholder",
            ),
        ];
        let winonly = "[target.'cfg(windows)'.dependencies]\nwinonly = { path = \"../w\" }";
        for (step, message) in cases {
            let err = load_err(&with_step(step, winonly));
            assert!(err.contains(message), "{step}\n-> {err}");
        }
        // Literal braces are not placeholders.
        Manifest::from_str(&with_step(
            "tool = \"mkinc\"\nargs = [\"{{x}}\", \"}}{{\"]\noutputs = [\"a.inc\"]",
            "",
        ))
        .unwrap();
    }

    #[test]
    fn test_generate_entry_is_one_form_or_the_other() {
        let cases = [
            (
                "template = \"a.h.in\"\ntool = \"mkinc\"\noutput = \"a.h\"",
                "either `template`",
            ),
            (
                "template = \"a.h.in\"\noutput = \"a.h\"\nargs = [\"x\"]",
                "sets `args`, which only a step with `tool` has",
            ),
            (
                "tool = \"mkinc\"\noutput = \"a.h\"",
                "a step with `tool` lists the files it writes in `outputs`",
            ),
            ("tool = \"mkinc\"", "missing field `outputs`"),
            ("template = \"a.h.in\"", "missing field `output`"),
            // As ADR 0003 reported it.
            ("output = \"a.h\"", "missing field `template`"),
            ("outputs = [\"a.h\"]", "missing field `tool`"),
        ];
        for (entry, message) in cases {
            let err = Manifest::from_str(&with_step(entry, ""))
                .unwrap_err()
                .to_string();
            assert!(err.contains(message), "{entry}\n-> {err}");
        }
        let err = Manifest::from_str(&manifest_with("[[generate]]"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("needs `template` (with `output`"), "{err}");
    }

    /// Templates and steps write into one generated include directory.
    #[test]
    fn test_template_and_step_outputs_share_one_namespace() {
        let err = load_err(&with_step(
            "tool = \"mkinc\"\noutputs = [\"cfg/X.h\"]",
            "[[generate]]\ntemplate = \"a.h.in\"\noutput = \"cfg/x.h\"",
        ));
        assert!(
            err.contains(
                "output `cfg/X.h` is written by two entries (template `a.h.in` and \
                 [[generate]] step 2 (`cfg/X.h`)"
            ),
            "{err}"
        );
        let err = load_err(&with_step(
            "tool = \"mkinc\"\noutputs = [\"a.inc\", \"./a.inc\"]",
            "",
        ));
        assert!(
            err.contains("output `./a.inc` is written by two entries"),
            "{err}"
        );
    }

    /// A name in [build-dependencies] and [dependencies] is one package.
    #[test]
    fn test_build_dependency_shares_names_with_dependencies() {
        // The same package both ways loads.
        Manifest::from_str(&manifest_with(
            r#"[dependencies]
support = { git = "https://example.com/support.git", version = "^1" }

[build-dependencies]
support = { git = "https://example.com/support", version = "^1.2" }"#,
        ))
        .unwrap();
        let err = load_err(&manifest_with(
            r#"[dependencies]
mkinc = { path = "../a" }

[build-dependencies]
mkinc = { path = "../b" }"#,
        ));
        assert!(
            err.contains(
                "dependency `mkinc` is declared as different packages in [build-dependencies] \
                 and [dependencies]"
            ),
            "{err}"
        );
        let err = load_err(&manifest_with(
            r#"[target.'cfg(unix)'.dependencies]
mkinc = { git = "https://example.com/other" }

[build-dependencies]
mkinc = { git = "https://example.com/mkinc" }"#,
        ));
        assert!(
            err.contains("[build-dependencies] and [target.'cfg(unix)'.dependencies]"),
            "{err}"
        );
        let err = load_err(&manifest_with(
            "[build-dependencies]\nmkinc = { path = \"../m\", optional = true }",
        ));
        assert!(err.contains("`mkinc` is `optional`"), "{err}");
        let err = load_err(&manifest_with("[build-dependencies]\n\"..\" = \"^1\""));
        assert!(err.contains(".."), "{err}");
    }

    #[test]
    fn test_generated_include_dir_is_per_profile() {
        let root = Path::new("/pkg");
        assert_eq!(
            generated_include_dir(root, Debug),
            Path::new("/pkg/build/debug/gen/include")
        );
        assert_eq!(
            generated_include_dir(root, Release),
            Path::new("/pkg/build/release/gen/include")
        );
    }

    #[test]
    fn test_expand_placeholders() {
        let value = |name: &str| match name {
            "root" => Ok("/r".to_string()),
            "dep:llvm" => Ok("/l".to_string()),
            other => Err(format!("no {other}")),
        };
        assert_eq!(
            expand_placeholders("-I{root}/inc", value).unwrap(),
            "-I/r/inc"
        );
        assert_eq!(
            expand_placeholders("{dep:llvm}{{x}}", value).unwrap(),
            "/l{x}"
        );
        assert_eq!(expand_placeholders("plain", value).unwrap(), "plain");
        assert_eq!(expand_placeholders("{gen}", value).unwrap_err(), "no gen");
        assert!(expand_placeholders("{root", value).is_err());
        assert!(expand_placeholders("a}b", value).is_err());
    }

    // --- system libraries and frameworks (ADR 0007) ---

    /// Matching target blocks add to `[build]`'s lists; others do not.
    #[test]
    fn test_target_blocks_add_system_libs_and_frameworks() {
        let manifest = Manifest::from_str(
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n\
             [build]\nsystem_libs = [\"m\"]\nframeworks = [\"CoreFoundation\"]\n\n\
             [target.'cfg(target_os = \"linux\")'.build]\nsystem_libs = [\"dl\"]\n\n\
             [target.'cfg(target_os = \"macos\")'.build]\nframeworks = [\"Security\"]\n",
        )
        .unwrap();
        let linux = manifest
            .effective_build(&ctx(
                "x86_64-unknown-linux-gnu",
                crate::types::Profile::Debug,
                &[],
            ))
            .unwrap();
        assert_eq!(linux.system_libs, ["m", "dl"]);
        assert_eq!(linux.frameworks, ["CoreFoundation"]);
        let mac = manifest
            .effective_build(&ctx(
                "aarch64-apple-darwin",
                crate::types::Profile::Debug,
                &[],
            ))
            .unwrap();
        assert_eq!(mac.system_libs, ["m"]);
        assert_eq!(mac.frameworks, ["CoreFoundation", "Security"]);
    }

    /// A name that could be a linker option or a path stops the manifest
    /// from loading, naming the table, the key and the entry.
    #[test]
    fn test_system_libs_and_frameworks_must_be_plain_names() {
        for ok in ["m", "ws2_32", "stdc++", "Bcrypt.lib", "c++abi", "_x", "9p"] {
            assert!(check_link_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-Wl,-rpath,/tmp",
            "-framework",
            " m",
            "m ",
            "a b",
            "../evil",
            "/usr/lib/libz.a",
            "C:\\x.lib",
            ":libfoo.a",
            "/ENTRY:main",
            "x=y",
            "\u{e9}",
        ] {
            assert!(check_link_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_link_name(&"a".repeat(129)).is_err());

        let err = Manifest::from_str(
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n\
             [build]\nsystem_libs = [\"-Wl,--wrap=malloc\"]\n\n\
             [target.'cfg(unix)'.build]\nframeworks = [\"../Evil\"]\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("[build]: `system_libs` entry \"-Wl,--wrap=malloc\" must start with"),
            "{err}"
        );
        assert!(
            err.contains("[target.'cfg(unix)'.build]: `frameworks` entry \"../Evil\""),
            "{err}"
        );
    }

    // --- defines and flags a package passes on (ADR 0008) ---

    /// Target blocks append to `[build]`'s lists, and each compiler gets
    /// `-D` for every define and only the flags cmod gives it.
    #[test]
    fn test_public_defines_and_flags_fold_and_become_compile_flags() {
        use crate::types::Compiler;
        let manifest = Manifest::from_str(
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n\
             [build]\npublic_defines = [\"A\", \"B=1\"]\npublic_flags = [\"/utf-8\"]\n\n\
             [target.'cfg(target_os = \"linux\")'.build]\npublic_defines = [\"ON_LINUX\", \"A\"]\n",
        )
        .unwrap();
        let linux = manifest
            .effective_build(&ctx(
                "x86_64-unknown-linux-gnu",
                crate::types::Profile::Debug,
                &[],
            ))
            .unwrap();
        assert_eq!(linux.public_defines, ["A", "B=1", "ON_LINUX", "A"]);
        assert_eq!(linux.public_flags, ["/utf-8"]);
        // A repeat is passed once; /utf-8 only to MSVC.
        assert_eq!(
            linux.public_compile_flags(&Compiler::Clang),
            ["-DA", "-DB=1", "-DON_LINUX"]
        );
        assert_eq!(
            linux.public_compile_flags(&Compiler::Gcc),
            ["-DA", "-DB=1", "-DON_LINUX"]
        );
        assert_eq!(
            linux.public_compile_flags(&Compiler::Msvc),
            ["-DA", "-DB=1", "-DON_LINUX", "/utf-8"]
        );
        let mac = manifest
            .effective_build(&ctx(
                "aarch64-apple-darwin",
                crate::types::Profile::Debug,
                &[],
            ))
            .unwrap();
        assert_eq!(mac.public_compile_flags(&Compiler::Clang), ["-DA", "-DB=1"]);
        // Nothing to pass on: no flags.
        assert!(Build::default()
            .public_compile_flags(&Compiler::Msvc)
            .is_empty());
    }

    /// A define that could be an option, and a flag cmod does not know,
    /// stop the manifest from loading, naming the table, key and entry.
    #[test]
    fn test_public_defines_are_macros_and_public_flags_come_from_the_list() {
        for ok in [
            "A",
            "_A",
            "SPDLOG_FMT_EXTERNAL",
            "X=1",
            "X=",
            "X=\"s\"",
            "X=a=b",
            "X=-1",
            "X=(1<<2)",
        ] {
            assert!(check_public_define(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "=1",
            "1X",
            "-include",
            "X Y",
            "X=a b",
            "X=\t",
            "X-Y",
            "/FIevil.h",
            "X=\u{e9}",
        ] {
            assert!(check_public_define(bad).is_err(), "{bad:?}");
        }
        assert!(check_public_define(&"A".repeat(129)).is_err());
        assert!(check_public_define(&format!("A={}", "1".repeat(257))).is_err());
        assert!(public_flag("/utf-8").is_some());
        for bad in [
            "-include",
            "/FIx.h",
            "-fplugin=x.so",
            "/UTF-8",
            "-finput-charset=UTF-8",
        ] {
            assert!(public_flag(bad).is_none(), "{bad}");
        }

        let err = Manifest::from_str(
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n\
             [build]\npublic_defines = [\"-include\"]\npublic_flags = [\"/FIevil.h\"]\n\n\
             [target.'cfg(windows)'.build]\npublic_defines = [\"X=a b\"]\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("[build]: `public_defines` entry \"-include\" must start with"),
            "{err}"
        );
        assert!(
            err.contains(
                "[build]: `public_flags` entry \"/FIevil.h\" is not one cmod passes to a \
                 package's users; it accepts `/utf-8`"
            ),
            "{err}"
        );
        assert!(
            err.contains(
                "[target.'cfg(windows)'.build]: `public_defines` entry \"X=a b\" has a value"
            ),
            "{err}"
        );
    }

    // --- [[target.*.generate]] (ADR 0006, Amendment 1) ---

    /// `CALC_STEP` in `[[generate]]`, and the two exclusive blocks of the
    /// amendment's example, each writing `calc/names.inc`.
    fn with_blocks() -> String {
        with_step(
            CALC_STEP,
            r#"[[target.'cfg(not(compiler = "msvc"))'.generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["names.def"]
outputs = ["calc/names.inc"]

[[target.'cfg(compiler = "msvc")'.generate]]
template = "names.h.in"
output = "calc/x.h"

[[target.'cfg(compiler = "msvc")'.generate]]
tool = "mkinc"
args = ["--long", "{input}", "{output}"]
inputs = ["names.def"]
outputs = ["calc/names.inc"]"#,
        )
    }

    fn compiler_ctx(compiler: Compiler) -> CfgContext {
        CfgContext::new(
            LINUX,
            crate::types::Profile::Debug,
            compiler,
            std::iter::empty::<String>(),
        )
    }

    #[test]
    fn test_target_generate_blocks_add_to_the_matching_build() {
        let manifest = Manifest::from_str(&with_blocks()).unwrap();
        assert!(manifest.has_generate());
        assert!(manifest.has_target_generate_blocks());
        assert_eq!(manifest.tool_steps().count(), 1);

        let clang = manifest
            .with_effective_generate(&compiler_ctx(Compiler::Clang))
            .unwrap();
        let steps: Vec<_> = clang.tool_steps().collect();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].1.args, vec!["{input}", "{output}"]);
        assert_eq!(
            steps[1].1.label(steps[1].0),
            "[target.'cfg(not(compiler = \"msvc\"))'.generate] step 1 (`calc/names.inc`)"
        );
        assert!(clang.templates().is_empty());
        assert!(!clang.has_target_generate_blocks());

        let msvc = manifest
            .with_effective_generate(&compiler_ctx(Compiler::Msvc))
            .unwrap();
        let steps: Vec<_> = msvc.tool_steps().collect();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].0, 2, "the index is the place in the build's list");
        assert_eq!(steps[1].1.args[0], "--long");
        assert_eq!(
            steps[1].1.label(steps[1].0),
            "[target.'cfg(compiler = \"msvc\")'.generate] step 2 (`calc/names.inc`)"
        );
        assert_eq!(msvc.templates()[0].output, "calc/x.h");

        // Consent, audit and tidy see every block.
        assert_eq!(manifest.all_tool_steps().len(), 3);
        assert_eq!(manifest.all_generate().len(), 4);

        let text = manifest.to_toml_string().unwrap();
        let again = Manifest::from_str(&text).unwrap();
        assert_eq!(again.all_generate(), manifest.all_generate());
    }

    #[test]
    fn test_only_target_generate_blocks_still_generate() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[[target.'cfg(unix)'.generate]]
template = "a.h.in"
output = "a.h""#,
        ))
        .unwrap();
        assert!(manifest.generate.is_empty());
        assert!(manifest.has_generate());
        let windows = CfgContext::platform("x86_64-pc-windows-msvc");
        assert!(manifest.effective_generate(&windows).unwrap().is_empty());
        assert_eq!(
            manifest
                .effective_generate(&CfgContext::platform(LINUX))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_target_generate_block_is_checked_like_generate() {
        let err = load_err(&with_step(
            CALC_STEP,
            r#"[[target.'cfg(unix)'.generate]]
tool = "yacc"
args = ["{inptu}"]
outputs = ["calc/OPS.inc"]

[[target.'cfg(windows)'.generate]]
template = "../x.h.in"
output = "x.h""#,
        ));
        let unix = "[target.'cfg(unix)'.generate] step 1 (`calc/OPS.inc`)";
        for expected in [
            format!("{unix}: tool `yacc` is not a key of [build-dependencies]"),
            format!("{unix}: argument `{{inptu}}` uses the unknown placeholder"),
            format!(
                "[[generate]] output `calc/OPS.inc` is written by two entries \
                 ([[generate]] step 1 (`calc/ops.inc`) and {unix}"
            ),
            "[target.'cfg(windows)'.generate] template `../x.h.in`".to_string(),
        ] {
            assert!(err.contains(&expected), "missing {expected:?} in {err}");
        }
    }

    #[test]
    fn test_two_matching_generate_blocks_writing_one_output_fail() {
        let manifest = Manifest::from_str(&manifest_with(
            r#"[[target.'cfg(unix)'.generate]]
template = "a.h.in"
output = "cfg/a.h"

[[target.'cfg(target_os = "linux")'.generate]]
template = "b.h.in"
output = "cfg/A.h""#,
        ))
        .unwrap();
        let err = manifest
            .effective_generate(&CfgContext::platform(LINUX))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(
                "[[generate]] output `cfg/a.h` is written by [target.'cfg(target_os = \
                 \"linux\")'.generate] and by [target.'cfg(unix)'.generate], and both \
                 blocks match this build"
            ),
            "{err}"
        );
        // On macOS only one matches.
        assert_eq!(
            manifest
                .effective_generate(&CfgContext::platform(MAC))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_unknown_target_table_keys_are_an_error() {
        let err = load_err(&manifest_with(
            r#"[target.'cfg(unix)'.dependecies]
fmt = "^10"

[target.'cfg(unix)'.dependencies]
json = "^3""#,
        ));
        assert!(
            err.contains(
                "[target.'cfg(unix)']: `dependecies` is not a key of a target table; it may \
                 have `dependencies`, `build`, `configure`, `generate`"
            ),
            "{err}"
        );
    }

    /// ADR 0010, B1: a top-level key cmod.toml does not have is an error,
    /// with the nearest key when it looks like a typo of one.
    #[test]
    fn test_unknown_top_level_keys_are_an_error() {
        let err = load_err(&manifest_with("[bulid]\nopt = 3"));
        assert_eq!(
            err, "`bulid` is not a key of cmod.toml (did you mean `build`?)",
            "{err}"
        );
        // Named before the missing [package] it would otherwise be.
        let err = load_err("[pakage]\nname = \"x\"\nversion = \"0.1.0\"\n");
        assert_eq!(
            err, "`pakage` is not a key of cmod.toml (did you mean `package`?)",
            "{err}"
        );
        // Not close to any key: every key is listed. Several are reported
        // at once, a key outside a table too.
        let err = load_err(&format!(
            "name = \"x\"\n{}",
            manifest_with("[trust]\nmirrors = []")
        ));
        assert!(err.contains("`name` is not a key of cmod.toml"), "{err}");
        assert!(
            err.contains(
                "`trust` is not a key of cmod.toml; it may have `package`, `module`, \
                 `dependencies`"
            ),
            "{err}"
        );
        assert!(err.contains("`configure`, `generate`"), "{err}");
    }

    /// Every top-level key the schema's full example uses is one cmod.toml
    /// has: a field of [`Manifest`] left out of [`MANIFEST_KEYS`] would be
    /// refused here.
    #[test]
    fn test_the_schema_example_has_only_known_keys() {
        // A Windows checkout may have CRLF line endings.
        let rfc =
            include_str!("../../../docs/rfc/rfc_unified_cmod_schema.md").replace("\r\n", "\n");
        let start = rfc.find("```toml\n").expect("the schema's example") + "```toml\n".len();
        let example = &rfc[start..start + rfc[start..].find("```").unwrap()];
        let table: toml::Table = example.parse().unwrap();
        for key in table.keys() {
            assert!(MANIFEST_KEYS.contains(&key.as_str()), "`{key}` is missing");
        }
        // The whole example loads (#250)
        if let Err(e) = Manifest::from_str(example) {
            panic!("the schema's example does not load: {e}");
        }
    }

    /// #246: `cmod init` leaves optimization to the profile, so a
    /// `--release` build of a new project is optimised.
    #[test]
    fn test_default_manifest_does_not_pin_optimization() {
        let manifest = default_manifest("hello");
        assert_eq!(manifest.build.as_ref().unwrap().optimization, None);
        assert!(!manifest.to_toml_string().unwrap().contains("optimization"));
    }

    /// ADR 0010, B1 (#248): an unknown key inside a table is an error too,
    /// with the nearest key when it looks like a typo.
    #[test]
    fn test_unknown_keys_inside_tables_are_an_error() {
        let err = load_err(&manifest_with("[build]\ntyp = \"binary\""));
        assert!(err.contains("unknown field `typ`"), "{err}");
        assert!(err.contains("(did you mean `type`?)"), "{err}");
        let err = load_err(&manifest_with("[test]\nframwork = \"catch2\""));
        assert!(err.contains("unknown field `framwork`"), "{err}");
        assert!(err.contains("(did you mean `framework`?)"), "{err}");
        // Nothing close: no suggestion, the expected keys are listed.
        let err = load_err(&manifest_with("[toolchain]\nwarnings = true"));
        assert!(
            err.contains("unknown field `warnings`, expected one of"),
            "{err}"
        );
        assert!(!err.contains("did you mean"), "{err}");
        // In a nested table.
        let err = load_err(&manifest_with("[build.distributed]\nworkerz = []"));
        assert!(err.contains("unknown field `workerz`"), "{err}");
    }

    /// A dependency table is read strictly: the unknown key is named, not
    /// "did not match any variant".
    #[test]
    fn test_unknown_dependency_keys_are_an_error() {
        let err = load_err(&manifest_with(
            "[dependencies]\nfmt = { git = \"https://github.com/fmtlib/fmt\", brnach = \"main\" }",
        ));
        assert!(err.contains("unknown field `brnach`"), "{err}");
        assert!(err.contains("(did you mean `branch`?)"), "{err}");
        let err = load_err(&manifest_with("[dependencies]\nfmt = 10"));
        assert!(
            err.contains(
                "a dependency is a version requirement (\"^1.2\") or a table, not a integer"
            ),
            "{err}"
        );
        // Both forms still load.
        let m = Manifest::from_str(&manifest_with(
            "[dependencies]\na = \"^1.0\"\nb = { path = \"b\" }",
        ))
        .unwrap();
        assert!(matches!(m.dependencies["a"], Dependency::Simple(_)));
        assert!(matches!(m.dependencies["b"], Dependency::Detailed(_)));
    }

    /// A quoted key may hold a newline or a backtick: the error is reported
    /// as it is, without a suggestion, and nothing panics.
    #[test]
    fn test_unknown_keys_with_odd_names_are_reported() {
        for key in ["\"a\\nb\"", "\"ty`pe\"", "\"`\"", "\"\""] {
            let err = load_err(&manifest_with(&format!("[build]\n{} = 1", key)));
            assert!(err.contains("unknown field"), "{key}: {err}");
        }
        assert_eq!(
            suggest_known_field("unknown field `a\nb`, expected `b`"),
            "unknown field `a\nb`, expected `b`"
        );
        assert_eq!(suggest_known_field("unknown field `x"), "unknown field `x");
        assert_eq!(
            suggest_known_field("unknown field `typ`, expected one of `type`, `lto`\nmore"),
            "unknown field `typ`, expected one of `type`, `lto` (did you mean `type`?)\nmore"
        );
    }

    #[test]
    fn test_runner_is_a_string_or_an_array() {
        let runner = |toml: &str| {
            let manifest = Manifest::from_str(&format!(
                "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[test]\n{toml}\n"
            ))
            .unwrap();
            manifest.test.unwrap().runner.unwrap()
        };
        let never = |_: &str| false;
        assert_eq!(
            runner("runner = \"valgrind --leak-check=full\"")
                .words(never)
                .unwrap(),
            ["valgrind", "--leak-check=full"]
        );
        assert_eq!(
            runner("runner = [\"valgrind\", \"--leak-check=full\"]")
                .words(never)
                .unwrap(),
            ["valgrind", "--leak-check=full"]
        );
        assert_eq!(
            runner("runner = \"valgrind\"").words(never).unwrap(),
            ["valgrind"]
        );
        assert!(runner("runner = \"\"").words(never).unwrap().is_empty());
        assert!(runner("runner = []").words(never).unwrap().is_empty());
        // Quotes keep whitespace; backslashes stay
        assert_eq!(
            runner(r#"runner = 'run "C:\my tools\x.exe" -q'"#)
                .words(never)
                .unwrap(),
            ["run", r"C:\my tools\x.exe", "-q"]
        );
        // A whole string that names a program is one program, as in beta.1
        let spaced = runner("runner = \"/opt/my tools/run\"");
        assert_eq!(
            spaced.words(|p| p == "/opt/my tools/run").unwrap(),
            ["/opt/my tools/run"]
        );
        assert_eq!(spaced.words(never).unwrap(), ["/opt/my", "tools/run"]);
        // Quotes are removed with or without whitespace; an open one is an error
        assert_eq!(
            runner("runner = \"'valgrind'\"").words(never).unwrap(),
            ["valgrind"]
        );
        let err = runner("runner = \"valgrind 'x\"").words(never).unwrap_err();
        assert!(err.contains("not closed"), "{err}");
        // A value of the wrong type says what is expected
        let err = Manifest::from_str(
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[test]\nrunner = 5\n",
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("a string, or an array of strings"), "{err}");
        // Serialized as written
        #[derive(Serialize)]
        struct Written {
            runner: TestRunner,
        }
        for (toml, written) in [
            ("runner = [\"a\", \"b\"]", "runner = [\"a\", \"b\"]\n"),
            ("runner = \"a b\"", "runner = \"a b\"\n"),
        ] {
            let runner = runner(toml);
            assert_eq!(toml::to_string(&Written { runner }).unwrap(), written);
        }
    }
}
