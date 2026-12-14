use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
///
/// A resolution that changes code run at build time (a new commit of a
/// fetched package that runs tools, is a tool or is in a tool's host
/// closure, or a package new to a locked tool's closure) is not written
/// unless `allow_build_tools` (ADR 0006 section 9).
#[allow(clippy::too_many_arguments)]
pub fn run(
    locked: bool,
    offline: bool,
    shell: &Shell,
    features: &[String],
    no_default_features: bool,
    untrusted: bool,
    allow_build_tools: bool,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = super::common::load_config(&cwd, shell)?;
    super::common::warn_cfg(shell, &config.manifest, &config.manifest_path);

    // Run pre-resolve hook: the package's own, never a workspace root's
    // found above it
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
    // In a workspace member, the workspace's lockfile (#269)
    let config = super::common::lockfile_owner(config, shell)?;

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
            allow_build_tools,
        );
    }

    let existing_lock = Lockfile::load_existing(&config.lockfile_path)?;

    // Load trust database for TOFU verification
    let trust_db = TrustDb::load_default().unwrap_or_default();
    let mut resolver = Resolver::new(config.deps_dir())
        .with_trust_db(trust_db)
        .with_untrusted(untrusted);

    // With the package's `[dev-dependencies]` (#256)
    let manifest = resolution_manifest(&config)?;
    let lockfile = resolver.resolve_with_features(
        &manifest,
        existing_lock.as_ref(),
        locked,
        offline,
        features,
        no_default_features,
    )?;
    super::host::check_build_tool_changes(
        &config,
        existing_lock.as_ref(),
        &lockfile,
        allow_build_tools,
        shell,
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

/// Resolve `manifest` ([`resolution_manifest`]) again for a build whose
/// lockfile lacks what `cmod.toml` declares, and write it: as `cmod resolve`
/// does, keeping what `existing` pins, with the trust database, and
/// refusing a change to code run at build time (ADR 0006 section 9). With
/// the build's features; what `existing` locks that this resolution does
/// not (another feature set's packages) is kept, pins and all, so switching
/// features does not churn the lock. Packages are fetched into `deps_dir`.
pub(crate) fn relock(
    config: &Config,
    manifest: &Manifest,
    existing: &Lockfile,
    deps_dir: PathBuf,
    shell: &Shell,
) -> Result<Lockfile, CmodError> {
    let trust_db = TrustDb::load_default().unwrap_or_default();
    let mut resolver = Resolver::new(deps_dir).with_trust_db(trust_db);
    let mut lockfile = resolver.resolve_with_features(
        manifest,
        Some(existing),
        false,
        config.offline,
        &config.enabled_features,
        config.no_default_features,
    )?;
    for pkg in &existing.packages {
        if lockfile.find_package(&pkg.name).is_none() {
            lockfile.packages.push(pkg.clone());
        }
    }
    super::host::check_build_tool_changes(config, Some(existing), &lockfile, false, shell)?;
    resolver.save_trust_db()?;
    lockfile.compute_integrity();
    lockfile.save(&config.lockfile_path)?;
    shell.status(
        "Resolved",
        format!("{} dependencies", lockfile.packages.len()),
    );
    Ok(lockfile)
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
    allow_build_tools: bool,
) -> Result<(), CmodError> {
    let ws = WorkspaceManager::load(&config.root)?;
    let combined_manifest = resolution_manifest(config)?;

    let existing_lock = Lockfile::load_existing(&ws.lockfile_path())?;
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
    super::host::check_build_tool_changes(
        config,
        existing_lock.as_ref(),
        &lockfile,
        allow_build_tools,
        shell,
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

/// Make the optional dependencies of `combined` that `member`'s features
/// (its defaults unless `no_default_features`, and `features`) turn on
/// required, so a workspace's lockfile holds what its members build with.
pub(crate) fn activate_optional(
    combined: &mut Manifest,
    member: &Manifest,
    features: &[String],
    no_default_features: bool,
) -> Result<(), CmodError> {
    let on = cmod_resolver::features::resolve_features(member, features, no_default_features)?;
    for name in &on.activated_optional_deps {
        if let Some(cmod_core::manifest::Dependency::Detailed(d)) =
            combined.dependencies.get_mut(name)
        {
            d.optional = false;
        }
    }
    Ok(())
}

/// Lock `of`'s `[dev-dependencies]` with `manifest`'s dependencies (#256):
/// `cmod test` builds with them, and `cmod.lock` pins them as it pins the
/// rest. Only the root's, or a workspace's members': a dependency's own are
/// never resolved, as `Manifest::all_dependencies` leaves them out. One
/// also in `[dependencies]` must be the same requirement.
fn add_dev_dependencies(
    manifest: &mut Manifest,
    of: &Manifest,
    who: &str,
) -> Result<(), CmodError> {
    for (name, dep) in &of.dev_dependencies {
        match manifest.dependencies.get(name) {
            Some(other) if other.version_req() != dep.version_req() => {
                return Err(CmodError::VersionConflict {
                    name: name.clone(),
                    reason: format!(
                        "{} requires '{}' in [dev-dependencies] but '{}' elsewhere; a lockfile \
                         holds one package per name",
                        who,
                        dep.version_req().unwrap_or("*"),
                        other.version_req().unwrap_or("*"),
                    ),
                })
            }
            Some(_) => {}
            None => {
                manifest.dependencies.insert(name.clone(), dep.clone());
            }
        }
    }
    Ok(())
}

/// The manifest `config`'s lockfile is resolved from: the package's own,
/// or for a workspace a synthetic one with every member's dependencies and
/// build-dependencies (ADR 0006). A member's path build-dependency is
/// relative to the member, so it is rebased onto the workspace root. Two
/// members (or the root) declaring one build-dependency differently is an
/// error naming both: the lock holds one package per name.
pub(crate) fn resolution_manifest(config: &Config) -> Result<Manifest, CmodError> {
    combined_manifest(config, true)
}

/// [`resolution_manifest`] without `[dev-dependencies]`: what the package,
/// or the workspace, ships (`cmod sbom`).
pub(crate) fn shipped_manifest(config: &Config) -> Result<Manifest, CmodError> {
    combined_manifest(config, false)
}

fn combined_manifest(config: &Config, dev: bool) -> Result<Manifest, CmodError> {
    if !config.manifest.is_workspace() {
        let mut manifest = config.manifest.clone();
        if dev {
            add_dev_dependencies(&mut manifest, &config.manifest, "the package")?;
        }
        return Ok(manifest);
    }
    let ws = WorkspaceManager::load(&config.root)?;
    let mut combined = config.manifest.clone();
    combined.dependencies = ws.all_dependencies()?;
    // Every member's `[dev-dependencies]`, and the root's, for their tests
    // (#256): rebased below with the other path dependencies
    if dev {
        add_dev_dependencies(&mut combined, &config.manifest, "the workspace root")?;
        for member in &ws.members {
            add_dev_dependencies(
                &mut combined,
                &member.manifest,
                &format!("member '{}'", member.name),
            )?;
        }
    }
    // The root's own `[dependencies]`, which the workspace build gives
    // every member, whether the root is a member or not
    for (name, dep) in &config.manifest.dependencies {
        match combined.dependencies.get(name) {
            Some(other) if other.version_req() != dep.version_req() => {
                return Err(CmodError::VersionConflict {
                    name: name.clone(),
                    reason: format!(
                        "the workspace root requires '{}' but a member or [workspace.dependencies] '{}'",
                        dep.version_req().unwrap_or("*"),
                        other.version_req().unwrap_or("*"),
                    ),
                })
            }
            Some(_) => {}
            None => {
                combined.dependencies.insert(name.clone(), dep.clone());
            }
        }
    }
    let root = config.root.canonicalize().unwrap_or(config.root.clone());
    // A member's default features turn on its optional dependencies; the
    // root's `[features]` never name them
    for member in &ws.members {
        let dir = member.path.canonicalize().unwrap_or(member.path.clone());
        if dir != root {
            activate_optional(&mut combined, &member.manifest, &[], false)?;
        }
    }
    // A member's path dependency is relative to the member, and the
    // combined manifest is resolved from the workspace root: rebase it, or
    // `../calc` in member `app` names a directory beside the workspace,
    // and the package is locked with no edges (#188).
    let mut path_of: BTreeMap<String, (String, PathBuf)> = BTreeMap::new();
    for member in &ws.members {
        let dir = member.path.canonicalize().unwrap_or(member.path.clone());
        if dir == root {
            continue;
        }
        let rel = dir.strip_prefix(&root).unwrap_or(&dir);
        let declared = member
            .manifest
            .all_dependencies()
            .into_iter()
            .chain(member.manifest.dev_dependencies.clone());
        for (name, dep) in &declared.collect::<Vec<_>>() {
            let Some(path) = dep.path() else {
                continue;
            };
            let rebased = lexically_normal(&rel.join(path));
            match path_of.get(name) {
                Some((first, at)) if *at != rebased => {
                    return Err(CmodError::VersionConflict {
                        name: name.clone(),
                        reason: format!(
                            "member '{}' declares it at path {} and member '{}' at {}; a \
                             workspace locks one package per name",
                            first,
                            at.display(),
                            member.name,
                            rebased.display()
                        ),
                    })
                }
                Some(_) => {}
                None => {
                    path_of.insert(name.clone(), (member.name.clone(), rebased.clone()));
                    if let Some(cmod_core::manifest::Dependency::Detailed(d)) =
                        combined.dependencies.get_mut(name)
                    {
                        if d.path.is_some() {
                            d.path = Some(rebased.clone());
                        }
                    }
                }
            }
        }
    }
    let mut declared_by: BTreeMap<String, String> = combined
        .build_dependencies
        .keys()
        .map(|name| (name.clone(), "the workspace root".to_string()))
        .collect();
    for member in &ws.members {
        let dir = member.path.canonicalize().unwrap_or(member.path.clone());
        if dir == root {
            continue;
        }
        let rel = dir.strip_prefix(&root).unwrap_or(&dir);
        for (name, dep) in &member.manifest.build_dependencies {
            let mut dep = dep.clone();
            if let cmod_core::manifest::Dependency::Detailed(d) = &mut dep {
                if let Some(path) = d.path.as_mut() {
                    *path = lexically_normal(&rel.join(&*path));
                }
            }
            match combined.build_dependencies.get(name) {
                Some(first) if *first != dep => {
                    return Err(CmodError::VersionConflict {
                        name: name.clone(),
                        reason: format!(
                            "member '{}' declares it in [build-dependencies] differently \
                             from {}; a workspace locks one package per name",
                            member.name, declared_by[name]
                        ),
                    })
                }
                Some(_) => {}
                None => {
                    declared_by.insert(name.clone(), format!("member '{}'", member.name));
                    combined.build_dependencies.insert(name.clone(), dep);
                }
            }
        }
    }
    Ok(combined)
}

/// `path` with `.` dropped and each `..` folded into the directory before
/// it, where there is one (`calc/../mkinc` is `mkinc`).
fn lexically_normal(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
