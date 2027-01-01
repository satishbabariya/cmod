use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::shell::Shell;
use cmod_resolver::Resolver;

/// Run `cmod remove <name>` — remove a dependency, from
/// `[dev-dependencies]` with `dev` (#302).
pub fn run(name: String, dev: bool, shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;
    // The lockfile: the package's, or its workspace's (#269)
    let workspace = super::common::enclosing_workspace(&config)?;
    let lockfile_path = match &workspace {
        Some(ws) => ws.lockfile_path.clone(),
        None => config.lockfile_path.clone(),
    };

    // Read the lockfile first: one this cmod cannot read (a newer cmod's)
    // stops the command before the manifest is changed.
    let lockfile = Lockfile::load_existing(&lockfile_path)?;

    // Remove from manifest
    let manifest = &mut config.manifest;
    let removed = if dev {
        match manifest.dev_dependencies.remove(&name) {
            Some(_) => Ok(()),
            None => Err(CmodError::DependencyNotFound { name: name.clone() }),
        }
    } else {
        Resolver::remove_dependency(manifest, &name)
    };
    if let Err(e) = removed {
        if !dev && manifest.dev_dependencies.contains_key(&name) {
            shell.note(format!(
                "'{name}' is in [dev-dependencies]: use `cmod remove --dev {name}`"
            ));
        } else if dev && manifest.dependencies.contains_key(&name) {
            shell.note(format!(
                "'{name}' is in [dependencies]: use `cmod remove {name}`"
            ));
        }
        return Err(e);
    }

    // Save updated manifest, then the lockfile: a manifest that cannot be
    // written leaves both as they were.
    if dev {
        config
            .manifest
            .save_dev_dependencies(&config.manifest_path)?;
    } else {
        config.manifest.save_dependencies(&config.manifest_path)?;
    }

    // Update lockfile: remove the package, unless another package of the
    // workspace still declares it
    let root = match &workspace {
        Some(ws) => Some(Config::load_package(&ws.root)?),
        None if config.manifest.is_workspace() => Some(Config::load_package(&config.root)?),
        None => None,
    };
    let still_declared = match &root {
        Some(root) => {
            let manifest = super::resolve::resolution_manifest(root)?;
            manifest.all_dependencies().contains_key(&name)
                || manifest.build_dependencies.contains_key(&name)
        }
        // The package's other tables are locked too: `[dev-dependencies]`
        // (#256), `[target.*.dependencies]` and `[build-dependencies]`
        None => {
            let manifest = &config.manifest;
            manifest.all_dependencies().contains_key(&name)
                || manifest.dev_dependencies.contains_key(&name)
                || manifest.build_dependencies.contains_key(&name)
        }
    };
    if let (Some(mut lockfile), false) = (lockfile, still_declared) {
        lockfile.remove_package(&name);
        lockfile.save(&lockfile_path)?;
    }

    shell.status("Removing", format!("dependency '{}'", name));

    Ok(())
}
