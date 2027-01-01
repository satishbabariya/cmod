use std::collections::BTreeMap;
use std::path::PathBuf;

use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::{Dependency, DetailedDependency, Manifest};
use cmod_core::shell::Shell;
use cmod_resolver::Resolver;

/// Run `cmod add <dep>` — add a dependency, to `[dev-dependencies]` with
/// `dev` (#302).
///
/// Adding re-resolves with the lock: when that changes code run at build
/// time (ADR 0006 section 9), neither the manifest nor the lock is written
/// unless `allow_build_tools`.
#[allow(clippy::too_many_arguments)]
pub fn run(
    dep: String,
    git: Option<String>,
    branch: Option<String>,
    rev: Option<String>,
    path: Option<String>,
    features: Vec<String>,
    dev: bool,
    allow_build_tools: bool,
    _locked: bool,
    offline: bool,
    shell: &Shell,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;

    // Validate the dependency specifier is not empty
    let trimmed = dep.trim();
    if trimmed.is_empty() || trimmed == "@" {
        return Err(CmodError::Other(
            "dependency specifier cannot be empty".to_string(),
        ));
    }

    // Parse the dep specifier: "github.com/fmtlib/fmt@^10.2" or "github.com/fmtlib/fmt"
    let (dep_key, version_constraint) = parse_dep_specifier(&dep);

    // Check if dependency already exists
    let mut previous = None;
    if let Some(existing) = declared(&mut config.manifest, dev).get(&dep_key) {
        let new_version = version_constraint.as_deref();
        let existing_version = existing.version_req();

        if new_version.is_some() && new_version != existing_version {
            shell.warn(format!(
                "dependency '{}' already exists with version '{}', updating to '{}'",
                dep_key,
                existing_version.unwrap_or("*"),
                new_version.unwrap_or("*")
            ));
            // Remove the old entry so resolver can re-add
            previous = declared(&mut config.manifest, dev).remove(&dep_key);
        } else {
            shell.status(
                "Unchanged",
                format!(
                    "dependency '{}' (version: {})",
                    dep_key,
                    existing_version.unwrap_or("*")
                ),
            );
            return Ok(());
        }
    }

    // Build the Dependency object. A new version for a dependency given as
    // a table keeps its source and settings unless others are given.
    let new_source = path.is_some() || git.is_some() || branch.is_some() || rev.is_some();
    let dependency = if let Some(Dependency::Detailed(mut kept)) = previous.filter(|_| !new_source)
    {
        kept.version = version_constraint;
        for feature in features {
            if !kept.features.contains(&feature) {
                kept.features.push(feature);
            }
        }
        Dependency::Detailed(kept)
    } else if path.is_some()
        || git.is_some()
        || branch.is_some()
        || rev.is_some()
        || !features.is_empty()
    {
        Dependency::Detailed(DetailedDependency {
            version: version_constraint,
            git,
            branch,
            rev,
            tag: None,
            path: path.map(PathBuf::from),
            features,
            optional: false,
            default_features: true,
            workspace: false,
        })
    } else if let Some(ver) = version_constraint {
        Dependency::Simple(ver)
    } else {
        Dependency::Simple("*".to_string())
    };

    // Validate Git URL is reachable (unless offline or path dep)
    if !offline && !dependency.is_path() {
        let url = Manifest::resolve_dep_url(&dep_key, &dependency);
        validate_git_url(&url)?;
    }

    // The lockfile: the package's, or its workspace's (#269), which holds
    // every member's dependencies
    let workspace = match super::common::enclosing_workspace(&config)? {
        Some(ws) => Some(ws.root),
        None if config.manifest.is_workspace() => Some(config.root.clone()),
        None => None,
    };
    let (lockfile_path, deps_dir) = match &workspace {
        Some(root) => {
            let ws = Config::load_package(root)?;
            (ws.lockfile_path.clone(), ws.deps_dir())
        }
        None => (config.lockfile_path.clone(), config.deps_dir()),
    };
    let existing_lock = Lockfile::load_existing(&lockfile_path)?;
    let mut resolver = Resolver::new(deps_dir);

    let mut lockfile = match &workspace {
        None => {
            if declared(&mut config.manifest, dev).contains_key(&dep_key) {
                return Err(CmodError::DependencyAlreadyExists { name: dep_key });
            }
            declared(&mut config.manifest, dev).insert(dep_key.clone(), dependency);
            // The lock keeps the package's `[dev-dependencies]` (#256)
            let manifest = super::resolve::resolution_manifest(&config)?;
            let lockfile = resolver.resolve(&manifest, existing_lock.as_ref(), false, false)?;
            super::host::check_build_tool_changes(
                &config,
                existing_lock.as_ref(),
                &lockfile,
                allow_build_tools,
                shell,
            )?;
            save(&config, dev)?;
            lockfile
        }
        Some(root) => {
            if declared(&mut config.manifest, dev).contains_key(&dep_key) {
                return Err(CmodError::DependencyAlreadyExists { name: dep_key });
            }
            // The workspace is resolved from the members' manifests on
            // disk: write this one, and put it back if the lock is refused.
            let before = std::fs::read(&config.manifest_path)?;
            declared(&mut config.manifest, dev).insert(dep_key.clone(), dependency);
            save(&config, dev)?;
            let resolved = Config::load_package(root).and_then(|ws| {
                super::common::enter_workspace_root(&ws, shell)?;
                let manifest = super::resolve::resolution_manifest(&ws)?;
                let lockfile = resolver.resolve(&manifest, existing_lock.as_ref(), false, false)?;
                super::host::check_build_tool_changes(
                    &ws,
                    existing_lock.as_ref(),
                    &lockfile,
                    allow_build_tools,
                    shell,
                )?;
                Ok(lockfile)
            });
            match resolved {
                Ok(lockfile) => lockfile,
                Err(e) => {
                    std::fs::write(&config.manifest_path, before)?;
                    return Err(e);
                }
            }
        }
    };
    lockfile.save(&lockfile_path)?;

    let table = if dev { " to [dev-dependencies]" } else { "" };
    if let Some(pkg) = lockfile.find_package(&dep_key) {
        shell.status("Adding", format!("'{}' v{}{}", dep_key, pkg.version, table));
    } else {
        shell.status("Adding", format!("'{}'{}", dep_key, table));
    }

    Ok(())
}

/// The manifest's `[dev-dependencies]` with `dev`, else `[dependencies]`.
fn declared(manifest: &mut Manifest, dev: bool) -> &mut BTreeMap<String, Dependency> {
    if dev {
        &mut manifest.dev_dependencies
    } else {
        &mut manifest.dependencies
    }
}

/// Write the table [`declared`] names to the package's `cmod.toml`.
fn save(config: &Config, dev: bool) -> Result<(), CmodError> {
    if dev {
        config.manifest.save_dev_dependencies(&config.manifest_path)
    } else {
        config.manifest.save_dependencies(&config.manifest_path)
    }
}

/// Parse a dependency specifier like `github.com/fmtlib/fmt@^10.2`.
fn parse_dep_specifier(spec: &str) -> (String, Option<String>) {
    let (raw_key, version) = if let Some(idx) = spec.find('@') {
        (&spec[..idx], Some(spec[idx + 1..].to_string()))
    } else {
        (spec, None)
    };
    // Normalize full URLs to the canonical bare key (`github.com/owner/repo`)
    // so resolve_dep_url's scheme prepending never doubles up.
    let key = raw_key
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string();
    (key, version)
}

/// Validate that a Git URL is reachable by attempting to list remote refs.
///
/// A URL that could name two hosts ([`cmod_core::types::normalize_repo_url`])
/// is refused before anything connects to it.
fn validate_git_url(url: &str) -> Result<(), CmodError> {
    cmod_core::types::normalize_repo_url(url)?;
    // Use git2 to check if the remote is reachable
    match git2::Repository::init_bare(tempfile::TempDir::new()?.path()) {
        Ok(repo) => {
            let mut remote = repo
                .remote_anonymous(url)
                .map_err(|e| CmodError::GitError {
                    reason: format!("invalid Git URL '{}': {}", url, e),
                })?;

            // Try to connect to the remote (read-only)
            match remote.connect(git2::Direction::Fetch) {
                Ok(()) => {
                    let _ = remote.disconnect();
                    Ok(())
                }
                Err(e) => Err(CmodError::GitError {
                    reason: format!(
                        "cannot reach '{}': {}. Use --offline to skip this check",
                        url, e
                    ),
                }),
            }
        }
        Err(e) => Err(CmodError::Other(format!("failed to validate URL: {}", e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression tests (#22 sweep): full URLs passed to `cmod add` must
    /// normalize to the canonical bare key instead of producing
    /// `https://https://…` at resolve time.
    #[test]
    fn test_parse_dep_specifier_strips_scheme() {
        let (key, ver) = parse_dep_specifier("https://github.com/fmtlib/fmt");
        assert_eq!(key, "github.com/fmtlib/fmt");
        assert_eq!(ver, None);
    }

    #[test]
    fn test_parse_dep_specifier_strips_dotgit_and_slash() {
        let (key, _) = parse_dep_specifier("http://github.com/fmtlib/fmt.git/");
        assert_eq!(key, "github.com/fmtlib/fmt");
    }

    #[test]
    fn test_parse_dep_specifier_bare_with_version() {
        let (key, ver) = parse_dep_specifier("github.com/fmtlib/fmt@^10.2");
        assert_eq!(key, "github.com/fmtlib/fmt");
        assert_eq!(ver.as_deref(), Some("^10.2"));
    }
}
