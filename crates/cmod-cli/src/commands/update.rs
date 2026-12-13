use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::shell::Shell;
use cmod_resolver::Resolver;

/// Run `cmod update` — re-resolve dependencies to latest matching versions.
///
/// An update that changes code run at build time (ADR 0006 section 9: a
/// new commit of a fetched package that runs tools, is a tool or is in a
/// tool's host closure, or a package new to a locked tool's closure) is not
/// written unless `allow_build_tools`.
pub fn run(
    name: Option<String>,
    patch_only: bool,
    allow_build_tools: bool,
    shell: &Shell,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    // In a workspace member, the workspace's lockfile (#269)
    let config = super::common::lockfile_owner(Config::load(&cwd)?, shell)?;
    // The lock before, which a change of build-time code is checked against.
    let previous = Lockfile::load_existing(&config.lockfile_path)?;

    if patch_only {
        shell.status("Updating", "dependencies (patch-level only)...");
    } else {
        shell.status("Updating", "dependencies...");
    }

    let mut resolver = Resolver::new(config.deps_dir());
    // A workspace's lockfile holds every member's dependencies
    let manifest = super::resolve::resolution_manifest(&config)?;

    if let Some(ref dep_name) = name {
        // Update a single dependency: remove it from the lockfile and re-resolve
        let mut existing_lock = previous.clone().unwrap_or_default();

        // If --patch, remember the current version so we can validate later
        let old_version = if patch_only {
            existing_lock
                .find_package(dep_name)
                .map(|p| p.version.clone())
        } else {
            None
        };

        existing_lock.remove_package(dep_name);

        let mut lockfile = resolver.resolve(&manifest, Some(&existing_lock), false, false)?;

        // If --patch, verify the update is only a patch bump
        if patch_only {
            if let (Some(old_ver), Some(new_pkg)) = (&old_version, lockfile.find_package(dep_name))
            {
                if !is_patch_update(old_ver, &new_pkg.version) {
                    return Err(CmodError::Other(format!(
                        "update for '{}' from {} to {} exceeds patch level; use without --patch to allow",
                        dep_name, old_ver, new_pkg.version
                    )));
                }
            }
        }

        super::host::check_build_tool_changes(
            &config,
            previous.as_ref(),
            &lockfile,
            allow_build_tools,
            shell,
        )?;
        lockfile.save(&config.lockfile_path)?;

        if let Some(pkg) = lockfile.find_package(dep_name) {
            shell.status("Updated", format!("{} to v{}", dep_name, pkg.version));
        }
    } else {
        // Full re-resolve (ignore existing lockfile)
        let existing_lock = if patch_only { previous.clone() } else { None };

        let mut lockfile = resolver.resolve(&manifest, None, false, false)?;

        // If --patch, validate all updates are patch-only
        if patch_only {
            if let Some(ref old_lock) = existing_lock {
                for new_pkg in &lockfile.packages {
                    if let Some(old_pkg) = old_lock.find_package(&new_pkg.name) {
                        if !is_patch_update(&old_pkg.version, &new_pkg.version) {
                            return Err(CmodError::Other(format!(
                                "update for '{}' from {} to {} exceeds patch level; use without --patch to allow",
                                new_pkg.name, old_pkg.version, new_pkg.version
                            )));
                        }
                    }
                }
            }
        }

        super::host::check_build_tool_changes(
            &config,
            previous.as_ref(),
            &lockfile,
            allow_build_tools,
            shell,
        )?;
        lockfile.save(&config.lockfile_path)?;

        shell.status(
            "Updated",
            format!("{} dependencies", lockfile.packages.len()),
        );
        for pkg in &lockfile.packages {
            shell.verbose("Updated", format!("{} v{}", pkg.name, pkg.version));
        }
    }

    Ok(())
}

/// Check if a version update is patch-level only (same major.minor).
fn is_patch_update(old: &str, new: &str) -> bool {
    let old_parts: Vec<&str> = old.split('.').collect();
    let new_parts: Vec<&str> = new.split('.').collect();

    if old_parts.len() < 2 || new_parts.len() < 2 {
        return false;
    }

    // Major and minor must be the same
    old_parts[0] == new_parts[0] && old_parts[1] == new_parts[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_patch_update() {
        assert!(is_patch_update("1.2.3", "1.2.4"));
        assert!(is_patch_update("1.2.3", "1.2.99"));
        assert!(is_patch_update("0.1.0", "0.1.1"));
        assert!(!is_patch_update("1.2.3", "1.3.0"));
        assert!(!is_patch_update("1.2.3", "2.0.0"));
        assert!(!is_patch_update("1.2.3", "2.2.3"));
    }

    #[test]
    fn test_is_patch_update_edge_cases() {
        assert!(is_patch_update("1.0.0", "1.0.0")); // same version is valid
        assert!(!is_patch_update("1", "2")); // too few parts
        assert!(is_patch_update("1.0", "1.0")); // two parts, same
        assert!(!is_patch_update("1.0", "1.1")); // two parts, minor changed
    }
}
