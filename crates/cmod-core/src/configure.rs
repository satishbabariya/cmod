//! Template substitution with CMake `configure_file` semantics (ADR 0003).
//!
//! [`render`] turns a header template into a header, given a map of
//! variables. It is a pure function: it reads nothing from the environment
//! and writes no files. It implements `configure_file` in its default mode,
//! without `@ONLY`, `ESCAPE_QUOTES` or `COPYONLY`, because that is the syntax
//! LLVM and most CMake projects already have.
//!
//! # What a template can say
//!
//! The template is processed one line at a time, as CMake does:
//!
//! - `#cmakedefine VAR rest` becomes `#define VAR rest` when `VAR` is true.
//!   Every `#cmakedefine` on the line, with the same spacing after `#` as
//!   the directive, becomes `#define`, and the line keeps its indentation and
//!   any text before the directive. When `VAR` is false the whole line becomes
//!   `/* #undef VAR */`.
//! - `#cmakedefine01 VAR rest` becomes `#define VAR rest 1` or
//!   `#define VAR rest 0`. The ` 1` or ` 0` goes at the end of the line.
//! - The directive may appear anywhere on a line, with spaces or tabs between
//!   `#` and `cmakedefine`. Its name is `[A-Za-z0-9_]+`. A line is checked for
//!   `#cmakedefine` first and only then for `#cmakedefine01`.
//! - `${VAR}` and `@VAR@` are replaced by the value of `VAR` everywhere,
//!   including the rest of a directive line. A name is `[A-Za-z0-9/_.+-]+`. An
//!   `@` that does not start a valid `@VAR@` is literal text, as are `$(`,
//!   `$<`, a lone `$` and a lone `}`. A backslash is literal text. Values are
//!   inserted as they are and never expanded again.
//!
//! # Values and truthiness
//!
//! A [`ConfigValue`] is a boolean, an integer or a string, the three forms a
//! `[configure]` table can hold. Its text is:
//!
//! - `true` → `1` and `false` → `0`. CMake has no boolean type; LLVM's CMake
//!   sets its flags to `1` and `0`, and its templates rely on it (for example
//!   `#cmakedefine LLVM_ON_UNIX ${LLVM_ON_UNIX}` must give
//!   `#define LLVM_ON_UNIX 1`).
//! - An integer → its decimal form.
//! - A string → itself.
//!
//! A value is false for `#cmakedefine` and `#cmakedefine01` when its text is
//! one of CMake's false constants ([`is_off`]): empty, `0`, `N`, `NO`, `OFF`,
//! `FALSE` or `IGNORE` in any case, or exactly `NOTFOUND` or anything ending
//! in `-NOTFOUND`. CMake compares the NOTFOUND forms case-sensitively, and so
//! does cmod, so `notfound` is true. Everything else is true, including `00`,
//! `0.0`, `-1` and ` OFF` with a leading space.
//!
//! # Where cmod differs from CMake
//!
//! - **An undefined variable is an error.** CMake treats it as false or empty.
//!   cmod refuses to render a template that names a variable the map does not
//!   define, and [`ConfigureError::MissingVariables`] lists every such name at
//!   once, sorted. A silently false `LLVM_ON_UNIX` is the bug ADR 0003 exists
//!   to prevent.
//! - **References are read from the whole template, whatever the values.**
//!   [`referenced_variables`] includes names in the rest of a `#cmakedefine`
//!   line, which CMake drops without reading when the variable is false. So
//!   the variables a template needs do not depend on their values.
//! - **Some syntax is rejected** ([`ConfigureError::Syntax`]): an empty `${}`,
//!   `$ENV{...}` and `$CACHE{...}` (a build must not read the environment),
//!   nested `${...${...}...}`, `$NAME{`, a character outside
//!   `[A-Za-z0-9/_.+-]` inside `${...}`, an unterminated `${`, and a directive
//!   without a name. CMake expands some of these and errors on others.
//!   `CMAKE_CURRENT_LIST_LINE` is an ordinary variable here.
//! - **Line endings follow the template.** CMake strips one `\r` from the end
//!   of each line and writes the platform's newline (or its `NEWLINE_STYLE`).
//!   cmod also strips it, then writes CRLF if the template's first line ends
//!   in CRLF and LF otherwise. That is what `NEWLINE_STYLE CRLF` or `UNIX`
//!   would write for the same template. Like CMake, every output line ends
//!   with a newline, including a last line that had none.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The value of a configure variable: `NAME = true | 42 | "text"`.
///
/// Any other TOML value (a float, an array, a table, a date) fails to
/// deserialize with "expected a boolean, integer or string".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ConfigValue {
    Bool(bool),
    Int(i64),
    Str(String),
}

impl ConfigValue {
    /// The text that replaces `${VAR}` and `@VAR@`. Booleans are `1` and `0`.
    pub fn to_text(&self) -> String {
        match self {
            ConfigValue::Bool(true) => "1".to_string(),
            ConfigValue::Bool(false) => "0".to_string(),
            ConfigValue::Int(n) => n.to_string(),
            ConfigValue::Str(s) => s.clone(),
        }
    }

    /// Whether `#cmakedefine` defines this variable: its text is not one of
    /// CMake's false constants (see [`is_off`]).
    pub fn is_true(&self) -> bool {
        match self {
            ConfigValue::Bool(b) => *b,
            ConfigValue::Int(n) => *n != 0,
            ConfigValue::Str(s) => !is_off(s),
        }
    }
}

/// What a configure value may be, for error messages.
pub const CONFIG_VALUE_EXPECTED: &str = "a boolean, integer or string";

impl<'de> Deserialize<'de> for ConfigValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = ConfigValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(CONFIG_VALUE_EXPECTED)
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<ConfigValue, E> {
                Ok(ConfigValue::Bool(v))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<ConfigValue, E> {
                Ok(ConfigValue::Int(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<ConfigValue, E> {
                i64::try_from(v)
                    .map(ConfigValue::Int)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Unsigned(v), &self))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<ConfigValue, E> {
                Ok(ConfigValue::Str(v.to_string()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<ConfigValue, E> {
                Ok(ConfigValue::Str(v))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl ConfigValue {
    /// The configure value a TOML value holds or, when it holds none, what
    /// kind of value it is ("a float", "an array", ...), for an error.
    pub fn from_toml(value: &toml::Value) -> Result<Self, &'static str> {
        match value {
            toml::Value::Boolean(b) => Ok(ConfigValue::Bool(*b)),
            toml::Value::Integer(n) => Ok(ConfigValue::Int(*n)),
            toml::Value::String(s) => Ok(ConfigValue::Str(s.clone())),
            toml::Value::Float(_) => Err("a float"),
            toml::Value::Array(_) => Err("an array"),
            toml::Value::Table(_) => Err("a table"),
            toml::Value::Datetime(_) => Err("a date-time"),
        }
    }
}

impl fmt::Display for ConfigValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

impl From<bool> for ConfigValue {
    fn from(b: bool) -> Self {
        ConfigValue::Bool(b)
    }
}

impl From<i64> for ConfigValue {
    fn from(n: i64) -> Self {
        ConfigValue::Int(n)
    }
}

impl From<&str> for ConfigValue {
    fn from(s: &str) -> Self {
        ConfigValue::Str(s.to_string())
    }
}

impl From<String> for ConfigValue {
    fn from(s: String) -> Self {
        ConfigValue::Str(s)
    }
}

/// CMake's test for a false constant (`cmValue::IsOff` on a defined value).
///
/// True for the empty string, for `0`, `N`, `NO`, `OFF`, `FALSE` and
/// `IGNORE` in any case, and for `NOTFOUND` or a `-NOTFOUND` suffix, which
/// CMake matches case-sensitively.
pub fn is_off(value: &str) -> bool {
    const OFF_WORDS: [&str; 7] = ["0", "N", "NO", "OFF", "FALSE", "IGNORE", ""];
    OFF_WORDS.iter().any(|w| value.eq_ignore_ascii_case(w))
        || value == "NOTFOUND"
        || value.ends_with("-NOTFOUND")
}

/// Why a template could not be rendered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigureError {
    /// The template names variables the map does not define. Sorted and
    /// deduplicated; every missing name is listed.
    #[error("{}", missing_message(.0))]
    MissingVariables(Vec<String>),

    /// The template has a construct cmod does not accept. `line` is 1-based.
    #[error("line {line}: {message}")]
    Syntax { line: usize, message: String },
}

fn missing_message(names: &[String]) -> String {
    let noun = if names.len() == 1 {
        "variable"
    } else {
        "variables"
    };
    format!("template uses undefined {noun}: {}", names.join(", "))
}

/// Render `template` with `vars`, as CMake's `configure_file` would, with
/// the differences listed in the module docs.
///
/// Syntax errors are reported first (the first one found), then every
/// undefined variable at once.
pub fn render(
    template: &str,
    vars: &BTreeMap<String, ConfigValue>,
) -> Result<String, ConfigureError> {
    let newline = newline_style(template);

    let mut lines = Vec::new();
    let mut referenced = BTreeSet::new();
    for (index, text) in template_lines(template).enumerate() {
        let syntax = |message: String| ConfigureError::Syntax {
            line: index + 1,
            message,
        };
        let directive = find_directive(text).map_err(syntax)?;
        let segments = scan(text).map_err(syntax)?;
        if let Some(d) = &directive {
            referenced.insert(d.name);
        }
        referenced.extend(segments.iter().filter_map(Segment::variable));
        lines.push((index, text, directive));
    }

    let missing: Vec<String> = referenced
        .into_iter()
        .filter(|name| !vars.contains_key(*name))
        .map(str::to_string)
        .collect();
    if !missing.is_empty() {
        return Err(ConfigureError::MissingVariables(missing));
    }

    let mut output = String::with_capacity(template.len());
    for (index, text, directive) in lines {
        let expand_line = |line: &str| {
            expand(line, vars).map_err(|message| ConfigureError::Syntax {
                line: index + 1,
                message,
            })
        };
        match directive {
            None => output.push_str(&expand_line(text)?),
            Some(d) => {
                let defined = vars.get(d.name).is_some_and(ConfigValue::is_true);
                match d.kind {
                    DirectiveKind::Define if defined => {
                        let line = text.replace(
                            &format!("#{}cmakedefine", d.indent),
                            &format!("#{}define", d.indent),
                        );
                        output.push_str(&expand_line(&line)?);
                    }
                    DirectiveKind::Define => {
                        output.push_str("/* #undef ");
                        output.push_str(d.name);
                        output.push_str(" */");
                    }
                    DirectiveKind::Define01 => {
                        let line = text.replace(
                            &format!("#{}cmakedefine01", d.indent),
                            &format!("#{}define", d.indent),
                        );
                        output.push_str(&expand_line(&line)?);
                        output.push_str(if defined { " 1" } else { " 0" });
                    }
                }
            }
        }
        output.push_str(newline);
    }
    Ok(output)
}

/// Every variable `template` references: `#cmakedefine` and
/// `#cmakedefine01` names, and every `${VAR}` and `@VAR@`, on every line.
///
/// A line with a syntax error contributes the names found before the error.
pub fn referenced_variables(template: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for text in template_lines(template) {
        if let Ok(Some(d)) = find_directive(text) {
            names.insert(d.name.to_string());
        }
        let (segments, _) = scan_partial(text);
        names.extend(
            segments
                .iter()
                .filter_map(Segment::variable)
                .map(str::to_string),
        );
    }
    names
}

/// The template's lines as CMake reads them: split on `\n`, one trailing
/// `\r` removed, and no empty line after a final `\n`.
fn template_lines(template: &str) -> impl Iterator<Item = &str> {
    let body = template.strip_suffix('\n').unwrap_or(template);
    let mut lines = body.split('\n');
    if template.is_empty() {
        // `"".split('\n')` yields one empty line; an empty file has none.
        lines.next();
    }
    lines.map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// CRLF if the template's first line ends in CRLF, LF otherwise.
fn newline_style(template: &str) -> &'static str {
    match template.find('\n') {
        Some(i) if template[..i].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectiveKind {
    Define,
    Define01,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Directive<'a> {
    kind: DirectiveKind,
    /// The spaces and tabs between `#` and `cmakedefine`.
    indent: &'a str,
    name: &'a str,
}

/// Find the directive on a line, as CMake's
/// `#([ \t]*)cmakedefine[ \t]+([A-Za-z_0-9]*)` and then the `cmakedefine01`
/// form would, leftmost match first.
fn find_directive(line: &str) -> Result<Option<Directive<'_>>, String> {
    for (kind, keyword) in [
        (DirectiveKind::Define, "cmakedefine"),
        (DirectiveKind::Define01, "cmakedefine01"),
    ] {
        if let Some(d) = match_directive(line, kind, keyword) {
            if d.name.is_empty() {
                return Err(format!("`#{keyword}` without a variable name"));
            }
            return Ok(Some(d));
        }
    }
    Ok(None)
}

fn match_directive<'a>(line: &'a str, kind: DirectiveKind, keyword: &str) -> Option<Directive<'a>> {
    let is_blank = |c: char| c == ' ' || c == '\t';
    line.match_indices('#').find_map(|(hash, _)| {
        let after_hash = &line[hash + 1..];
        let rest = after_hash.trim_start_matches(is_blank);
        let indent = &after_hash[..after_hash.len() - rest.len()];
        let rest = rest.strip_prefix(keyword)?;
        let name_start = rest.trim_start_matches(is_blank);
        if name_start.len() == rest.len() {
            return None; // `[ \t]+` needs at least one blank.
        }
        let name_len = name_start
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        Some(Directive {
            kind,
            indent,
            name: &name_start[..name_len],
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Segment<'a> {
    Text(&'a str),
    Var(&'a str),
}

impl<'a> Segment<'a> {
    fn variable(&self) -> Option<&'a str> {
        match self {
            Segment::Var(name) => Some(name),
            Segment::Text(_) => None,
        }
    }
}

/// A character CMake allows in a `${...}` or `@...@` name.
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'.' | b'+' | b'-')
}

fn scan(line: &str) -> Result<Vec<Segment<'_>>, String> {
    match scan_partial(line) {
        (segments, None) => Ok(segments),
        (_, Some(error)) => Err(error),
    }
}

/// Split a line into text and variable references, following CMake's
/// `ExpandVariablesInString` in `configure_file` mode. On a syntax error,
/// returns the segments before it and the error.
fn scan_partial(line: &str) -> (Vec<Segment<'_>>, Option<String>) {
    let bytes = line.as_bytes();
    let mut segments = Vec::new();
    let mut text_start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'$' => {
                let rest = &line[i + 1..];
                if rest.starts_with('{') {
                    let start = i + 2;
                    let end = start
                        + bytes[start..]
                            .iter()
                            .take_while(|b| is_name_byte(**b))
                            .count();
                    let error = match bytes.get(end) {
                        Some(b'}') if end > start => {
                            segments.push(Segment::Text(&line[text_start..i]));
                            segments.push(Segment::Var(&line[start..end]));
                            i = end + 1;
                            text_start = i;
                            continue;
                        }
                        Some(b'}') => "empty variable reference `${}`".to_string(),
                        None => format!("unterminated variable reference `{}`", &line[i..]),
                        Some(b'$') if starts_reference(&line[end + 1..]) => format!(
                            "nested variable references are not supported: `{}`",
                            &line[i..]
                        ),
                        Some(_) => {
                            let c = line[end..].chars().next().unwrap_or('?');
                            format!(
                                "invalid character '{c}' in variable reference `{}`",
                                &line[i..end + c.len_utf8()]
                            )
                        }
                    };
                    return (segments, Some(error));
                }
                if rest.starts_with("ENV{") || rest.starts_with("CACHE{") {
                    let kind = if rest.starts_with("ENV{") {
                        "ENV"
                    } else {
                        "CACHE"
                    };
                    return (
                        segments,
                        Some(format!(
                            "`${kind}{{...}}` is not supported; \
                             a configure variable must come from the manifest"
                        )),
                    );
                }
                let named = rest.bytes().take_while(|b| is_name_byte(*b)).count();
                if named > 0 && rest[named..].starts_with('{') {
                    return (
                        segments,
                        Some(format!(
                            "`${}{{...}}` is not supported; only `${{NAME}}` and `@NAME@` are",
                            &rest[..named]
                        )),
                    );
                }
                i += 1;
            }
            b'@' => {
                let start = i + 1;
                if let Some(len) = line[start..].find('@') {
                    let end = start + len;
                    if end > start && bytes[start..end].iter().all(|b| is_name_byte(*b)) {
                        segments.push(Segment::Text(&line[text_start..i]));
                        segments.push(Segment::Var(&line[start..end]));
                        i = end + 1;
                        text_start = i;
                        continue;
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    segments.push(Segment::Text(&line[text_start..]));
    (segments, None)
}

/// Whether `s` starts with `{`, `ENV{` or `CACHE{`, i.e. what follows a `$`
/// that opens a reference.
fn starts_reference(s: &str) -> bool {
    s.starts_with('{') || s.starts_with("ENV{") || s.starts_with("CACHE{")
}

/// Replace every `${VAR}` and `@VAR@` on a line with its value.
fn expand(line: &str, vars: &BTreeMap<String, ConfigValue>) -> Result<String, String> {
    let mut out = String::with_capacity(line.len());
    for segment in scan(line)? {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Var(name) => match vars.get(name) {
                Some(value) => out.push_str(&value.to_text()),
                // `render` checks every reference before expanding.
                None => return Err(format!("undefined variable `{name}`")),
            },
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, ConfigValue)]) -> BTreeMap<String, ConfigValue> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn missing_variables_are_listed_together_sorted_and_deduplicated() {
        let template = "\
#cmakedefine BETA
#define X ${ALPHA} @ALPHA@
#cmakedefine01 DELTA
#cmakedefine OFF ${ECHO}
#define Y @CHARLIE@ ${ALPHA}
#cmakedefine OFF @ECHO@
";
        let err = render(template, &vars(&[("OFF", false.into())])).unwrap_err();
        assert_eq!(
            err,
            ConfigureError::MissingVariables(
                ["ALPHA", "BETA", "CHARLIE", "DELTA", "ECHO"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            )
        );
        assert_eq!(
            err.to_string(),
            "template uses undefined variables: ALPHA, BETA, CHARLIE, DELTA, ECHO"
        );
    }

    #[test]
    fn missing_variable_in_dropped_rest_of_false_cmakedefine_is_an_error() {
        // CMake drops the rest of a false `#cmakedefine` line unread; cmod
        // still requires its variables so the requirement does not depend on
        // values.
        let template = "#cmakedefine OFF ${ONLY_HERE}\n";
        let err = render(template, &vars(&[("OFF", false.into())])).unwrap_err();
        assert_eq!(
            err.to_string(),
            "template uses undefined variable: ONLY_HERE"
        );
    }

    #[test]
    fn syntax_errors_are_reported_before_missing_variables() {
        let template = "${UNDEFINED}\n#define X ${BROKEN\n";
        let err = render(template, &BTreeMap::new()).unwrap_err();
        assert_eq!(
            err,
            ConfigureError::Syntax {
                line: 2,
                message: "unterminated variable reference `${BROKEN`".to_string()
            }
        );
        assert_eq!(
            err.to_string(),
            "line 2: unterminated variable reference `${BROKEN`"
        );
    }

    #[test]
    fn rejected_syntax() {
        let cases = [
            ("${}", "empty variable reference `${}`"),
            (
                "${A B}",
                "invalid character ' ' in variable reference `${A `",
            ),
            (
                "${A@B@}",
                "invalid character '@' in variable reference `${A@`",
            ),
            (
                "${A\\B}",
                "invalid character '\\' in variable reference `${A\\`",
            ),
            (
                "${A$B}",
                "invalid character '$' in variable reference `${A$`",
            ),
            (
                "${A${B}}",
                "nested variable references are not supported: `${A${B}}`",
            ),
            (
                "${$ENV{B}}",
                "nested variable references are not supported: `${$ENV{B}}`",
            ),
            (
                "$ENV{HOME}",
                "`$ENV{...}` is not supported; a configure variable must come from the manifest",
            ),
            (
                "$CACHE{X}",
                "`$CACHE{...}` is not supported; a configure variable must come from the manifest",
            ),
            (
                "$FOO{x}",
                "`$FOO{...}` is not supported; only `${NAME}` and `@NAME@` are",
            ),
            ("#cmakedefine (x)", "`#cmakedefine` without a variable name"),
            (
                "/* #cmakedefine01 */",
                "`#cmakedefine01` without a variable name",
            ),
        ];
        for (template, message) in cases {
            assert_eq!(
                render(template, &BTreeMap::new()),
                Err(ConfigureError::Syntax {
                    line: 1,
                    message: message.to_string()
                }),
                "template: {template}"
            );
        }
    }

    #[test]
    fn referenced_variables_covers_directives_and_substitutions() {
        let template = "\
#cmakedefine ON_A rest ${IN_REST}
  #  cmakedefine01 D01
#define S \"${STR}\" @AT.NAME-x/y+z@
/* mail foo@example.com, @ NOT@, @@TWICE@, $notvar $(MAKE) $<GENEX> } */
#cmakedefine01 MIX_A #cmakedefine MIX_B
#cmakedefineX not_a_directive ${AFTER}
";
        assert_eq!(
            referenced_variables(template),
            names(&[
                "AFTER",
                "AT.NAME-x/y+z",
                "D01",
                "IN_REST",
                "MIX_B",
                "ON_A",
                "STR",
                "TWICE",
            ])
        );
    }

    #[test]
    fn referenced_variables_keeps_names_before_a_syntax_error() {
        assert_eq!(
            referenced_variables("${A} @B@ ${C\n${D}\n"),
            names(&["A", "B", "D"])
        );
    }

    #[test]
    fn empty_template_renders_empty() {
        assert_eq!(render("", &BTreeMap::new()).unwrap(), "");
        assert!(referenced_variables("").is_empty());
    }

    #[test]
    fn newlines_follow_cmake_line_reading() {
        let none = BTreeMap::new();
        assert_eq!(render("a", &none).unwrap(), "a\n");
        assert_eq!(render("a\n", &none).unwrap(), "a\n");
        assert_eq!(render("a\n\n", &none).unwrap(), "a\n\n");
        assert_eq!(render("\n", &none).unwrap(), "\n");
        assert_eq!(render("a\r\nb", &none).unwrap(), "a\r\nb\r\n");
        // The first line decides; every line gets that newline.
        assert_eq!(render("a\r\nb\nc\r\n", &none).unwrap(), "a\r\nb\r\nc\r\n");
        assert_eq!(render("a\nb\r\n", &none).unwrap(), "a\nb\n");
        // Only a trailing `\r` is a line ending.
        assert_eq!(render("a\rb\n", &none).unwrap(), "a\rb\n");
    }

    #[test]
    fn values_are_not_expanded_again() {
        let v = vars(&[
            ("A", "${B} @B@ #cmakedefine B".into()),
            ("B", "no".into()),
            ("ON", true.into()),
        ]);
        assert_eq!(
            render("#cmakedefine ON ${A}\n", &v).unwrap(),
            "#define ON ${B} @B@ #cmakedefine B\n"
        );
    }

    #[test]
    fn value_text_and_truthiness() {
        assert_eq!(ConfigValue::Bool(true).to_text(), "1");
        assert_eq!(ConfigValue::Bool(false).to_text(), "0");
        assert_eq!(ConfigValue::Int(-3).to_text(), "-3");
        assert_eq!(ConfigValue::from("x").to_string(), "x");

        for off in [
            "",
            "0",
            "n",
            "N",
            "no",
            "No",
            "NO",
            "off",
            "OFF",
            "false",
            "False",
            "FALSE",
            "ignore",
            "IGNORE",
            "NOTFOUND",
            "-NOTFOUND",
            "FOO-NOTFOUND",
            "foo-NOTFOUND",
        ] {
            assert!(is_off(off), "{off:?} should be off");
            assert!(!ConfigValue::from(off).is_true(), "{off:?}");
        }
        for on in [
            "1",
            "y",
            "Y",
            "yes",
            "on",
            "true",
            "00",
            "0.0",
            "-1",
            " OFF",
            "OFF ",
            "OFFX",
            "nope",
            "notfound",
            "NotFound",
            "foo-notfound",
            "abc",
        ] {
            assert!(!is_off(on), "{on:?} should be on");
            assert!(ConfigValue::from(on).is_true(), "{on:?}");
        }
        assert!(ConfigValue::Bool(true).is_true());
        assert!(!ConfigValue::Bool(false).is_true());
        assert!(!ConfigValue::Int(0).is_true());
        assert!(ConfigValue::Int(2).is_true());
        assert!(ConfigValue::Int(-1).is_true());
    }

    #[test]
    fn values_deserialize_from_toml_untagged() {
        let parsed: BTreeMap<String, ConfigValue> =
            toml::from_str("A = true\nB = 42\nC = \"text\"\nD = -1\n").unwrap();
        assert_eq!(
            parsed,
            vars(&[
                ("A", true.into()),
                ("B", 42i64.into()),
                ("C", "text".into()),
                ("D", (-1i64).into()),
            ])
        );
        for bad in [
            "F = 1.5\n",
            "L = [1]\n",
            "T = { a = 1 }\n",
            "D = 1979-05-27\n",
        ] {
            let err = toml::from_str::<BTreeMap<String, ConfigValue>>(bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains("expected a boolean, integer or string"),
                "{bad}: {err}"
            );
        }
    }
}
