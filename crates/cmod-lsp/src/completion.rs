//! Module-aware code completion for the LSP server.
//!
//! Provides completions for:
//! - `import` statements (module names from dependency graph)
//! - Module partition references
//! - cmod.toml dependency names
//! - C++ keywords in module contexts

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::modules::{module_name, ModuleIndex};

/// Completion provider for cmod LSP.
#[derive(Default)]
pub struct CompletionProvider {
    /// The modules the project can import.
    modules: Arc<ModuleIndex>,
}

impl CompletionProvider {
    pub fn new(modules: Arc<ModuleIndex>) -> Self {
        CompletionProvider { modules }
    }

    /// Provide completions at a given position in a document.
    pub fn complete(&self, content: &str, line: usize, character: usize) -> Vec<Value> {
        let lines: Vec<&str> = content.lines().collect();
        let current_line = match lines.get(line) {
            Some(l) => *l,
            None => return Vec::new(),
        };

        let byte_offset = utf16_offset_to_byte_offset(current_line, character);
        let prefix = &current_line[..byte_offset];

        // Import statement completion
        if let Some(start) = import_name_start(prefix) {
            return self.complete_import(content, line, current_line, start, byte_offset);
        }

        // export module completion
        if prefix.trim_start().starts_with("export module") {
            return self.complete_module_declaration(prefix);
        }

        // General C++ module keywords
        if self.is_module_context(content) {
            return self.complete_module_keywords(prefix);
        }

        Vec::new()
    }

    /// Complete the name of an import: `current_line[start..cursor]` is what
    /// is typed of it.
    ///
    /// A partition is imported as `import :part;`, and only within its own
    /// module, so only that module's are offered.
    fn complete_import(
        &self,
        content: &str,
        line: usize,
        current_line: &str,
        start: usize,
        cursor: usize,
    ) -> Vec<Value> {
        let typed = &current_line[start..cursor];
        // The edit replaces the whole name, as an editor's own idea of the
        // word at the cursor may end at a `.` or a `:`.
        let rest = &current_line[cursor..];
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':')))
            .unwrap_or(rest.len());
        let semicolon = if rest[end..].trim_start().starts_with(';') {
            ""
        } else {
            ";"
        };
        let range = serde_json::json!({
            "start": { "line": line, "character": utf16_len(&current_line[..start]) },
            "end": { "line": line, "character": utf16_len(&current_line[..cursor + end]) },
        });
        let item = |name: &str, detail: &str| {
            serde_json::json!({
                "label": name,
                "kind": 9, // Module
                "detail": detail,
                "textEdit": { "range": range, "newText": format!("{name}{semicolon}") },
            })
        };

        let declared = module_name(content);
        let own_module = declared.as_deref().and_then(|name| name.split(':').next());
        let mut items = Vec::new();
        for module in self.modules.offered() {
            if Some(module.name.as_str()) == own_module {
                for partition in &module.partitions {
                    let name = format!(":{partition}");
                    let itself = declared.as_deref() == Some(&format!("{}{name}", module.name));
                    if name.starts_with(typed) && !itself {
                        items.push(item(&name, "Module partition"));
                    }
                }
            } else if module.name.starts_with(typed) {
                let description = module.description.as_deref();
                let mut offer = item(&module.name, description.unwrap_or("C++ module"));
                offer["documentation"] = serde_json::json!({
                    "kind": "markdown",
                    "value": format!(
                        "**Module:** `{}`\n\n{}{}",
                        module.name,
                        if module.is_local { "Local module\n" } else { "" },
                        description.unwrap_or(""),
                    ),
                });
                items.push(offer);
            }
        }
        for name in ["std", "std.compat"] {
            if name.starts_with(typed) {
                items.push(item(name, "C++ Standard Library module"));
            }
        }
        items
    }

    fn complete_module_declaration(&self, _prefix: &str) -> Vec<Value> {
        let mut items = Vec::new();

        // Prefer the module name the manifest gives, the first in the index.
        if let Some(local_mod) = self.modules.offered().iter().find(|m| m.is_local) {
            items.push(serde_json::json!({
                "label": &local_mod.name,
                "kind": 9,
                "detail": "Local module name (from cmod.toml)",
                "insertText": format!("{};", local_mod.name),
            }));
        } else if let Some(root) = self.modules.root() {
            // Fallback: derive from directory name.
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "my_module".to_string());

            items.push(serde_json::json!({
                "label": format!("local.{}", name),
                "kind": 9,
                "detail": "Local module name",
                "insertText": format!("local.{};", name),
            }));
        }

        items
    }

    fn complete_module_keywords(&self, prefix: &str) -> Vec<Value> {
        let keywords = [
            ("export module", "Declare a module interface"),
            ("export import", "Re-export an imported module"),
            ("import", "Import a module"),
            ("module", "Begin module implementation"),
            ("export", "Export a declaration"),
            ("module :private", "Begin private module fragment"),
        ];

        let trimmed = prefix.trim_start();
        keywords
            .iter()
            .filter(|(kw, _)| kw.starts_with(trimmed) || trimmed.is_empty())
            .map(|(kw, desc)| {
                serde_json::json!({
                    "label": kw,
                    "kind": 14, // Keyword
                    "detail": desc,
                    "insertText": kw,
                })
            })
            .collect()
    }

    fn is_module_context(&self, content: &str) -> bool {
        content.contains("export module")
            || content.contains("import")
            || content.contains("module;")
    }
}

/// Find all source files that import `module_name` by scanning on disk.
///
/// Returns `(file_path, line_number)` pairs.
pub fn find_importers(module_name: &str, root: &std::path::Path) -> Vec<(PathBuf, u32)> {
    let manifest_path = root.join("cmod.toml");
    let content = match std::fs::read_to_string(&manifest_path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let manifest = match cmod_core::manifest::Manifest::from_str(&content) {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };

    // Outside a build: the default context's settings.
    let build = match manifest.default_build() {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };
    let sources = match cmod_build::runner::discover_build_sources(root, &build) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let mut results = Vec::new();
    for source in &sources {
        if let Ok(content) = std::fs::read_to_string(source) {
            for (line_num, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                // Handle optional "export" prefix: "export import foo;"
                let after_export = trimmed
                    .strip_prefix("export")
                    .map(|s| s.trim())
                    .unwrap_or(trimmed);
                if let Some(after_import) = after_export.strip_prefix("import") {
                    let name = after_import.trim().trim_end_matches(';').trim();
                    if name == module_name {
                        results.push((source.clone(), line_num as u32));
                    }
                }
            }
        }
    }

    results
}

/// Convert an LSP UTF-16 code-unit offset into a byte offset within a UTF-8 string.
///
/// Returns `s.len()` when `utf16_offset` is at or past the end of the string,
/// and always lands on a valid UTF-8 char boundary.
fn utf16_offset_to_byte_offset(s: &str, utf16_offset: usize) -> usize {
    let mut utf16_count = 0;
    for (byte_idx, ch) in s.char_indices() {
        if utf16_count >= utf16_offset {
            return byte_idx;
        }
        utf16_count += ch.len_utf16();
    }
    s.len()
}

/// The length of `s` in UTF-16 code units, which LSP positions count.
fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// Where the imported name starts in `prefix`, a line up to the cursor,
/// when it is an `import` or `export import` with a space after it.
fn import_name_start(prefix: &str) -> Option<usize> {
    let line = prefix.trim_start();
    let line = match line.strip_prefix("export") {
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => line,
    };
    let rest = line.strip_prefix("import")?;
    rest.starts_with(char::is_whitespace)
        .then(|| prefix.len() - rest.trim_start().len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project in `dir` whose files are `files`.
    fn project(dir: &std::path::Path, files: &[(&str, &str)]) -> CompletionProvider {
        for (path, content) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let modules = Arc::new(ModuleIndex::new());
        modules.set_root(dir.to_path_buf());
        CompletionProvider::new(modules)
    }

    const FILES: &[(&str, &str)] = &[
        (
            "cmod.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [module]\nname = \"local.app\"\nroot = \"src/lib.cppm\"\n\n\
             [dependencies]\n\"github.com/acme/maths\" = \"^1\"\n",
        ),
        ("src/lib.cppm", "export module local.app;\n"),
        ("src/part.cppm", "export module local.app:part;\n"),
        (
            "build/deps/github.com_acme_maths/cmod.toml",
            "[package]\nname = \"maths\"\nversion = \"1.0.0\"\n",
        ),
        (
            "build/deps/github.com_acme_maths/src/vec.cppm",
            "export module sm.vec;\n",
        ),
        (
            "build/deps/github.com_acme_maths/src/vec_impl.cppm",
            "export module sm.vec:impl;\n",
        ),
    ];

    /// What each item of a completion at the end of `content` makes of its
    /// last line.
    fn completed(provider: &CompletionProvider, content: &str) -> Vec<String> {
        completed_at(provider, content, content.lines().last().unwrap().len())
    }

    fn completed_at(provider: &CompletionProvider, content: &str, character: usize) -> Vec<String> {
        let line = content.lines().count() - 1;
        let text = content.lines().last().unwrap();
        let items = provider.complete(content, line, character);
        items
            .iter()
            .map(|item| {
                let edit = &item["textEdit"];
                let at = |end: &str| edit["range"][end]["character"].as_u64().unwrap() as usize;
                assert_eq!(edit["range"]["start"]["line"], line);
                format!(
                    "{}{}{}",
                    &text[..at("start")],
                    edit["newText"].as_str().unwrap(),
                    &text[at("end")..]
                )
            })
            .collect()
    }

    /// A dependency's modules are offered by the names its sources declare,
    /// never its `cmod.toml` key, which no import can name.
    #[test]
    fn test_complete_import_offers_what_can_be_imported() {
        let tmp = tempfile::tempdir().unwrap();
        let provider = project(tmp.path(), FILES);
        assert_eq!(
            completed(&provider, "int x;\nimport "),
            [
                "import local.app;",
                "import sm.vec;",
                "import std;",
                "import std.compat;"
            ]
        );
        assert_eq!(
            completed(&provider, "export import sm"),
            ["export import sm.vec;"]
        );
        assert!(completed(&provider, "import zlib").is_empty());
    }

    /// The edit replaces the whole name, across the dots an editor splits
    /// words at, and adds no second semicolon.
    #[test]
    fn test_complete_import_replaces_the_whole_name() {
        let tmp = tempfile::tempdir().unwrap();
        let provider = project(tmp.path(), FILES);
        assert_eq!(completed(&provider, "import sm."), ["import sm.vec;"]);
        assert_eq!(
            completed_at(&provider, "import sm.ma; // maths", 10),
            ["import sm.vec; // maths"]
        );
    }

    /// A partition can only be imported as `:part`, within its module.
    #[test]
    fn test_complete_partitions_within_their_module() {
        let tmp = tempfile::tempdir().unwrap();
        let provider = project(tmp.path(), FILES);
        assert_eq!(
            completed(&provider, "export module local.app;\nimport :"),
            ["import :part;"]
        );
        // Neither its own partition nor its own module
        assert_eq!(
            completed(&provider, "export module local.app:part;\nimport "),
            ["import sm.vec;", "import std;", "import std.compat;"]
        );
        assert!(completed(&provider, "export module other;\nimport :").is_empty());
    }

    #[test]
    fn test_complete_std_modules() {
        let provider = CompletionProvider::default();
        let items = provider.complete("import ", 0, 7);
        let labels: Vec<&str> = items
            .iter()
            .filter_map(|i| i.get("label").and_then(|l| l.as_str()))
            .collect();
        assert!(labels.contains(&"std"));
        assert!(labels.contains(&"std.compat"));
    }

    #[test]
    fn test_complete_module_keywords() {
        let provider = CompletionProvider::default();
        let content = "export module test;\nimport std;\n\n";
        let items = provider.complete(content, 2, 0);
        assert!(!items.is_empty());
    }

    #[test]
    fn test_find_importers() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("cmod.toml"),
            "[package]\nname = \"test\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("src").join("lib.cppm"),
            "export module mylib;\n",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("src").join("user.cppm"),
            "import mylib;\nint main() {}\n",
        )
        .unwrap();

        let importers = find_importers("mylib", tmp.path());
        assert_eq!(importers.len(), 1);
        assert_eq!(importers[0].1, 0); // Line 0
    }
}
