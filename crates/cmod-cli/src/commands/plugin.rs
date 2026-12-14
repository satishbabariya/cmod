use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::shell::Shell;

use super::plugin_sandbox::{load_plugin_manifest, parse_capabilities, PluginSandbox};

/// A plugin definition from `[plugins]` in cmod.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDef {
    pub name: String,
    pub path: PathBuf,
    pub capabilities: Vec<String>,
}

/// A message sent to a plugin via stdin.
#[derive(Debug, Serialize)]
pub struct PluginRequest {
    pub action: String,
    pub project_root: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, String>,
}

/// A response from a plugin via stdout.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct PluginResponse {
    pub status: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

/// Run `cmod plugin list` — list discovered plugins.
pub fn list(shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = super::common::load_config(&cwd, shell)?;

    let plugins = discover_plugins(&config);

    if plugins.is_empty() {
        shell.status("Plugins", "no plugins configured");
        shell.note("add plugins in cmod.toml under [plugins]");
        return Ok(());
    }

    shell.status("Plugins", format!("{} plugin(s) configured", plugins.len()));
    for plugin in &plugins {
        shell.status(
            "Plugin",
            format!("{} ({})", plugin.name, plugin.path.display()),
        );
        if !plugin.capabilities.is_empty() {
            shell.verbose("Capabilities", plugin.capabilities.join(", "));
        }
    }

    Ok(())
}

/// Parse plugin arguments from `key=value` pairs into a BTreeMap.
///
/// Arguments without `=` are treated as positional: `arg0`, `arg1`, etc.
fn parse_plugin_args(raw_args: &[String]) -> BTreeMap<String, String> {
    let mut args = BTreeMap::new();
    let mut positional_index = 0u32;
    for arg in raw_args {
        if let Some((key, value)) = arg.split_once('=') {
            args.insert(key.to_string(), value.to_string());
        } else {
            args.insert(format!("arg{}", positional_index), arg.clone());
            positional_index += 1;
        }
    }
    args
}

/// Run `cmod plugin run <name>` — execute a plugin.
pub fn run_plugin(name: &str, raw_args: &[String], shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = super::common::load_config(&cwd, shell)?;

    let plugins = discover_plugins(&config);
    let plugin = plugins
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| CmodError::BuildFailed {
            reason: format!("plugin '{}' not found", name),
        })?;

    let entry = find_plugin_entry(&config.root, plugin)?;

    // Load plugin manifest and enforce sandbox capabilities
    let sandbox = if plugin.path.join("plugin.toml").exists() {
        match load_plugin_manifest(&plugin.path) {
            Ok(manifest) => {
                // Check min_cmod_version compatibility
                if let Some(ref min_ver) = manifest.plugin.min_cmod_version {
                    let mut current = semver::Version::parse(env!("CARGO_PKG_VERSION"))
                        .unwrap_or_else(|_| semver::Version::new(0, 0, 0));
                    // Strip pre-release so 0.1.0-alpha.1 satisfies >=0.1.0
                    current.pre = semver::Prerelease::EMPTY;
                    if let Ok(required) = semver::VersionReq::parse(&format!(">={}", min_ver)) {
                        if !required.matches(&current) {
                            return Err(CmodError::Other(format!(
                                "plugin '{}' requires cmod >= {}, but current version is {}",
                                name, min_ver, current,
                            )));
                        }
                    }
                }

                let (capabilities, unknown) = parse_capabilities(&manifest.capabilities);
                if !unknown.is_empty() {
                    shell.warn(format!(
                        "plugin '{}' requests unknown capabilities: {}",
                        name,
                        unknown.join(", "),
                    ));
                }

                let sandbox =
                    PluginSandbox::new(capabilities, config.root.clone(), manifest.limits.clone());

                // Check signature policy
                let sig_policy = config
                    .manifest
                    .security
                    .as_ref()
                    .and_then(|s| s.signature_policy.as_deref())
                    .unwrap_or("none");

                let is_signed = super::plugin_sandbox::verify_plugin_signature(
                    &plugin.path,
                    config.manifest.security.as_ref(),
                )
                .unwrap_or(false);

                match sig_policy {
                    "require" if !is_signed => {
                        return Err(CmodError::SecurityViolation {
                            reason: format!(
                                "plugin '{}' is unsigned but signature_policy = \"require\"",
                                name,
                            ),
                        });
                    }
                    "warn" if !is_signed => {
                        shell.warn(format!(
                            "plugin '{}' is unsigned (signature_policy = \"warn\")",
                            name,
                        ));
                    }
                    _ => {}
                }

                // Verify execute capability
                sandbox.check_execute()?;

                shell.verbose(
                    "Sandbox",
                    format!(
                        "plugin '{}' granted {} capabilities (timeout: {}s)",
                        name,
                        manifest.capabilities.len(),
                        manifest.limits.timeout_secs,
                    ),
                );

                Some((sandbox, manifest.limits))
            }
            Err(e) => {
                shell.verbose("Sandbox", format!("could not load plugin manifest: {}", e));
                None
            }
        }
    } else {
        None
    };

    shell.verbose("Running", format!("{} ({})", plugin.name, entry.display()));

    let request = PluginRequest {
        action: "run".to_string(),
        project_root: config.root.to_string_lossy().to_string(),
        args: parse_plugin_args(raw_args),
    };

    let request_json = serde_json::to_string(&request).map_err(|e| CmodError::BuildFailed {
        reason: format!("failed to serialize plugin request: {}", e),
    })?;

    let mut child = std::process::Command::new(&entry)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .current_dir(&config.root)
        .spawn()
        .map_err(|e| CmodError::BuildFailed {
            reason: format!("failed to launch plugin '{}': {}", name, e),
        })?;

    // Send request
    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "{}", request_json).ok();
    }

    // Read response
    if let Some(stdout) = child.stdout.take() {
        let reader = std::io::BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(resp) = serde_json::from_str::<PluginResponse>(&line) {
                if let Some(msg) = resp.message {
                    shell.verbose(&plugin.name, msg);
                }
            } else {
                shell.verbose(&plugin.name, &line);
            }
        }
    }

    let status = if let Some((_, ref limits)) = sandbox {
        if limits.timeout_secs > 0 {
            let timeout = std::time::Duration::from_secs(limits.timeout_secs);
            let start = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(s)) => break s,
                    Ok(None) => {
                        if start.elapsed() > timeout {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err(CmodError::BuildFailed {
                                reason: format!(
                                    "plugin '{}' exceeded timeout of {}s",
                                    name, limits.timeout_secs,
                                ),
                            });
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    Err(e) => {
                        return Err(CmodError::BuildFailed {
                            reason: format!("plugin '{}' failed: {}", name, e),
                        });
                    }
                }
            }
        } else {
            child.wait().map_err(|e| CmodError::BuildFailed {
                reason: format!("plugin '{}' failed: {}", name, e),
            })?
        }
    } else {
        child.wait().map_err(|e| CmodError::BuildFailed {
            reason: format!("plugin '{}' failed: {}", name, e),
        })?
    };

    if !status.success() {
        return Err(CmodError::BuildFailed {
            reason: format!(
                "plugin '{}' exited with code {}",
                name,
                status.code().unwrap_or(-1)
            ),
        });
    }

    Ok(())
}

/// Discover plugins from the manifest and local plugin directory.
fn discover_plugins(config: &Config) -> Vec<PluginDef> {
    let mut plugins = discover_plugins_in(&config.root);

    // Also discover plugins declared in [plugins] section of cmod.toml
    if let Some(ref manifest_plugins) = config.manifest.plugins {
        for (name, entry) in manifest_plugins {
            // Skip if already discovered from .cmod/plugins/
            if plugins.iter().any(|p| p.name == *name) {
                continue;
            }
            let path = entry
                .path
                .clone()
                .unwrap_or_else(|| config.root.join(".cmod").join("plugins").join(name));
            plugins.push(PluginDef {
                name: name.clone(),
                path,
                capabilities: entry.capabilities.clone(),
            });
        }
    }

    plugins
}

/// Discover plugins from a given root directory.
fn discover_plugins_in(root: &std::path::Path) -> Vec<PluginDef> {
    let mut plugins = Vec::new();

    let plugin_dir = root.join(".cmod").join("plugins");
    if plugin_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&plugin_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let manifest = path.join("plugin.toml");
                if manifest.exists() {
                    if let Ok(content) = std::fs::read_to_string(&manifest) {
                        if let Ok(table) = content.parse::<toml::Table>() {
                            if let Some(plugin_section) = table.get("plugin") {
                                let name = plugin_section
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("unknown")
                                    .to_string();
                                let capabilities = plugin_section
                                    .get("capabilities")
                                    .and_then(|v| v.as_array())
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                plugins.push(PluginDef {
                                    name,
                                    path: path.clone(),
                                    capabilities,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    plugins
}

/// Find the entry point executable for a plugin.
fn find_plugin_entry(root: &std::path::Path, plugin: &PluginDef) -> Result<PathBuf, CmodError> {
    let abs_path = if plugin.path.is_relative() {
        root.join(&plugin.path)
    } else {
        plugin.path.clone()
    };

    // Check for bin/<name> or entry field in plugin.toml
    let candidates = [
        abs_path.join("bin").join(&plugin.name),
        abs_path.join(&plugin.name),
        abs_path.join("entry"),
    ];

    for candidate in &candidates {
        if candidate.exists() {
            return Ok(candidate.clone());
        }
    }

    Err(CmodError::BuildFailed {
        reason: format!(
            "no entry point found for plugin '{}' in {}",
            plugin.name,
            abs_path.display()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_discover_plugins_empty() {
        let tmp = TempDir::new().unwrap();
        let plugins = discover_plugins_in(tmp.path());
        assert!(plugins.is_empty());
    }

    #[test]
    fn test_discover_plugins_with_dir() {
        let tmp = TempDir::new().unwrap();
        let plugin_dir = tmp.path().join(".cmod/plugins/myfuzz");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.toml"),
            "[plugin]\nname = \"myfuzz\"\ncapabilities = [\"cli\"]\n",
        )
        .unwrap();

        let plugins = discover_plugins_in(tmp.path());
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "myfuzz");
        assert_eq!(plugins[0].capabilities, vec!["cli"]);
    }

    #[test]
    fn test_plugin_request_serialization() {
        let req = PluginRequest {
            action: "run".to_string(),
            project_root: "/tmp/test".to_string(),
            args: BTreeMap::new(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"action\":\"run\""));
    }

    #[test]
    fn test_parse_plugin_args_key_value() {
        let raw = vec!["greeting=hello".to_string(), "target=world".to_string()];
        let args = parse_plugin_args(&raw);
        assert_eq!(args.get("greeting").unwrap(), "hello");
        assert_eq!(args.get("target").unwrap(), "world");
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn test_parse_plugin_args_positional() {
        let raw = vec![
            "hello".to_string(),
            "key=val".to_string(),
            "world".to_string(),
        ];
        let args = parse_plugin_args(&raw);
        assert_eq!(args.get("arg0").unwrap(), "hello");
        assert_eq!(args.get("key").unwrap(), "val");
        assert_eq!(args.get("arg1").unwrap(), "world");
        assert_eq!(args.len(), 3);
    }

    #[test]
    fn test_plugin_request_serialization_with_args() {
        let mut args = BTreeMap::new();
        args.insert("greeting".to_string(), "hello".to_string());
        let req = PluginRequest {
            action: "run".to_string(),
            project_root: "/tmp/test".to_string(),
            args,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"greeting\":\"hello\""));
    }
}
