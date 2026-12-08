use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::Manifest;
use cmod_core::shell::Shell;
use cmod_resolver::Resolver;
use cmod_security::trust::TrustDb;
use cmod_workspace::WorkspaceManager;

/// Run `cmod resolve` — resolve dependencies and generate the lockfile.
///
/// The lockfile covers every target's dependencies (`[dependencies]` and
/// every `[target.*.dependencies]` block), so `--target` does not change it.
pub fn run(
    locked: bool,
    offline: bool,
    shell: &Shell,
    features: &[String],
    no_default_features: bool,
    untrusted: bool,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = Config::load(&cwd)?;
    super::common::warn_cfg(shell, &config.manifest, &config.manifest_path);

    // Run pre-resolve hook
    super::build::run_hook(
        &config,
        "pre-resolve",
        config
            .manifest
            .hooks
            .as_ref()
            .and_then(|h| h.pre_resolve.as_deref()),
        shell,
    )?;

    shell.status("Resolving", "dependencies...");

    // Check if this is a workspace
    if config.manifest.is_workspace() {
        return resolve_workspace(
            &config,
            locked,
            offline,
            shell,
            features,
            no_default_features,
            untrusted,
        );
    }

    let existing_lock = Lockfile::load(&config.lockfile_path).ok();

    // Load trust database for TOFU verification
    let trust_db = TrustDb::load_default().unwrap_or_default();
    let mut resolver = Resolver::new(config.deps_dir())
        .with_trust_db(trust_db)
        .with_untrusted(untrusted);

    let lockfile = resolver.resolve_with_features(
        &config.manifest,
        existing_lock.as_ref(),
        locked,
        offline,
        features,
        no_default_features,
    )?;

    // Save trust database after successful resolution
    resolver.save_trust_db()?;

    // Compute integrity hash before saving
    let mut lockfile = lockfile;
    lockfile.compute_integrity();
    lockfile.save(&config.lockfile_path)?;

    shell.status(
        "Resolved",
        format!("{} dependencies", lockfile.packages.len()),
    );
    for pkg in &lockfile.packages {
        shell.verbose(
            "Resolved",
            format!(
                "{} v{} ({})",
                pkg.name,
                pkg.version,
                pkg.commit.as_deref().unwrap_or("local")
            ),
        );
    }

    Ok(())
}

/// Resolve dependencies for a workspace (all members share one lockfile).
#[allow(clippy::too_many_arguments)]
fn resolve_workspace(
    config: &Config,
    locked: bool,
    offline: bool,
    shell: &Shell,
    features: &[String],
    no_default_features: bool,
    untrusted: bool,
) -> Result<(), CmodError> {
    let ws = WorkspaceManager::load(&config.root)?;
    let combined_manifest = resolution_manifest(config)?;

    let existing_lock = Lockfile::load(&ws.lockfile_path()).ok();
    let trust_db = TrustDb::load_default().unwrap_or_default();
    let mut resolver = Resolver::new(config.deps_dir())
        .with_trust_db(trust_db)
        .with_untrusted(untrusted);

    let lockfile = resolver.resolve_with_features(
        &combined_manifest,
        existing_lock.as_ref(),
        locked,
        offline,
        features,
        no_default_features,
    )?;

    resolver.save_trust_db()?;

    // Compute integrity hash before saving
    let mut lockfile = lockfile;
    lockfile.compute_integrity();
    lockfile.save(&ws.lockfile_path())?;

    shell.status(
        "Resolved",
        format!(
            "{} dependencies for workspace ({} members)",
            lockfile.packages.len(),
            ws.members.len()
        ),
    );
    for pkg in &lockfile.packages {
        shell.verbose(
            "Resolved",
            format!(
                "{} v{} ({})",
                pkg.name,
                pkg.version,
                pkg.commit.as_deref().unwrap_or("local")
            ),
        );
    }

    Ok(())
}

/// The manifest `config`'s lockfile is resolved from: the package's own,
/// or for a workspace a synthetic one with every member's dependencies.
pub(crate) fn resolution_manifest(config: &Config) -> Result<Manifest, CmodError> {
    if !config.manifest.is_workspace() {
        return Ok(config.manifest.clone());
    }
    let ws = WorkspaceManager::load(&config.root)?;
    let mut combined = config.manifest.clone();
    combined.dependencies = ws.all_dependencies()?;
    Ok(combined)
}
