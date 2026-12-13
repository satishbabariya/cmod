use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use semver::{Version, VersionReq};

use cmod_core::error::CmodError;
use cmod_core::lockfile::{LockedPackage, LockedToolchain, Lockfile};
use cmod_core::manifest::{Dependency, DetailedDependency, Manifest};
use cmod_core::types::normalize_repo_url;
use cmod_core::types::BuildType;
use cmod_security::trust::TrustDb;

use crate::conditional::{resolve_transitive_features, FeatureConflict};
use crate::features::{resolve_features, should_include_dep};
use crate::git;
use crate::version;

/// Dependency resolver.
///
/// Resolves all dependencies declared in a manifest to exact versions,
/// fetching Git repositories and matching version constraints.
pub struct Resolver {
    /// Directory where dependency repos are cloned/fetched.
    deps_dir: PathBuf,
    /// Trust database for TOFU verification.
    trust_db: Option<TrustDb>,
    /// When true, skip trust checks entirely.
    untrusted: bool,
    /// The version requirements the root manifest puts on each git package
    /// it declares without a pin, in [dependencies] and
    /// [build-dependencies], with the package's normalised URL: every
    /// declaration of the package resolves within all of them.
    root_reqs: BTreeMap<String, (String, RootReq)>,
    /// The git packages the root manifest pins to a `rev` or `tag`, with
    /// their normalised URL and which of its tables pins them: they
    /// resolve to that, whoever declares them first.
    root_pins: BTreeMap<String, (String, Dependency, &'static str)>,
    /// What the root manifest declares each name as, optional declarations
    /// no feature enables included, as errors show it: a name the root
    /// declares is its package, whatever features are on, so no other
    /// declaration can lock it from another repository or path.
    root_sources: BTreeMap<String, (Source, String)>,
}

/// How errors name the root manifest as a declarer.
const ROOT_DECLARER: &str = "the root manifest";

/// How errors name the root manifest as the declarer of a
/// build-dependency (ADR 0006).
const ROOT_BUILD_DECLARER: &str = "the root manifest's [build-dependencies]";

/// Every version requirement the root manifest puts on one package: a
/// version is within it when each of them accepts it.
#[derive(Debug, Clone)]
struct RootReq(Vec<VersionReq>);

impl RootReq {
    fn matches(&self, version: &Version) -> bool {
        self.0.iter().all(|req| req.matches(version))
    }
}

impl std::fmt::Display for RootReq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reqs: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&reqs.join(", "))
    }
}

/// Whether `from` is the root manifest, through either kind of edge.
fn is_root(from: &str) -> bool {
    from == ROOT_DECLARER || from == ROOT_BUILD_DECLARER
}

/// How errors name the package `name` as the declarer of a dependency
/// (`'a'`), or of a build-dependency (`'a' [build-dependencies]`).
fn declarer(name: &str, build: bool) -> String {
    if build {
        format!("'{}' [build-dependencies]", name)
    } else {
        format!("'{}'", name)
    }
}

/// What a resolve has found so far.
#[derive(Default)]
struct Resolution {
    resolved: BTreeMap<String, ResolvedDep>,
    /// The package each name was resolved to, from its first declaration:
    /// recorded before that package's own dependencies are resolved, so
    /// every later declaration, in its subtree too, is checked against it.
    claims: BTreeMap<String, Claim>,
    /// The name and declarer that own each checkout directory
    /// ([`cmod_core::types::dependency_dir_key`]): another name with the
    /// same directory is an error, before anything is fetched into it.
    dirs: BTreeMap<String, (String, String)>,
}

impl Resolution {
    /// Record that `from` declares `name`, which must not share its
    /// checkout directory with another name.
    fn claim_dir(&mut self, name: &str, from: &str) -> Result<(), CmodError> {
        let key = cmod_core::types::dependency_dir_key(name);
        match self.dirs.get(&key) {
            Some((owner, owner_from)) if owner != name => Err(
                cmod_core::types::shared_checkout_dir(owner, Some(owner_from), name, Some(from)),
            ),
            Some(_) => Ok(()),
            None => {
                self.dirs.insert(key, (name.to_string(), from.to_string()));
                Ok(())
            }
        }
    }
}

/// The package a name was resolved to (see [`Resolution::claims`]).
struct Claim {
    /// Who declared it first (`the root manifest`, `'a'`).
    declarer: String,
    /// That declaration, as errors show it.
    declaration: String,
    source: Source,
    version: Version,
    commit: String,
    /// The checkout, to check later declarations' pins against.
    repo_dir: Option<PathBuf>,
}

/// Where a package comes from: one name, one package.
#[derive(Debug, PartialEq, Eq)]
enum Source {
    /// A git repository, by normalised URL ([`normalize_repo_url`]).
    Git(String),
    /// A path dependency, by directory.
    Path(PathBuf),
    /// A path dependency carried over from the lock offline: its directory
    /// is not known.
    LockedPath,
}

/// Where a declaring manifest is: its path dependencies are relative to
/// `dir`, and those of a fetched package must stay inside its `checkout`.
#[derive(Debug, Clone, Copy)]
struct Place<'a> {
    dir: &'a Path,
    checkout: Option<&'a Path>,
}

impl Place<'_> {
    /// The root manifest's: its path dependencies are relative to the
    /// directory cmod runs in.
    fn root() -> Place<'static> {
        Place {
            dir: Path::new(""),
            checkout: None,
        }
    }
}

/// The result of resolving a single dependency.
#[derive(Debug, Clone)]
pub struct ResolvedDep {
    /// Dependency key (e.g., `github.com/fmtlib/fmt`).
    pub name: String,
    /// Exact resolved version.
    pub version: Version,
    /// Git repo URL.
    pub repo_url: String,
    /// Exact commit OID.
    pub commit: String,
    /// Content hash of the sources at that commit.
    pub hash: String,
    /// Local path where the repo is checked out.
    pub local_path: PathBuf,
    /// Transitive dependencies of this package.
    pub deps: Vec<String>,
    /// The package's build-dependencies (ADR 0006): tools, not linked in.
    pub build_deps: Vec<String>,
}

impl Resolver {
    pub fn new(deps_dir: PathBuf) -> Self {
        Resolver {
            deps_dir,
            trust_db: None,
            untrusted: false,
            root_reqs: BTreeMap::new(),
            root_pins: BTreeMap::new(),
            root_sources: BTreeMap::new(),
        }
    }

    /// Enable TOFU trust checking with the given trust database.
    pub fn with_trust_db(mut self, trust_db: TrustDb) -> Self {
        self.trust_db = Some(trust_db);
        self
    }

    /// Skip all trust checks (--untrusted mode).
    pub fn with_untrusted(mut self, untrusted: bool) -> Self {
        self.untrusted = untrusted;
        self
    }

    /// Save the trust database to the default location (if loaded).
    pub fn save_trust_db(&self) -> Result<(), CmodError> {
        if let Some(ref db) = self.trust_db {
            db.save_default()?;
        }
        Ok(())
    }

    /// Resolve all dependencies from a manifest, producing a lockfile.
    ///
    /// If a lockfile already exists and `locked` is true, validates that
    /// locked versions satisfy current constraints (but does not re-resolve).
    pub fn resolve(
        &mut self,
        manifest: &Manifest,
        existing_lock: Option<&Lockfile>,
        locked: bool,
        offline: bool,
    ) -> Result<Lockfile, CmodError> {
        self.resolve_with_features(manifest, existing_lock, locked, offline, &[], false)
    }

    /// Resolve all dependencies with feature flags.
    ///
    /// `requested_features` are explicitly enabled features (from --features).
    /// `no_default_features` disables the `[features] default = [...]` set.
    ///
    /// The lockfile covers `[dependencies]` and every
    /// `[target.*.dependencies]` block, of this manifest and of every
    /// dependency's, whatever they match: it is the same on every host and
    /// for every `--target`. The build picks the packages its target needs.
    ///
    /// `[build-dependencies]` (ADR 0006) are locked the same way, as
    /// `build_deps`: one name is one package and one commit across both
    /// kinds of edge. A build-dependency must be a binary with no
    /// `shared-lib` in its host closure, and no package may need itself as
    /// a tool ([`check_build_graph`]).
    pub fn resolve_with_features(
        &mut self,
        manifest: &Manifest,
        existing_lock: Option<&Lockfile>,
        locked: bool,
        offline: bool,
        requested_features: &[String],
        no_default_features: bool,
    ) -> Result<Lockfile, CmodError> {
        if locked {
            if let Some(lock) = existing_lock {
                self.validate_lockfile(manifest, lock, requested_features, no_default_features)?;
                return Ok(lock.clone());
            } else {
                return Err(CmodError::LockfileNotFound);
            }
        }

        // Resolve features to determine which optional deps are activated
        let resolved_features =
            resolve_features(manifest, requested_features, no_default_features)?;

        let mut lockfile = Lockfile::new();
        let mut state = Resolution::default();
        // The root's names own their checkout directories first, so no
        // dependency's name fetches into one of them.
        for name in manifest.all_dependencies().keys() {
            state.claim_dir(name, ROOT_DECLARER)?;
        }
        for name in manifest.build_dependencies.keys() {
            state.claim_dir(name, ROOT_BUILD_DECLARER)?;
        }

        // Lock every target's dependencies, not only the host's or
        // `--target`'s (Cargo's rule): the lockfile must not depend on where
        // or for what it was resolved.
        let all_deps = manifest.all_dependencies();
        let root_deps: Vec<(&String, &Dependency)> = all_deps
            .iter()
            .filter(|(name, dep)| should_include_dep(name, dep, &resolved_features))
            .collect();

        // The root's requirements and `rev`/`tag` pins hold for every
        // declaration of what it declares, so constraining a name in the
        // root steers its version wherever it is resolved.
        self.root_reqs.clear();
        self.root_pins.clear();
        self.root_sources.clear();
        // A build-dependency is a package like any other (ADR 0006): one
        // name, one package, whichever kind of edge declares it. Where the
        // root declares a name both ways, the [dependencies] declaration
        // names its source in errors.
        for (name, dep) in all_deps.iter().chain(
            manifest
                .build_dependencies
                .iter()
                .filter(|(name, _)| !all_deps.contains_key(*name)),
        ) {
            let source = declared_source(name, dep, Place::root())?;
            self.root_sources
                .insert(name.clone(), (source, describe_declaration(name, dep)));
        }
        // Every active root declaration steers its name, in either table:
        // a version is chosen within all of the root's requirements on it,
        // so no root declaration rejects what a deeper one chose first.
        // (An optional [dependencies] entry no feature enables steers
        // nothing; its name's [build-dependencies] entry still does.)
        let steering = root_deps
            .iter()
            .map(|(name, dep)| (*name, *dep, ROOT_DECLARER))
            .chain(
                manifest
                    .build_dependencies
                    .iter()
                    .map(|(name, dep)| (name, dep, ROOT_BUILD_DECLARER)),
            );
        for (name, dep, from) in steering {
            if dep.is_path() {
                continue;
            }
            let url = normalize_repo_url(&Manifest::resolve_dep_url(name, dep))?;
            match (check_pin_kind(dep), dep.version_req()) {
                // Two root pins of one name are checked against each
                // other when the second is resolved.
                (Some(("rev" | "tag", _)), _) => {
                    self.root_pins
                        .entry(name.to_string())
                        .or_insert((url, dep.clone(), from));
                }
                (None, Some(req)) => {
                    let req = version::parse_version_req(req)?;
                    let (root_url, reqs) = self
                        .root_reqs
                        .entry(name.to_string())
                        .or_insert_with(|| (url.clone(), RootReq(Vec::new())));
                    // Two repositories under one name are an error when
                    // the second is resolved.
                    if *root_url == url {
                        reqs.0.push(req);
                    }
                }
                _ => {}
            }
        }

        // Resolve each dependency, filtering optional deps that are not activated
        for (name, dep) in root_deps {
            self.resolve_dep(
                name,
                dep,
                manifest,
                ROOT_DECLARER,
                Place::root(),
                existing_lock,
                offline,
                &mut state,
            )?;
        }
        // Then its build-dependencies, every one of them (no feature
        // selects a tool), the same way.
        for (name, dep) in &manifest.build_dependencies {
            self.resolve_dep(
                name,
                dep,
                manifest,
                ROOT_BUILD_DECLARER,
                Place::root(),
                existing_lock,
                offline,
                &mut state,
            )?;
        }
        let resolved = state.resolved;

        // Gather dependency manifests for transitive feature resolution
        let mut dep_manifests = BTreeMap::new();
        for (name, dep) in &resolved {
            let manifest_path = dep.local_path.join("cmod.toml");
            // A manifest that exists but does not load (for example a
            // malformed `[target.*]` key) is an error, not "no manifest".
            if manifest_path.exists() {
                dep_manifests.insert(name.clone(), Manifest::load(&manifest_path)?);
            }
        }

        // Every build-dependency is a binary with no shared library in its
        // host closure, and no package needs itself as a tool.
        check_build_graph(manifest, &resolved, &dep_manifests)?;

        // Resolve transitive features across the dependency tree
        let transitive = resolve_transitive_features(
            manifest,
            &dep_manifests,
            requested_features,
            no_default_features,
        )?;

        // Surface feature conflicts as warnings (stored on lockfile metadata)
        let _conflicts: &[FeatureConflict] = &transitive.conflicts;

        // Build lockfile from resolved deps
        for (name, dep) in &resolved {
            // Merge features from local resolution and transitive propagation
            let mut dep_features: Vec<String> = resolved_features
                .dep_features
                .get(name)
                .map(|fs| fs.iter().cloned().collect())
                .unwrap_or_default();

            // Add transitively propagated features
            if let Some(transitive_feats) = transitive.dep_features.get(name) {
                for f in transitive_feats {
                    if !dep_features.contains(f) {
                        dep_features.push(f.clone());
                    }
                }
            }
            dep_features.sort();

            lockfile.upsert_package(LockedPackage {
                name: name.clone(),
                version: dep.version.to_string(),
                source: Some("git".to_string()),
                repo: Some(dep.repo_url.clone()),
                commit: Some(dep.commit.clone()),
                hash: Some(dep.hash.clone()),
                toolchain: manifest.toolchain.as_ref().map(|tc| LockedToolchain {
                    compiler: tc.compiler.as_ref().map(|c| c.to_string()),
                    version: tc.version.clone(),
                    stdlib: tc.stdlib.clone(),
                    target: tc.target.clone(),
                }),
                targets: BTreeMap::new(),
                deps: dep.deps.clone(),
                features: dep_features,
                build_deps: dep.build_deps.clone(),
            });
        }

        Ok(lockfile)
    }

    /// Resolve a single dependency, which `from` (`the root manifest`,
    /// `'a'`) declares in `_manifest`, found `at` its place.
    ///
    /// A name is one package: once resolved, every other declaration of it
    /// must name the same repository or path, and accept the version
    /// already chosen.
    #[allow(clippy::too_many_arguments)]
    fn resolve_dep(
        &mut self,
        name: &str,
        dep: &Dependency,
        _manifest: &Manifest,
        from: &str,
        at: Place<'_>,
        existing_lock: Option<&Lockfile>,
        offline: bool,
        state: &mut Resolution,
    ) -> Result<(), CmodError> {
        // Already resolved (a diamond, or a cycle): check this declaration
        // against the package it was resolved to.
        if let Some(claim) = state.claims.get(name) {
            return check_claim(name, dep, from, at, claim);
        }
        // A name the root declares, even as an optional dependency no
        // feature enables, comes from what the root names.
        if !is_root(from) {
            if let Some((source, declaration)) = self.root_sources.get(name) {
                if !same_source(source, &declared_source(name, dep, at)?) {
                    return Err(not_one_package(name, ROOT_DECLARER, declaration, from, dep));
                }
            }
        }
        state.claim_dir(name, from)?;

        // Check if this is a path dependency
        if dep.is_path() {
            return self.resolve_path_dep(
                name,
                dep,
                _manifest,
                from,
                at,
                existing_lock,
                offline,
                state,
            );
        }

        let url = Manifest::resolve_dep_url(name, dep);
        // The repository, as declarations and lock entries are compared.
        let key = normalize_repo_url(&url)?;
        let repo_dir = self.dep_repo_dir(name)?;

        // The root pins this package: resolve it to the root's pin, then
        // check this declaration against that. A root declaration without
        // a pin of its own is steered by the root's pin in its other table.
        if !is_root(from) || check_pin_kind(dep).is_none() {
            let pinned = self
                .root_pins
                .get(name)
                .filter(|(root_url, _, _)| *root_url == key)
                .map(|(_, root_dep, pinned_by)| (with_pin_of(dep, root_dep), *pinned_by));
            if let Some((pinned, pinned_by)) = pinned {
                self.resolve_dep(
                    name,
                    &pinned,
                    _manifest,
                    pinned_by,
                    at,
                    existing_lock,
                    offline,
                    state,
                )?;
                return match state.claims.get(name) {
                    Some(claim) => check_claim(name, dep, from, at, claim),
                    None => Ok(()),
                };
            }
        }
        let root_req = self.root_req(name, &key).cloned();

        // A lock entry from another repository than this declaration names
        // is not this package, nor is one whose repository does not parse.
        let locked_pkg = existing_lock
            .and_then(|lock| lock.find_package(name))
            .filter(|pkg| {
                pkg.repo.as_deref().map_or(true, |repo| {
                    normalize_repo_url(repo).is_ok_and(|r| r == key)
                })
            });

        // Check if we have a locked version we can reuse. Pinned deps
        // (rev/tag/branch) are matched on the pin, not the semver req: the
        // lock holds a pseudo-version the req can never match.
        if let Some(locked_pkg) = locked_pkg {
            let reuse = match check_pin(dep, locked_pkg) {
                PinCheck::Matches => true,
                PinCheck::Mismatch => false,
                // A branch can only be checked against a fetched repo; offline,
                // the lock is the only record of the pinned commit.
                PinCheck::NeedsGit => offline,
                PinCheck::NotPinned => match dep.version_req() {
                    Some(version_req_str) => {
                        let req = version::parse_version_req(version_req_str)?;
                        version::parse_version(&locked_pkg.version).is_ok_and(|locked_ver| {
                            req.matches(&locked_ver)
                                && root_req.as_ref().map_or(true, |r| r.matches(&locked_ver))
                        })
                    }
                    None => false,
                },
            };
            if reuse {
                if let Ok(locked_ver) = version::parse_version(&locked_pkg.version) {
                    let reused = |(deps, build_deps): (Vec<String>, Vec<String>)| ResolvedDep {
                        name: name.to_string(),
                        version: locked_ver.clone(),
                        repo_url: url.clone(),
                        commit: locked_pkg.commit.clone().unwrap_or_default(),
                        hash: locked_pkg.hash.clone().unwrap_or_default(),
                        local_path: repo_dir.clone(),
                        deps,
                        build_deps,
                    };
                    let claim = |repo_dir: Option<PathBuf>| Claim {
                        declarer: from.to_string(),
                        declaration: describe_declaration(name, dep),
                        source: Source::Git(key.clone()),
                        version: locked_ver.clone(),
                        commit: locked_pkg.commit.clone().unwrap_or_default(),
                        repo_dir,
                    };
                    // A reused package is still followed: its own
                    // dependencies are resolved from its manifest at the
                    // locked commit, as without a lock.
                    match locked_checkout(&url, &self.deps_dir, &repo_dir, locked_pkg, offline)? {
                        LockedCheckout::Ready => {
                            state
                                .claims
                                .insert(name.to_string(), claim(Some(repo_dir.clone())));
                            let deps = self.resolve_manifest_deps(
                                name,
                                &repo_dir,
                                _manifest,
                                existing_lock,
                                offline,
                                state,
                            )?;
                            state.resolved.insert(name.to_string(), reused(deps));
                            return Ok(());
                        }
                        // Offline without the locked commit on disk, the
                        // lock is the only record of the package's
                        // dependencies: they are carried over from it.
                        LockedCheckout::Offline => {
                            state.claims.insert(name.to_string(), claim(None));
                            state.resolved.insert(
                                name.to_string(),
                                reused((locked_pkg.deps.clone(), locked_pkg.build_deps.clone())),
                            );
                            carry_locked_deps(
                                name,
                                &locked_pkg.deps,
                                &locked_pkg.build_deps,
                                existing_lock,
                                &self.deps_dir,
                                &self.root_sources,
                                state,
                            )?;
                            return Ok(());
                        }
                        // The repository no longer has the locked commit:
                        // resolve it again.
                        LockedCheckout::Missing => {}
                    }
                }
            }
        }

        if offline {
            return Err(CmodError::GitError {
                reason: format!(
                    "cannot fetch '{}' in offline mode; no cached version available",
                    name
                ),
            });
        }

        // Fetch or clone the repository
        let repo = git::fetch_checkout(&url, &self.deps_dir, &repo_dir)?;

        // TOFU trust verification: check that this dep's origin matches trust DB
        if !self.untrusted {
            if let Some(ref mut trust_db) = self.trust_db {
                match trust_db.origin_matches(name, &url) {
                    Some(true) => {
                        // Origin matches, all good
                    }
                    Some(false) => {
                        // Origin mismatch — potential supply chain attack
                        let trusted_origin = trust_db
                            .modules
                            .get(name)
                            .map(|m| m.origin.as_str())
                            .unwrap_or("unknown");
                        return Err(CmodError::SecurityViolation {
                            reason: format!(
                                "origin mismatch for '{}': trusted '{}', but got '{}'. \
                                 Use --untrusted to bypass, or run `cmod trust remove {}` to reset.",
                                name, trusted_origin, url, name
                            ),
                        });
                    }
                    None => {
                        // New dependency — trust on first use
                        trust_db.trust_on_first_use(name, &url, "");
                    }
                }
            }
        }

        // Determine the version based on dep specification
        let (resolved_version, commit_oid) = match dep {
            Dependency::Detailed(d) if d.rev.is_some() => {
                let rev = d.rev.as_ref().unwrap();
                let oid = git::resolve_commit(&repo, rev)?;
                let date = git::commit_date(&repo, oid)?;
                let pv = version::pseudo_version(&date, &git::short_hash(&oid));
                let ver = Version::parse(&pv).map_err(|e| CmodError::UnresolvableConstraints {
                    name: name.to_string(),
                    reason: format!("pseudo-version parse error: {}", e),
                })?;
                (ver, oid)
            }
            Dependency::Detailed(d) if d.tag.is_some() => {
                let tag = d.tag.as_ref().unwrap();
                let tag_ref = format!("refs/tags/{}", tag);
                let oid = git::resolve_commit(&repo, &tag_ref)?;
                // Try to extract version from tag name (strip 'v' prefix, try semver parse)
                let version_str = tag.strip_prefix('v').unwrap_or(tag);
                let ver = match Version::parse(version_str) {
                    Ok(v) => v,
                    Err(_) => {
                        // Tag is not a valid semver — generate a pseudo-version
                        let date = git::commit_date(&repo, oid)?;
                        let pv = version::pseudo_version(&date, &git::short_hash(&oid));
                        Version::parse(&pv).map_err(|e| CmodError::UnresolvableConstraints {
                            name: name.to_string(),
                            reason: format!("pseudo-version parse error: {}", e),
                        })?
                    }
                };
                (ver, oid)
            }
            Dependency::Detailed(d) if d.branch.is_some() => {
                let branch = d.branch.as_ref().unwrap();
                let head = git::resolve_branch(&repo, branch)?;
                // Keep the locked commit while it is still on the branch; move
                // to the head only when the lock cannot describe this branch
                // (manifest switched branches, or upstream rewrote history).
                // `cmod update` drops the lock entry to advance deliberately.
                let oid = locked_pkg
                    .and_then(|p| p.commit.as_deref())
                    .and_then(|commit| git::commit_reachable_from(&repo, commit, head))
                    .unwrap_or(head);
                let date = git::commit_date(&repo, oid)?;
                let pv = version::pseudo_version(&date, &git::short_hash(&oid));
                let ver = Version::parse(&pv).map_err(|e| CmodError::UnresolvableConstraints {
                    name: name.to_string(),
                    reason: format!("pseudo-version parse error: {}", e),
                })?;
                (ver, oid)
            }
            _ => {
                // Resolve by version constraint against tags
                let version_req_str =
                    dep.version_req()
                        .ok_or_else(|| CmodError::UnresolvableConstraints {
                            name: name.to_string(),
                            reason: "no version constraint specified".to_string(),
                        })?;
                let req = version::parse_version_req(version_req_str)?;
                let tags = git::list_version_tags(&repo)?;
                let available: Vec<Version> = tags.iter().map(|(v, _)| v.clone()).collect();
                // Within the root's requirement, when the root declares it.
                let candidates: Vec<Version> = available
                    .iter()
                    .filter(|v| root_req.as_ref().map_or(true, |r| r.matches(v)))
                    .cloned()
                    .collect();

                let best = version::resolve_best_version(&candidates, &req).ok_or_else(|| {
                    let reason = match &root_req {
                        Some(root) if version::resolve_best_version(&available, &req).is_some() => {
                            format!(
                                "no version matches both '{}' ({}) and '{}' ({}) (available: {:?})",
                                version_req_str, from, root, ROOT_DECLARER, available
                            )
                        }
                        _ => format!(
                            "no version matching '{}' found (available: {:?})",
                            version_req_str, available
                        ),
                    };
                    CmodError::UnresolvableConstraints {
                        name: name.to_string(),
                        reason,
                    }
                })?;

                let oid = tags
                    .iter()
                    .find(|(v, _)| v == &best)
                    .map(|(_, oid)| *oid)
                    .unwrap();

                (best, oid)
            }
        };

        // Compute content hash
        let content_hash = git::content_hash_at_commit(&repo, commit_oid)?;

        // Checkout the resolved commit
        git::checkout_commit(&repo, commit_oid)?;

        // Update trust DB with the resolved commit (for new entries)
        if !self.untrusted {
            if let Some(ref mut trust_db) = self.trust_db {
                if let Some(entry) = trust_db.modules.get_mut(name) {
                    if entry.first_seen_commit.is_empty() {
                        entry.first_seen_commit = commit_oid.to_string();
                    }
                }
            }
        }

        state.claims.insert(
            name.to_string(),
            Claim {
                declarer: from.to_string(),
                declaration: describe_declaration(name, dep),
                source: Source::Git(key.clone()),
                version: resolved_version.clone(),
                commit: commit_oid.to_string(),
                repo_dir: Some(repo_dir.clone()),
            },
        );

        // Check for transitive dependencies by reading the dep's cmod.toml
        let (deps, build_deps) =
            self.resolve_manifest_deps(name, &repo_dir, _manifest, existing_lock, offline, state)?;

        state.resolved.insert(
            name.to_string(),
            ResolvedDep {
                name: name.to_string(),
                version: resolved_version,
                repo_url: url,
                commit: commit_oid.to_string(),
                hash: content_hash,
                local_path: repo_dir,
                deps,
                build_deps,
            },
        );

        Ok(())
    }

    /// Resolve the dependencies the git package `name`, checked out in
    /// `dir`, declares, and return their names (the lock's `deps`).
    ///
    /// Every target's dependencies are followed, as for the root. A manifest
    /// that exists but does not load is an error: skipping it would drop the
    /// package's own dependencies from the lockfile. `declarer` is the
    /// manifest that declared `name`, whose toolchain the package's
    /// `[compat]` is checked against.
    fn resolve_manifest_deps(
        &mut self,
        name: &str,
        dir: &Path,
        declarer: &Manifest,
        existing_lock: Option<&Lockfile>,
        offline: bool,
        state: &mut Resolution,
    ) -> Result<(Vec<String>, Vec<String>), CmodError> {
        let manifest_path = dir.join("cmod.toml");
        if !manifest_path.exists() {
            return Ok((Vec::new(), Vec::new()));
        }
        let dep_manifest = Manifest::load(&manifest_path)?;
        check_dep_compat(name, &dep_manifest, declarer)?;
        // Its path dependencies are in its checkout.
        let at = Place {
            dir,
            checkout: Some(dir),
        };
        self.resolve_declared(name, &dep_manifest, at, existing_lock, offline, state)
    }

    /// Resolve a path dependency (local, no Git).
    ///
    /// Loads the path dep's manifest and recursively resolves its own
    /// dependencies so that transitive git deps are discovered. The path is
    /// relative to the declaring manifest's directory, and one a fetched
    /// package declares must stay inside its checkout
    /// ([`path_dependency_dir`]). The lock records it as declared.
    #[allow(clippy::too_many_arguments)]
    fn resolve_path_dep(
        &mut self,
        name: &str,
        dep: &Dependency,
        _manifest: &Manifest,
        from: &str,
        at: Place<'_>,
        existing_lock: Option<&Lockfile>,
        offline: bool,
        state: &mut Resolution,
    ) -> Result<(), CmodError> {
        let declared = match dep {
            Dependency::Detailed(d) => d.path.as_ref().unwrap().clone(),
            _ => unreachable!(),
        };
        let path = path_dependency_dir(at.checkout, at.dir, name, &declared)?;

        let version_str = dep.version_req().unwrap_or("0.0.0");
        let version = version::parse_version(version_str).unwrap_or(Version::new(0, 0, 0));
        state.claims.insert(
            name.to_string(),
            Claim {
                declarer: from.to_string(),
                declaration: describe_declaration(name, dep),
                source: Source::Path(canonical_dir(&path)),
                version: version.clone(),
                commit: "local".to_string(),
                repo_dir: None,
            },
        );

        // Recurse into the path dep's manifest to discover its own dependencies
        let mut transitive = (Vec::new(), Vec::new());
        let dep_manifest_path = path.join("cmod.toml");
        // As for git dependencies, a manifest that does not load is an error.
        if dep_manifest_path.exists() {
            let dep_manifest = Manifest::load(&dep_manifest_path)?;
            // Load the path dep's own lockfile if it has one, and it is in
            // the project's own tree: a fetched package's lock must not pin
            // commits for the root's build, so one in a checkout is not
            // read, and the root's lock (or a fresh resolution) decides.
            let dep_lock_path = path.join("cmod.lock");
            let dep_lock = if at.checkout.is_none() && dep_lock_path.exists() {
                Some(Lockfile::load(&dep_lock_path)?)
            } else {
                None
            };

            let at = Place {
                dir: &path,
                checkout: at.checkout,
            };
            transitive = self.resolve_declared(
                name,
                &dep_manifest,
                at,
                dep_lock.as_ref().or(existing_lock),
                offline,
                state,
            )?;
        }
        let (deps, build_deps) = transitive;

        state.resolved.insert(
            name.to_string(),
            ResolvedDep {
                name: name.to_string(),
                version,
                repo_url: format!("path:{}", declared.display()),
                commit: "local".to_string(),
                hash: "local".to_string(),
                local_path: path,
                deps,
                build_deps,
            },
        );

        Ok(())
    }

    /// Resolve what the package `name`'s manifest `dep_manifest`, found
    /// `at` its place, declares: every target's dependencies, then its
    /// build-dependencies (ADR 0006). Returns their names, the lock's
    /// `deps` and `build_deps`.
    fn resolve_declared(
        &mut self,
        name: &str,
        dep_manifest: &Manifest,
        at: Place<'_>,
        existing_lock: Option<&Lockfile>,
        offline: bool,
        state: &mut Resolution,
    ) -> Result<(Vec<String>, Vec<String>), CmodError> {
        let mut deps = Vec::new();
        let from = declarer(name, false);
        for (trans_name, trans_dep) in &dep_manifest.all_dependencies() {
            deps.push(trans_name.clone());
            self.resolve_dep(
                trans_name,
                trans_dep,
                dep_manifest,
                &from,
                at,
                existing_lock,
                offline,
                state,
            )?;
        }
        let mut build_deps = Vec::new();
        let from = declarer(name, true);
        for (tool, tool_dep) in &dep_manifest.build_dependencies {
            build_deps.push(tool.clone());
            self.resolve_dep(
                tool,
                tool_dep,
                dep_manifest,
                &from,
                at,
                existing_lock,
                offline,
                state,
            )?;
        }
        Ok((deps, build_deps))
    }

    /// Validate that a lockfile satisfies the current manifest's constraints
    /// (`--locked`), through the whole graph.
    ///
    /// Every package reachable from the root must be locked and satisfy each
    /// declaration of it, as a resolve would lock it: the root's
    /// dependencies its features activate, and every dependency of each
    /// package. The lockfile covers every target's dependencies, so a
    /// lockfile made on one host satisfies `--locked` for any target, and
    /// one that lacks another target's dependencies is outdated.
    ///
    /// A package's manifest is read from its directory (a path dependency)
    /// or its checkout when that is on disk at the locked commit, and its
    /// locked `deps` and `build_deps` must name what it declares in
    /// `[dependencies]` and `[build-dependencies]` (ADR 0006). Nothing is
    /// fetched: without the manifest, the packages its lock entry lists, by
    /// both kinds of edge, must be locked.
    fn validate_lockfile(
        &self,
        manifest: &Manifest,
        lockfile: &Lockfile,
        requested_features: &[String],
        no_default_features: bool,
    ) -> Result<(), CmodError> {
        let features = resolve_features(manifest, requested_features, no_default_features)?;
        // No two packages share a checkout directory.
        lockfile.check_checkout_dirs()?;
        // (name, directory of a path dependency, the fetched checkout that
        // directory is in), popped in key order.
        let mut todo: Vec<(String, Option<PathBuf>, Option<PathBuf>)> = Vec::new();
        for (name, dep) in manifest.all_dependencies().iter().rev() {
            if !should_include_dep(name, dep, &features) {
                // A name the root declares is its package, whatever
                // features are on: locked, it is from what the root names.
                if let Some(locked) = lockfile.find_package(name) {
                    check_locked_source(name, dep, locked)?;
                }
                continue;
            }
            check_locked_declaration(name, dep, lockfile)?;
            todo.push((name.clone(), dep.path().map(Path::to_path_buf), None));
        }
        // Build-dependencies are locked like the rest (ADR 0006): a lock
        // that does not pin a tool is out of date.
        for (name, dep) in manifest.build_dependencies.iter().rev() {
            check_locked_declaration(name, dep, lockfile)?;
            todo.push((name.clone(), dep.path().map(Path::to_path_buf), None));
        }

        let mut seen = BTreeSet::new();
        while let Some((name, path_dir, checkout)) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let locked = lockfile
                .find_package(&name)
                .ok_or(CmodError::LockfileOutdated)?;
            let (dir, checkout) = match path_dir {
                Some(dir) => (Some(dir), checkout),
                None => {
                    let dir = self.locked_checkout_on_disk(&name, locked);
                    (dir.clone(), dir)
                }
            };
            let manifest_path = dir.as_ref().map(|d| d.join("cmod.toml"));
            match (dir, manifest_path) {
                (Some(dir), Some(path)) if path.is_file() => {
                    let dep_manifest = Manifest::load(&path)?;
                    let declared = dep_manifest.all_dependencies();
                    let locked_deps: BTreeSet<&String> = locked.deps.iter().collect();
                    if declared.keys().collect::<BTreeSet<_>>() != locked_deps {
                        return Err(CmodError::LockfileOutdated);
                    }
                    // Its build edges, as the lock records them.
                    let declared_tools = &dep_manifest.build_dependencies;
                    let locked_tools: BTreeSet<&String> = locked.build_deps.iter().collect();
                    if declared_tools.keys().collect::<BTreeSet<_>>() != locked_tools {
                        return Err(CmodError::LockfileOutdated);
                    }
                    let edges = declared.iter().rev().chain(declared_tools.iter().rev());
                    for (dep_name, dep) in edges {
                        check_locked_declaration(dep_name, dep, lockfile)?;
                        let path_dir = match dep.path() {
                            Some(p) => {
                                Some(path_dependency_dir(checkout.as_deref(), &dir, dep_name, p)?)
                            }
                            None => None,
                        };
                        todo.push((dep_name.clone(), path_dir, checkout.clone()));
                    }
                }
                _ => {
                    let edges = locked
                        .deps
                        .iter()
                        .rev()
                        .chain(locked.build_deps.iter().rev());
                    for dep_name in edges {
                        todo.push((dep_name.clone(), None, None));
                    }
                }
            }
        }

        Ok(())
    }

    /// The checkout of the git package `name`, if it is on disk at its
    /// locked commit, cloned from its locked repository
    /// ([`git::is_checkout_of`]). Nothing is fetched or checked out.
    fn locked_checkout_on_disk(&self, name: &str, locked: &LockedPackage) -> Option<PathBuf> {
        let commit = locked.commit.as_deref()?;
        let url = locked.repo.as_deref()?;
        if url.starts_with("path:") {
            return None;
        }
        let dir = self.dep_repo_dir(name).ok()?;
        let repo = git2::Repository::open(&dir)
            .ok()
            .filter(|repo| git::is_checkout_of(repo, url))?;
        let head = repo.head().ok()?.peel_to_commit().ok()?.id();
        (head.to_string() == commit).then_some(dir)
    }

    /// Compute the local directory for a dependency's repo clone: one
    /// directory directly in the deps dir, for a name that can name one
    /// ([`cmod_core::types::check_dependency_name`]).
    fn dep_repo_dir(&self, name: &str) -> Result<PathBuf, CmodError> {
        dep_dir_in(&self.deps_dir, name)
    }

    /// The root manifest's version requirement on the git package `name`
    /// from the repository `key` ([`normalize_repo_url`]), if it declares
    /// that package without a pin.
    fn root_req(&self, name: &str, key: &str) -> Option<&RootReq> {
        self.root_reqs
            .get(name)
            .filter(|(root_url, _)| root_url == key)
            .map(|(_, req)| req)
    }

    /// Add a single dependency to an existing manifest and re-resolve.
    pub fn add_dependency(
        &mut self,
        manifest: &mut Manifest,
        dep_key: String,
        dep: Dependency,
        existing_lock: Option<&Lockfile>,
    ) -> Result<Lockfile, CmodError> {
        if manifest.dependencies.contains_key(&dep_key) {
            return Err(CmodError::DependencyAlreadyExists { name: dep_key });
        }

        manifest.dependencies.insert(dep_key, dep);
        self.resolve(manifest, existing_lock, false, false)
    }

    /// Remove a dependency from the manifest.
    pub fn remove_dependency(manifest: &mut Manifest, dep_key: &str) -> Result<(), CmodError> {
        if manifest.dependencies.remove(dep_key).is_none() {
            return Err(CmodError::DependencyNotFound {
                name: dep_key.to_string(),
            });
        }
        Ok(())
    }

    /// Check a lockfile for version conflicts across transitive dependencies.
    ///
    /// A conflict occurs when two packages depend on the same transitive dep
    /// but the lockfile only pins one version. This reports cases where
    /// different direct deps might need incompatible versions.
    ///
    /// A package's build-dependencies (ADR 0006, its `build_deps`) count
    /// as its requirements too, and are listed in `build_requesters`.
    pub fn check_conflicts(lockfile: &Lockfile) -> Vec<VersionConflict> {
        let mut dep_requesters: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut build_requesters: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for pkg in &lockfile.packages {
            for dep_name in &pkg.deps {
                dep_requesters
                    .entry(dep_name.clone())
                    .or_default()
                    .push(pkg.name.clone());
            }
            for dep_name in &pkg.build_deps {
                if pkg.deps.contains(dep_name) {
                    continue;
                }
                dep_requesters
                    .entry(dep_name.clone())
                    .or_default()
                    .push(pkg.name.clone());
                build_requesters
                    .entry(dep_name.clone())
                    .or_default()
                    .push(pkg.name.clone());
            }
        }

        let mut conflicts = Vec::new();
        for (dep_name, requesters) in &dep_requesters {
            if requesters.len() > 1 {
                conflicts.push(VersionConflict {
                    package: dep_name.clone(),
                    requesters: requesters.clone(),
                    build_requesters: build_requesters.remove(dep_name).unwrap_or_default(),
                    resolved_version: lockfile
                        .find_package(dep_name)
                        .map(|p| p.version.clone())
                        .unwrap_or_else(|| "unknown".to_string()),
                });
            }
        }

        conflicts
    }

    /// Explain why a specific dependency is included in the lockfile.
    ///
    /// Each package requiring it gives a line. A line is marked `(build)`
    /// (ADR 0006) when the requirement is there only for a tool: a build
    /// edge (the requester's `build_deps`), or a requester in `build_only`
    /// ([`Lockfile::build_only_packages`]). A tool of the root
    /// (`root_tools`: its build-dependencies that are not also its
    /// dependencies) is a direct dependency marked `(build)`.
    ///
    /// No lock entry is the root's, so a dependency no package requires is
    /// a direct one; so is one of the root's own dependencies (`root_deps`)
    /// that only tools require, or it would read as there only for them.
    pub fn explain_dep(
        lockfile: &Lockfile,
        dep_name: &str,
        root_deps: &BTreeSet<&str>,
        root_tools: &BTreeSet<&str>,
        build_only: &BTreeSet<String>,
    ) -> Vec<String> {
        let mut reasons = Vec::new();
        let mut only_tools = true;

        for pkg in &lockfile.packages {
            let build = if pkg.deps.iter().any(|d| d == dep_name) {
                build_only.contains(&pkg.name)
            } else if pkg.build_deps.iter().any(|d| d == dep_name) {
                true
            } else {
                continue;
            };
            only_tools &= build;
            reasons.push(format!(
                "{} (v{}) depends on {}{}",
                pkg.name,
                pkg.version,
                dep_name,
                if build { " (build)" } else { "" }
            ));
        }

        if lockfile.find_package(dep_name).is_some() {
            if root_tools.contains(dep_name) {
                reasons.push(format!("{} is a direct dependency (build)", dep_name));
            } else if only_tools && (reasons.is_empty() || root_deps.contains(dep_name)) {
                reasons.push(format!("{} is a direct dependency", dep_name));
            }
        }

        reasons
    }
}

/// An ABI compatibility warning detected during resolution.
#[derive(Debug, Clone)]
pub struct AbiWarning {
    /// Name of the dependency.
    pub package: String,
    /// Description of the ABI issue.
    pub reason: String,
}

impl Resolver {
    /// Check for ABI compatibility issues across resolved dependencies.
    ///
    /// Compares the project's ABI configuration against dependency metadata
    /// to detect potential incompatibilities.
    pub fn check_abi_compat(manifest: &Manifest, lockfile: &Lockfile) -> Vec<AbiWarning> {
        let mut warnings = Vec::new();

        let project_abi = manifest.abi.as_ref();
        let project_compat = manifest.compat.as_ref();

        // Extract project's minimum C++ standard
        let project_cpp = project_compat.and_then(|c| c.cpp.as_deref()).and_then(|s| {
            s.trim_start_matches(">=")
                .trim_start_matches("c++")
                .trim_start_matches("C++")
                .parse::<u32>()
                .ok()
        });

        // Check ABI variant consistency
        if let Some(abi_conf) = project_abi {
            let project_variant = abi_conf
                .variant
                .as_ref()
                .map(|v| format!("{:?}", v).to_lowercase());

            if let Some(ref variant) = project_variant {
                // Check that dependency platforms are compatible
                for pkg in &lockfile.packages {
                    // If the project requires a specific ABI variant, warn about
                    // dependencies that might not match (cross-platform builds)
                    if variant == "msvc" && pkg.name.contains("linux") {
                        warnings.push(AbiWarning {
                            package: pkg.name.clone(),
                            reason: format!(
                                "dependency '{}' may not be ABI-compatible with MSVC variant",
                                pkg.name
                            ),
                        });
                    }
                }
            }

            // Check min_cpp_standard against project
            if let (Some(abi_min_cpp), Some(proj_cpp)) = (
                abi_conf
                    .min_cpp_standard
                    .as_deref()
                    .and_then(|s| s.parse::<u32>().ok()),
                project_cpp,
            ) {
                if proj_cpp < abi_min_cpp {
                    warnings.push(AbiWarning {
                        package: manifest.package.name.clone(),
                        reason: format!(
                            "project C++ standard ({}) is below ABI minimum requirement ({})",
                            proj_cpp, abi_min_cpp
                        ),
                    });
                }
            }
        }

        // Check for mixed ABI (itanium + msvc) in the dependency graph
        if let Some(compat) = project_compat {
            if let Some(ref project_abi_variant) = compat.abi {
                let project_abi_str = format!("{:?}", project_abi_variant).to_lowercase();
                for pkg in &lockfile.packages {
                    // Flag cross-ABI dependencies based on target platform hints
                    let is_msvc_dep = pkg.name.contains("msvc") || pkg.name.contains("windows");
                    let is_itanium_dep = pkg.name.contains("linux") || pkg.name.contains("darwin");

                    if project_abi_str == "msvc" && is_itanium_dep {
                        warnings.push(AbiWarning {
                            package: pkg.name.clone(),
                            reason: "potential ABI mismatch: itanium-style dep in MSVC project"
                                .to_string(),
                        });
                    } else if project_abi_str == "itanium" && is_msvc_dep {
                        warnings.push(AbiWarning {
                            package: pkg.name.clone(),
                            reason: "potential ABI mismatch: MSVC-style dep in itanium project"
                                .to_string(),
                        });
                    }
                }
            }
        }

        warnings
    }
}

/// A version conflict where multiple packages depend on the same transitive dep.
#[derive(Debug, Clone)]
pub struct VersionConflict {
    /// Name of the conflicted package.
    pub package: String,
    /// Packages that depend on this package, its build-dependents
    /// included.
    pub requesters: Vec<String>,
    /// Those of `requesters` that require it as a build-dependency (ADR
    /// 0006): a tool they run, not a library they link.
    pub build_requesters: Vec<String>,
    /// The version that was resolved.
    pub resolved_version: String,
}

/// Whether a reused lock entry's commit is checked out (see
/// [`locked_checkout`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockedCheckout {
    /// The checkout is at the locked commit.
    Ready,
    /// Offline, and the locked commit is not on disk.
    Offline,
    /// The repository, fetched, does not have the locked commit.
    Missing,
}

/// Check out the locked commit of `locked` in `repo_dir`, its checkout in
/// `deps_dir`: as it is when already there, from the objects on disk when
/// they have it, or else fetched from `url` (except `offline`). Only a
/// checkout of `url`'s repository ([`git::is_checkout_of`]) is used.
fn locked_checkout(
    url: &str,
    deps_dir: &Path,
    repo_dir: &Path,
    locked: &LockedPackage,
    offline: bool,
) -> Result<LockedCheckout, CmodError> {
    let Some(oid) = locked
        .commit
        .as_deref()
        .and_then(|c| git2::Oid::from_str(c).ok())
    else {
        return Ok(if offline {
            LockedCheckout::Offline
        } else {
            LockedCheckout::Missing
        });
    };
    let at_commit = |repo: &git2::Repository| -> Result<bool, CmodError> {
        let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        if head.is_some_and(|c| c.id() == oid) {
            return Ok(true);
        }
        if repo.find_commit(oid).is_err() {
            return Ok(false);
        }
        git::checkout_commit(repo, oid)?;
        Ok(true)
    };
    // A checkout on disk is reused only when it is one of `url`'s
    // repository: its origin, the URL it was cloned from, names it. Any
    // other is left to `fetch_checkout`, which replaces cmod's own and
    // refuses the rest, and offline is not read at all.
    if let Ok(repo) = git2::Repository::open(repo_dir) {
        if git::is_checkout_of(&repo, url) && at_commit(&repo)? {
            return Ok(LockedCheckout::Ready);
        }
    }
    if offline {
        return Ok(LockedCheckout::Offline);
    }
    let repo = git::fetch_checkout(url, deps_dir, repo_dir)?;
    Ok(if at_commit(&repo)? {
        LockedCheckout::Ready
    } else {
        LockedCheckout::Missing
    })
}

/// The checkout directory of the package `name` in `deps_dir`, if `name`
/// can name one ([`cmod_core::types::check_dependency_name`]).
fn dep_dir_in(deps_dir: &Path, name: &str) -> Result<PathBuf, CmodError> {
    cmod_core::types::check_dependency_name(name)
        .map_err(|reason| CmodError::InvalidManifest { reason })?;
    Ok(deps_dir.join(cmod_core::types::sanitize_package_name_for_path(name)))
}

/// Carry the lock entries of `deps` and `build_deps` (the locked
/// dependencies and build-dependencies of `name`), and theirs, over from
/// `existing_lock` as they are: offline, when `name` is not on disk to read
/// them from. A dependency the lock does not have cannot be resolved
/// without fetching `name`, and is an error, as is an entry from elsewhere
/// than a root declaration of its name (`root_sources`) names.
fn carry_locked_deps(
    name: &str,
    deps: &[String],
    build_deps: &[String],
    existing_lock: Option<&Lockfile>,
    deps_dir: &Path,
    root_sources: &BTreeMap<String, (Source, String)>,
    state: &mut Resolution,
) -> Result<(), CmodError> {
    // (declarer, dependency, whether it is a build-dependency), popped in
    // order.
    let edges = |parent: &str, deps: &[String], build_deps: &[String]| {
        let deps = deps.iter().map(|d| (d.clone(), false));
        let tools = build_deps.iter().map(|d| (d.clone(), true));
        deps.chain(tools)
            .rev()
            .map(|(d, build)| (parent.to_string(), d, build))
            .collect::<Vec<_>>()
    };
    let mut todo = edges(name, deps, build_deps);
    while let Some((parent, dep, build)) = todo.pop() {
        if state.claims.contains_key(&dep) {
            continue;
        }
        state.claim_dir(&dep, &declarer(&parent, build))?;
        let pkg = existing_lock
            .and_then(|lock| lock.find_package(&dep))
            .ok_or_else(|| CmodError::GitError {
                reason: format!(
                    "cannot resolve '{}', a dependency of '{}', in offline mode: \
                     cmod.lock does not have it and '{}' is not checked out",
                    dep, parent, parent
                ),
            })?;
        let repo_url = pkg.repo.clone().unwrap_or_default();
        let (local_path, source) = match repo_url.strip_prefix("path:") {
            Some(path) => (PathBuf::from(path), Source::LockedPath),
            None => (
                dep_dir_in(deps_dir, &dep)?,
                Source::Git(normalize_repo_url(&repo_url)?),
            ),
        };
        // A name the root declares comes from what the root names.
        if let Some((root_source, declaration)) = root_sources.get(&dep) {
            if !same_source(&source, root_source) {
                return Err(CmodError::UnresolvableConstraints {
                    name: dep.clone(),
                    reason: format!(
                        "{} declares it as {}, and cmod.lock has it from {} for '{}': a \
                         name is one package, so every declaration of it must name the \
                         same repository or path: run `cmod resolve` online",
                        ROOT_DECLARER, declaration, repo_url, parent
                    ),
                });
            }
        }
        let version = version::parse_version(&pkg.version)?;
        state.claims.insert(
            dep.clone(),
            Claim {
                declarer: declarer(&parent, build),
                declaration: format!("{} (cmod.lock)", repo_url),
                source,
                version: version.clone(),
                commit: pkg.commit.clone().unwrap_or_default(),
                repo_dir: None,
            },
        );
        state.resolved.insert(
            dep.clone(),
            ResolvedDep {
                name: dep.clone(),
                version,
                repo_url,
                commit: pkg.commit.clone().unwrap_or_default(),
                hash: pkg.hash.clone().unwrap_or_default(),
                local_path,
                deps: pkg.deps.clone(),
                build_deps: pkg.build_deps.clone(),
            },
        );
        todo.extend(edges(&dep, &pkg.deps, &pkg.build_deps));
    }
    Ok(())
}

/// Check one declaration of `name` against its lock entry (`--locked`): the
/// entry exists, and records the pinned source or a version the
/// requirement accepts. A path dependency is not resolved by version, so
/// its requirement is not checked.
fn check_locked_declaration(
    name: &str,
    dep: &Dependency,
    lockfile: &Lockfile,
) -> Result<(), CmodError> {
    let locked = lockfile
        .find_package(name)
        .ok_or(CmodError::LockfileOutdated)?;
    check_locked_source(name, dep, locked)?;
    if dep.is_path() {
        return Ok(());
    }
    match check_pin(dep, locked) {
        PinCheck::Mismatch => return Err(CmodError::LockfileOutdated),
        PinCheck::Matches | PinCheck::NeedsGit => {}
        PinCheck::NotPinned => {
            if let Some(req_str) = dep.version_req() {
                let req = version::parse_version_req(req_str)?;
                let locked_ver = version::parse_version(&locked.version)?;
                if !req.matches(&locked_ver) {
                    return Err(CmodError::LockfileOutdated);
                }
            }
        }
    }
    Ok(())
}

/// One name, one package: the lock entry `locked` of `name` must come from
/// what the declaration `dep` names (`--locked`).
fn check_locked_source(
    name: &str,
    dep: &Dependency,
    locked: &LockedPackage,
) -> Result<(), CmodError> {
    let locked_path = locked
        .repo
        .as_deref()
        .is_some_and(|repo| repo.starts_with("path:"));
    let same = if dep.is_path() {
        locked.repo.is_none() || locked_path
    } else {
        let url = normalize_repo_url(&Manifest::resolve_dep_url(name, dep))?;
        !locked.repo.as_deref().is_some_and(|repo| {
            locked_path || normalize_repo_url(repo).map_or(true, |repo| repo != url)
        })
    };
    if same {
        Ok(())
    } else {
        Err(CmodError::LockfileOutdated)
    }
}

/// The directory of the path dependency `name`, declared as `path` by the
/// manifest in `declarer_dir`: `path` relative to that directory.
///
/// In a fetched package (`checkout` is its checkout, which holds
/// `declarer_dir`) the directory must stay inside the checkout: `path` is
/// not absolute, its `..` do not climb out of it, and no link in the
/// checkout leads out of it. A package from a repository builds from that
/// repository's files only.
pub fn path_dependency_dir(
    checkout: Option<&Path>,
    declarer_dir: &Path,
    name: &str,
    path: &Path,
) -> Result<PathBuf, CmodError> {
    let Some(checkout) = checkout else {
        return Ok(declarer_dir.join(path));
    };
    let outside = |why: &str| CmodError::SecurityViolation {
        reason: format!(
            "path dependency '{}' ({}) of a fetched package {}: a fetched package's \
             path dependencies must stay inside its checkout ({})",
            name,
            path.display(),
            why,
            checkout.display()
        ),
    };
    use std::path::Component;
    if path.has_root() || path.components().any(|c| matches!(c, Component::Prefix(_))) {
        return Err(outside("is absolute"));
    }
    // Windows drops a trailing dot or space from a name outside verbatim
    // paths (`.. ` opens `..`), so a part that ends in one could resolve
    // elsewhere than the form checked here. Such names are not portable
    // anyway: refuse them everywhere.
    if path.components().any(|c| {
        matches!(c, Component::Normal(part)
            if part.to_string_lossy().ends_with(['.', ' ']))
    }) {
        return Err(outside("has a part ending in a dot or a space"));
    }
    let within = declarer_dir
        .strip_prefix(checkout)
        .map_err(|_| outside("is declared outside the checkout"))?;
    let mut parts = Vec::new();
    for component in within.components().chain(path.components()) {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(outside("leaves the checkout"));
                }
            }
            Component::Normal(part) => parts.push(part),
            Component::RootDir | Component::Prefix(_) => return Err(outside("is absolute")),
        }
    }
    // Every part of the directory that exists must resolve inside the
    // checkout, links followed: a missing directory under a link out of it
    // would be read there once created, and a manifest above it found
    // there. A link that leads nowhere is refused too.
    let root = checkout
        .canonicalize()
        .map_err(|_| outside("cannot be checked, as the checkout is not on disk"))?;
    let mut dir = checkout.to_path_buf();
    let mut exists = true;
    for part in parts {
        dir.push(part);
        exists = exists && std::fs::symlink_metadata(&dir).is_ok();
        if exists && !dir.canonicalize().is_ok_and(|real| real.starts_with(&root)) {
            return Err(outside("leads out of it through a symbolic link"));
        }
    }
    Ok(dir)
}

/// A declaration of `name` as errors show it: its repository and pin or
/// version requirement, or its path.
fn describe_declaration(name: &str, dep: &Dependency) -> String {
    if let Some(path) = dep.path() {
        return format!("path '{}'", path.display());
    }
    let url = Manifest::resolve_dep_url(name, dep);
    let what = match (check_pin_kind(dep), dep.version_req()) {
        (Some((kind, value)), _) => format!("{} {}", kind, value),
        (None, Some(req)) => req.to_string(),
        (None, None) => "any version".to_string(),
    };
    format!("{} ({})", url, what)
}

/// A dependency's pin, with precedence as resolution has it: `rev`, then
/// `tag`, then `branch`.
fn check_pin_kind(dep: &Dependency) -> Option<(&'static str, &str)> {
    let Dependency::Detailed(d) = dep else {
        return None;
    };
    if let Some(rev) = &d.rev {
        Some(("rev", rev))
    } else if let Some(tag) = &d.tag {
        Some(("tag", tag))
    } else {
        d.branch.as_deref().map(|branch| ("branch", branch))
    }
}

/// `dep` (a declaration of a git package) with `root`'s `rev` or `tag` pin
/// in place of its own pin and version requirement: it still names its own
/// repository URL, so the lock records what it did before.
fn with_pin_of(dep: &Dependency, root: &Dependency) -> Dependency {
    let Dependency::Detailed(root) = root else {
        return dep.clone();
    };
    let mut pinned = match dep {
        Dependency::Detailed(d) => d.clone(),
        Dependency::Simple(_) => DetailedDependency {
            version: None,
            git: None,
            branch: None,
            rev: None,
            tag: None,
            path: None,
            features: vec![],
            optional: false,
            default_features: true,
            workspace: false,
        },
    };
    pinned.version = root.version.clone();
    pinned.rev = root.rev.clone();
    pinned.tag = root.tag.clone();
    pinned.branch = None;
    Dependency::Detailed(pinned)
}

/// `path` with symlinks and `..` resolved, or as given when it does not
/// exist.
fn canonical_dir(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Check a declaration of `name` by `from` against the package `name` was
/// already resolved to: the same repository or path, and a pin or version
/// requirement that accepts the commit chosen.
fn check_claim(
    name: &str,
    dep: &Dependency,
    from: &str,
    at: Place<'_>,
    claim: &Claim,
) -> Result<(), CmodError> {
    if !same_source(&claim.source, &declared_source(name, dep, at)?) {
        return Err(not_one_package(
            name,
            &claim.declarer,
            &claim.declaration,
            from,
            dep,
        ));
    }
    if !accepts(dep, claim) {
        return Err(CmodError::UnresolvableConstraints {
            name: name.to_string(),
            reason: format!(
                "{} declares it as {}, which does not accept {} ({}), resolved for {} \
                 ({}): a name is resolved to one version. Constrain '{}' in \
                 the root manifest to a version every declaration accepts",
                from,
                describe_declaration(name, dep),
                claim.version,
                claim.commit.chars().take(8).collect::<String>(),
                claim.declarer,
                claim.declaration,
                name
            ),
        });
    }
    Ok(())
}

/// Where the declaration `dep` of `name`, found `at` its place, says the
/// package comes from.
fn declared_source(name: &str, dep: &Dependency, at: Place<'_>) -> Result<Source, CmodError> {
    Ok(match dep.path() {
        Some(path) => Source::Path(canonical_dir(&path_dependency_dir(
            at.checkout,
            at.dir,
            name,
            path,
        )?)),
        None => Source::Git(normalize_repo_url(&Manifest::resolve_dep_url(name, dep))?),
    })
}

/// Whether a package from `claimed` is the one `declared` names.
fn same_source(claimed: &Source, declared: &Source) -> bool {
    match (claimed, declared) {
        (Source::LockedPath, Source::Path(_)) => true,
        (claimed, declared) => claimed == declared,
    }
}

/// The error for `from`'s declaration `dep` of `name`, which `declarer`
/// declared as `declaration` from another repository or path.
fn not_one_package(
    name: &str,
    declarer: &str,
    declaration: &str,
    from: &str,
    dep: &Dependency,
) -> CmodError {
    CmodError::UnresolvableConstraints {
        name: name.to_string(),
        reason: format!(
            "{} declares it as {}, and {} as {}: a name is one package, so every \
             declaration of it must name the same repository or path: make them agree",
            declarer,
            declaration,
            from,
            describe_declaration(name, dep)
        ),
    }
}

/// Whether the declaration `dep` accepts the package `claim` chose: its
/// pin names the chosen commit, or its version requirement matches the
/// chosen version or a version tag on the chosen commit. What only the
/// repository can tell is accepted when the checkout is not on disk.
fn accepts(dep: &Dependency, claim: &Claim) -> bool {
    if dep.is_path() {
        return true;
    }
    let repo = claim
        .repo_dir
        .as_deref()
        .and_then(|dir| git2::Repository::open(dir).ok());
    let oid = git2::Oid::from_str(&claim.commit).ok();
    let resolves_to_claim = |rev: &str| match (&repo, oid) {
        (Some(repo), Some(oid)) => git::resolve_commit(repo, rev).is_ok_and(|o| o == oid),
        _ => true,
    };
    match check_pin_kind(dep) {
        Some(("rev", rev)) => {
            let is_hex = rev.len() >= 4 && rev.chars().all(|c| c.is_ascii_hexdigit());
            if is_hex {
                claim.commit.starts_with(&rev.to_ascii_lowercase())
            } else {
                resolves_to_claim(rev)
            }
        }
        Some(("tag", tag)) => match &repo {
            Some(_) => resolves_to_claim(&format!("refs/tags/{}", tag)),
            None => Version::parse(tag.strip_prefix('v').unwrap_or(tag))
                .map_or(true, |v| v == claim.version),
        },
        Some((_, branch)) => match (&repo, oid) {
            (Some(repo), Some(oid)) => git::resolve_branch(repo, branch).is_ok_and(|head| {
                git::commit_reachable_from(repo, &oid.to_string(), head).is_some()
            }),
            _ => true,
        },
        None => {
            let Some(req) = dep.version_req() else {
                return true;
            };
            let Ok(req) = version::parse_version_req(req) else {
                return false;
            };
            req.matches(&claim.version)
                || match (&repo, oid) {
                    (Some(repo), Some(oid)) => git::list_version_tags(repo)
                        .unwrap_or_default()
                        .iter()
                        .any(|(v, o)| *o == oid && req.matches(v)),
                    _ => false,
                }
        }
    }
}

/// How a locked package relates to a dependency's source pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PinCheck {
    /// No `rev`/`tag`/`branch`: the semver requirement decides.
    NotPinned,
    /// The lock provably records the pinned source.
    Matches,
    /// The lock provably records a different source.
    Mismatch,
    /// Only the Git repo can tell (a branch, a symbolic rev, a non-semver tag).
    NeedsGit,
}

/// Compare a locked package with the dependency's `rev`/`tag`/`branch` pin,
/// using the same precedence as resolution (rev, then tag, then branch).
///
/// A pinned dependency never resolves through its semver requirement, so its
/// lock entry is not checked against it either.
fn check_pin(dep: &Dependency, locked: &LockedPackage) -> PinCheck {
    let Dependency::Detailed(d) = dep else {
        return PinCheck::NotPinned;
    };
    if let Some(rev) = &d.rev {
        let is_hex = rev.len() >= 4 && rev.chars().all(|c| c.is_ascii_hexdigit());
        if !is_hex {
            return PinCheck::NeedsGit;
        }
        let rev = rev.to_ascii_lowercase();
        return match &locked.commit {
            Some(commit) if commit.starts_with(&rev) => PinCheck::Matches,
            _ => PinCheck::Mismatch,
        };
    }
    if let Some(tag) = &d.tag {
        let Ok(tag_ver) = Version::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
            return PinCheck::NeedsGit;
        };
        return match version::parse_version(&locked.version) {
            Ok(locked_ver) if locked_ver == tag_ver => PinCheck::Matches,
            _ => PinCheck::Mismatch,
        };
    }
    if d.branch.is_some() {
        return PinCheck::NeedsGit;
    }
    PinCheck::NotPinned
}

/// Check the build edges of a resolved graph (ADR 0006 section 1): for
/// every build-dependency of the root and of each resolved package,
///
/// - the declarer is not in the tool's host closure (the tool, and what it
///   reaches through both kinds of edge): a package cannot need itself as
///   a tool, directly or transitively;
/// - the tool is a `type = "binary"` package;
/// - no package in the host closure is a `shared-lib`: tools link
///   statically and run without an rpath or a DLL beside them.
///
/// `manifests` are the resolved packages' manifests. A package whose
/// directory is not on disk (carried over from the lock offline) cannot be
/// checked and is not; one on disk without a `cmod.toml` is not a binary.
/// Cycles of `[dependencies]` alone are left as they were.
fn check_build_graph(
    root: &Manifest,
    resolved: &BTreeMap<String, ResolvedDep>,
    manifests: &BTreeMap<String, Manifest>,
) -> Result<(), CmodError> {
    let build_type = |name: &str| {
        manifests.get(name).map(|m| {
            m.build
                .as_ref()
                .and_then(|b| b.build_type)
                .unwrap_or_default()
        })
    };
    let type_name = |t: BuildType| match t {
        BuildType::Binary => "binary",
        BuildType::StaticLib => "static-lib",
        BuildType::SharedLib => "shared-lib",
    };
    // (declaring package, or `None` for the root; tool)
    let edges = root
        .build_dependencies
        .keys()
        .map(|tool| (None, tool.as_str()))
        .chain(resolved.iter().flat_map(|(name, dep)| {
            dep.build_deps
                .iter()
                .map(move |tool| (Some(name.as_str()), tool.as_str()))
        }));
    for (from, tool) in edges {
        let Some(tool_dep) = resolved.get(tool) else {
            continue;
        };
        let who = from.map_or(ROOT_BUILD_DECLARER.to_string(), |n| declarer(n, true));
        // The host closure, breadth first, with the edge each package was
        // first reached through.
        let mut reached: BTreeMap<&str, (&str, bool)> = BTreeMap::new();
        let mut order = vec![tool];
        let mut i = 0;
        while i < order.len() {
            let name = order[i];
            i += 1;
            let Some(dep) = resolved.get(name) else {
                continue;
            };
            let next = dep.deps.iter().map(|d| (d, false));
            for (d, build) in next.chain(dep.build_deps.iter().map(|d| (d, true))) {
                if d != tool && !reached.contains_key(d.as_str()) {
                    reached.insert(d, (name, build));
                    order.push(d);
                }
            }
        }
        // `tool -> a -[build]-> b`, the way the closure reached `name`.
        let path_to = |name: &str| {
            let mut hops = vec![name.to_string()];
            let mut at = name;
            while let Some((parent, build)) = reached.get(at) {
                hops.push(if *build { " -[build]-> " } else { " -> " }.to_string());
                hops.push(parent.to_string());
                at = parent;
            }
            hops.reverse();
            hops.concat()
        };
        if let Some(from) = from.filter(|f| order.contains(f)) {
            let rest = if from == tool {
                String::new()
            } else {
                path_to(from)
                    .strip_prefix(tool)
                    .unwrap_or_default()
                    .to_string()
            };
            return Err(CmodError::CircularDependency {
                cycle: format!(
                    "{} -[build]-> {}{}: '{}' needs itself to build the tool '{}' its \
                     [[generate]] steps run; a package cannot be its own tool, directly or \
                     through the tool's dependencies",
                    from, tool, rest, from, tool
                ),
            });
        }
        match build_type(tool) {
            Some(BuildType::Binary) => {}
            Some(other) => {
                return Err(CmodError::UnresolvableConstraints {
                    name: tool.to_string(),
                    reason: format!(
                        "{} declares it, and it is a `{}` package; a build-dependency must \
                         be a `type = \"binary\"` package, the tool its [[generate]] steps run",
                        who,
                        type_name(other)
                    ),
                })
            }
            None if tool_dep.local_path.is_dir() => {
                return Err(CmodError::UnresolvableConstraints {
                    name: tool.to_string(),
                    reason: format!(
                        "{} declares it, and it has no cmod.toml in {}; a build-dependency \
                         must be a `type = \"binary\"` package",
                        who,
                        tool_dep.local_path.display()
                    ),
                })
            }
            None => {}
        }
        if let Some(shared) = order
            .iter()
            .find(|name| build_type(name) == Some(BuildType::SharedLib))
        {
            return Err(CmodError::UnresolvableConstraints {
                name: shared.to_string(),
                reason: format!(
                    "it is a `shared-lib` package in the host closure of the tool '{}' ({}), \
                     which {} declares: a tool links statically and runs without an rpath \
                     or a DLL beside it, so no package it needs may be a `shared-lib`",
                    tool,
                    path_to(shared),
                    who
                ),
            });
        }
    }
    Ok(())
}

/// Check a dependency's compat constraints against the project manifest's toolchain.
///
/// If the dependency declares `[compat] cpp = ">=23"` and the project toolchain is C++20,
/// this returns an error. Platform constraints are also checked against the resolved target.
fn check_dep_compat(
    dep_name: &str,
    dep_manifest: &Manifest,
    project_manifest: &Manifest,
) -> Result<(), CmodError> {
    let compat = match dep_manifest.compat.as_ref() {
        Some(c) => c,
        None => return Ok(()), // No compat constraints declared
    };

    // Check C++ standard constraint
    if let Some(ref cpp_req) = compat.cpp {
        if let Some(ref tc) = project_manifest.toolchain {
            if let Some(ref project_std) = tc.cxx_standard {
                if !check_cpp_constraint(project_std, cpp_req) {
                    return Err(CmodError::UnresolvableConstraints {
                        name: dep_name.to_string(),
                        reason: format!(
                            "dependency requires C++ standard {} but project toolchain is C++{}",
                            cpp_req, project_std
                        ),
                    });
                }
            }
        }
    }

    // Check platform constraints
    if !compat.platforms.is_empty() {
        let target = project_manifest
            .toolchain
            .as_ref()
            .and_then(|tc| tc.target.as_deref());

        if let Some(target_triple) = target {
            if !compat
                .platforms
                .iter()
                .any(|p| target_triple.contains(p.as_str()))
            {
                return Err(CmodError::UnresolvableConstraints {
                    name: dep_name.to_string(),
                    reason: format!(
                        "dependency only supports platforms {:?} but project target is '{}'",
                        compat.platforms, target_triple
                    ),
                });
            }
        }
    }

    Ok(())
}

/// Check whether a project's C++ standard satisfies a constraint string.
///
/// Supports `">=NN"`, `">NN"`, `"NN"` (exact), and `"<=NN"` forms.
fn check_cpp_constraint(project_std: &str, constraint: &str) -> bool {
    let project_num: u32 = match project_std.parse() {
        Ok(n) => n,
        Err(_) => return true, // Can't parse, assume compatible
    };

    let constraint = constraint.trim();
    if let Some(rest) = constraint.strip_prefix(">=") {
        let req: u32 = match rest.trim().parse() {
            Ok(n) => n,
            Err(_) => return true,
        };
        project_num >= req
    } else if let Some(rest) = constraint.strip_prefix("<=") {
        let req: u32 = match rest.trim().parse() {
            Ok(n) => n,
            Err(_) => return true,
        };
        project_num <= req
    } else if let Some(rest) = constraint.strip_prefix('>') {
        let req: u32 = match rest.trim().parse() {
            Ok(n) => n,
            Err(_) => return true,
        };
        project_num > req
    } else if let Some(rest) = constraint.strip_prefix('<') {
        let req: u32 = match rest.trim().parse() {
            Ok(n) => n,
            Err(_) => return true,
        };
        project_num < req
    } else {
        // Exact match
        let req: u32 = match constraint.parse() {
            Ok(n) => n,
            Err(_) => return true,
        };
        project_num >= req
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmod_core::manifest::{DetailedDependency, Package};
    use std::collections::BTreeMap;

    fn minimal_manifest() -> Manifest {
        Manifest {
            package: Package {
                name: "test".to_string(),
                version: "0.1.0".to_string(),
                edition: None,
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

    #[test]
    fn test_resolve_empty_deps() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let manifest = minimal_manifest();

        let lockfile = resolver.resolve(&manifest, None, false, false).unwrap();
        assert!(lockfile.is_empty());
    }

    #[test]
    fn test_resolve_locked_without_lockfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let manifest = minimal_manifest();

        let result = resolver.resolve(&manifest, None, true, false);
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_locked_with_valid_lockfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "test_dep".to_string(),
            Dependency::Simple("^1.0".to_string()),
        );

        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(LockedPackage {
            name: "test_dep".to_string(),
            version: "1.2.0".to_string(),
            source: Some("git".to_string()),
            repo: Some("https://test_dep.git".to_string()),
            commit: Some("abc123".to_string()),
            hash: Some("sha256:deadbeef".to_string()),
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let result = resolver
            .resolve(&manifest, Some(&lockfile), true, false)
            .unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].version, "1.2.0");

        // The entry must come from the repository the manifest names (the
        // same once normalised): one locked from another is outdated.
        let mut other = lockfile.packages[0].clone();
        other.repo = Some("https://example.com/test_dep".to_string());
        lockfile.upsert_package(other);
        assert!(matches!(
            resolver.resolve(&manifest, Some(&lockfile), true, false),
            Err(CmodError::LockfileOutdated)
        ));
    }

    #[test]
    fn test_resolve_locked_with_outdated_lockfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "test_dep".to_string(),
            Dependency::Simple("^2.0".to_string()),
        );

        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(LockedPackage {
            name: "test_dep".to_string(),
            version: "1.2.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let result = resolver.resolve(&manifest, Some(&lockfile), true, false);
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_path_dependency() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "local_lib".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./libs/local")),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        let lockfile = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lockfile.packages.len(), 1);
        assert_eq!(lockfile.packages[0].name, "local_lib");
    }

    /// A dependency's manifest that does not load (here, a misspelled cfg
    /// key) fails the resolve, naming that manifest. Skipping it would lock
    /// the dependency without its own dependencies.
    #[test]
    fn test_resolve_path_dependency_with_invalid_manifest_fails() {
        let tmp = tempfile::TempDir::new().unwrap();
        let lib = tmp.path().join("lib");
        let inner = tmp.path().join("inner");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(
            inner.join("cmod.toml"),
            "[package]\nname = \"inner\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            lib.join("cmod.toml"),
            format!(
                "[package]\nname = \"lib\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\ninner = {{ path = {:?} }}\n\n\
                 [target.'cfg(taget_os = \"linux\")'.dependencies]\n\
                 extra = {{ path = {:?} }}\n",
                inner.display().to_string(),
                inner.display().to_string(),
            ),
        )
        .unwrap();

        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "lib".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: None,
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(lib.clone()),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("taget_os"), "{}", err);
        assert!(
            err.contains(&lib.join("cmod.toml").display().to_string()),
            "{}",
            err
        );

        // The same manifest with a valid key resolves, with `inner` locked.
        let fixed = std::fs::read_to_string(lib.join("cmod.toml"))
            .unwrap()
            .replace("taget_os", "target_os");
        std::fs::write(lib.join("cmod.toml"), fixed).unwrap();
        let lockfile = resolver.resolve(&manifest, None, false, false).unwrap();
        let names: Vec<_> = lockfile.packages.iter().map(|p| p.name.as_str()).collect();
        assert!(
            names.contains(&"lib") && names.contains(&"inner"),
            "{:?}",
            names
        );
    }

    #[test]
    fn test_resolve_offline_fails_for_git_dep() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "github.com/test/dep".to_string(),
            Dependency::Simple("^1.0".to_string()),
        );

        let result = resolver.resolve(&manifest, None, false, true);
        assert!(result.is_err());
    }

    #[test]
    fn test_add_dependency() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();

        let dep = Dependency::Detailed(DetailedDependency {
            version: Some("0.1.0".to_string()),
            git: None,
            branch: None,
            rev: None,
            tag: None,
            path: Some(PathBuf::from("./local")),
            features: vec![],
            optional: false,
            default_features: true,
            workspace: false,
        });

        let lockfile = resolver
            .add_dependency(&mut manifest, "my_dep".to_string(), dep, None)
            .unwrap();

        assert!(manifest.dependencies.contains_key("my_dep"));
        assert_eq!(lockfile.packages.len(), 1);
    }

    #[test]
    fn test_add_duplicate_dependency() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();

        manifest.dependencies.insert(
            "existing".to_string(),
            Dependency::Simple("^1.0".to_string()),
        );

        let dep = Dependency::Simple("^2.0".to_string());
        let result = resolver.add_dependency(&mut manifest, "existing".to_string(), dep, None);

        assert!(result.is_err());
    }

    #[test]
    fn test_remove_dependency() {
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert("pkg".to_string(), Dependency::Simple("^1.0".to_string()));

        Resolver::remove_dependency(&mut manifest, "pkg").unwrap();
        assert!(manifest.dependencies.is_empty());
    }

    #[test]
    fn test_remove_nonexistent_dependency() {
        let mut manifest = minimal_manifest();
        let result = Resolver::remove_dependency(&mut manifest, "nonexistent");
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_reuses_locked_version() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            "dep_a".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./a")),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        // First resolve
        let lock1 = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lock1.packages.len(), 1);

        // Second resolve with existing lock — should reuse
        let lock2 = resolver
            .resolve(&manifest, Some(&lock1), false, false)
            .unwrap();
        assert_eq!(lock2.packages.len(), 1);
        assert_eq!(lock2.packages[0].version, lock1.packages[0].version);
    }

    #[test]
    fn test_resolve_with_features_filters_optional_deps() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();

        // Add a required dep
        manifest.dependencies.insert(
            "required".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./required")),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        // Add an optional dep
        manifest.dependencies.insert(
            "optional_dep".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./optional")),
                features: vec![],
                optional: true,
                default_features: true,
                workspace: false,
            }),
        );

        // Without features — optional dep should be excluded
        let lock = resolver
            .resolve_with_features(&manifest, None, false, false, &[], false)
            .unwrap();
        assert_eq!(lock.packages.len(), 1);
        assert_eq!(lock.packages[0].name, "required");
    }

    #[test]
    fn test_resolve_with_features_includes_activated_optional() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();

        // Add an optional dep
        manifest.dependencies.insert(
            "optional_dep".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./optional")),
                features: vec![],
                optional: true,
                default_features: true,
                workspace: false,
            }),
        );

        // Add feature that activates optional dep
        let mut features = BTreeMap::new();
        features.insert("extra".to_string(), vec!["dep:optional_dep".to_string()]);
        manifest.features = features;

        // With --features extra — optional dep should be included
        let lock = resolver
            .resolve_with_features(&manifest, None, false, false, &["extra".to_string()], false)
            .unwrap();
        assert_eq!(lock.packages.len(), 1);
        assert_eq!(lock.packages[0].name, "optional_dep");
    }

    #[test]
    fn test_resolve_locks_every_targets_dependencies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        // `win_dep`'s own manifest has a target block of its own.
        std::fs::create_dir_all(dir.join("win_dep")).unwrap();
        std::fs::write(
            dir.join("win_dep/cmod.toml"),
            format!(
                "[package]\nname = \"win_dep\"\nversion = \"0.1.0\"\n\n\
                 [target.'cfg(target_env = \"msvc\")'.dependencies]\n\
                 msvc_only = {{ path = '{}' }}\n",
                dir.join("msvc_only").display()
            ),
        )
        .unwrap();
        let manifest = Manifest::from_str(&format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\nbase_lib = {{ path = '{base}' }}\n\n\
             [target.'cfg(target_os = \"linux\")'.dependencies]\n\
             linux_only = {{ path = '{linux}' }}\n\n\
             [target.'cfg(windows)'.dependencies]\n\
             win_dep = {{ path = '{win}' }}\n\n\
             [target.aarch64-apple-darwin.dependencies]\n\
             mac_only = {{ path = '{mac}' }}\n",
            base = dir.join("base").display(),
            linux = dir.join("linux_only").display(),
            win = dir.join("win_dep").display(),
            mac = dir.join("mac_only").display(),
        ))
        .unwrap();

        let mut resolver = Resolver::new(dir.join("deps"));
        let lock = resolver
            .resolve_with_features(&manifest, None, false, false, &[], false)
            .unwrap();
        let names: Vec<&str> = lock.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["base_lib", "linux_only", "mac_only", "msvc_only", "win_dep"],
            "every target block is locked, the dependencies' own included"
        );
        assert_eq!(
            lock.find_package("win_dep").unwrap().deps,
            vec!["msvc_only".to_string()]
        );

        // The same lock again, whatever the host: nothing reads the target.
        let again = Resolver::new(dir.join("deps"))
            .resolve_with_features(&manifest, Some(&lock), false, false, &[], false)
            .unwrap();
        assert_eq!(
            toml::to_string(&again).unwrap(),
            toml::to_string(&lock).unwrap()
        );

        // A lock made on any host passes `--locked`.
        assert!(resolver
            .resolve_with_features(&manifest, Some(&lock), true, false, &[], false)
            .is_ok());
        // One that lacks another target's dependency (as `cmod resolve
        // --target` used to write) is outdated.
        let mut filtered = lock.clone();
        filtered.packages.retain(|p| p.name != "win_dep");
        assert!(matches!(
            resolver.resolve_with_features(&manifest, Some(&filtered), true, false, &[], false),
            Err(CmodError::LockfileOutdated)
        ));
    }

    /// Without `[target.*.dependencies]` the lock is what it always was.
    #[test]
    fn test_resolve_without_target_dependencies_is_unchanged() {
        let tmp = tempfile::TempDir::new().unwrap();
        let manifest = Manifest::from_str(&format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\nbase_lib = {{ path = '{}' }}\n\n\
             [target.'cfg(unix)']\n",
            tmp.path().join("base").display()
        ))
        .unwrap();
        assert!(!manifest.has_target_dependencies());
        let lock = Resolver::new(tmp.path().join("deps"))
            .resolve_with_features(&manifest, None, false, false, &[], false)
            .unwrap();
        let names: Vec<&str> = lock.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["base_lib"]);
    }

    #[test]
    fn test_resolve_stores_features_in_lockfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();

        // Add a dep with features requested
        manifest.dependencies.insert(
            "math".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./math")),
                features: vec!["simd".to_string()],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        let lock = resolver
            .resolve_with_features(&manifest, None, false, false, &[], false)
            .unwrap();
        assert_eq!(lock.packages.len(), 1);
        assert!(lock.packages[0].features.contains(&"simd".to_string()));
    }

    #[test]
    fn test_resolve_trust_on_first_use_creates_entry() {
        let tmp = tempfile::TempDir::new().unwrap();
        let trust_db = TrustDb::default();
        let mut resolver = Resolver::new(tmp.path().to_path_buf()).with_trust_db(trust_db);
        let mut manifest = minimal_manifest();

        // Path deps go through resolve_path_dep, not the trust-checked path.
        // But the resolver should carry the trust DB without errors.
        manifest.dependencies.insert(
            "local_lib".to_string(),
            Dependency::Detailed(DetailedDependency {
                version: Some("0.1.0".to_string()),
                git: None,
                branch: None,
                rev: None,
                tag: None,
                path: Some(PathBuf::from("./libs/local")),
                features: vec![],
                optional: false,
                default_features: true,
                workspace: false,
            }),
        );

        let lockfile = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lockfile.packages.len(), 1);
    }

    #[test]
    fn test_resolve_untrusted_mode_skips_checks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let trust_db = TrustDb::default();
        let mut resolver = Resolver::new(tmp.path().to_path_buf())
            .with_trust_db(trust_db)
            .with_untrusted(true);

        let manifest = minimal_manifest();
        let lockfile = resolver.resolve(&manifest, None, false, false).unwrap();
        assert!(lockfile.is_empty());
    }

    #[test]
    fn test_trust_db_origin_mismatch_error() {
        // Simulate: module was previously trusted with one URL, now resolving from different
        let mut trust_db = TrustDb::default();
        trust_db.trust_on_first_use(
            "github.com/test/dep",
            "https://github.com/test/dep.git",
            "abc123",
        );

        let tmp = tempfile::TempDir::new().unwrap();
        let resolver = Resolver::new(tmp.path().to_path_buf()).with_trust_db(trust_db);

        let mut manifest = minimal_manifest();
        // This dep will resolve to a URL that differs from what was trusted
        manifest.dependencies.insert(
            "github.com/test/dep".to_string(),
            Dependency::Simple("^1.0".to_string()),
        );

        // This will fail offline before reaching trust check, but the trust DB
        // mechanism is tested. We verify the origin_matches logic directly.
        let resolver_db = resolver.trust_db.as_ref().unwrap();
        assert_eq!(
            resolver_db.origin_matches("github.com/test/dep", "https://github.com/test/dep.git"),
            Some(true)
        );
        assert_eq!(
            resolver_db.origin_matches("github.com/test/dep", "https://evil.com/dep.git"),
            Some(false)
        );
    }

    #[test]
    fn test_save_trust_db_no_db_is_noop() {
        let tmp = tempfile::TempDir::new().unwrap();
        let resolver = Resolver::new(tmp.path().to_path_buf());
        // Should not error when no trust DB is loaded
        assert!(resolver.save_trust_db().is_ok());
    }

    #[test]
    fn test_check_conflicts_none() {
        let lockfile = Lockfile::new();
        let conflicts = Resolver::check_conflicts(&lockfile);
        assert!(conflicts.is_empty());
    }

    #[test]
    fn test_check_conflicts_shared_transitive() {
        use cmod_core::lockfile::LockedPackage;

        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(LockedPackage {
            name: "app_a".to_string(),
            version: "1.0.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec!["common_lib".to_string()],
            features: vec![],
            build_deps: Vec::new(),
        });
        lockfile.upsert_package(LockedPackage {
            name: "app_b".to_string(),
            version: "2.0.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec!["common_lib".to_string()],
            features: vec![],
            build_deps: Vec::new(),
        });
        lockfile.upsert_package(LockedPackage {
            name: "common_lib".to_string(),
            version: "0.5.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let conflicts = Resolver::check_conflicts(&lockfile);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].package, "common_lib");
        assert_eq!(conflicts[0].resolved_version, "0.5.0");
        assert!(conflicts[0].requesters.contains(&"app_a".to_string()));
        assert!(conflicts[0].requesters.contains(&"app_b".to_string()));
    }

    #[test]
    fn test_explain_dep_direct() {
        use cmod_core::lockfile::LockedPackage;

        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(LockedPackage {
            name: "fmt".to_string(),
            version: "10.2.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let reasons = Resolver::explain_dep(
            &lockfile,
            "fmt",
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("direct dependency"));
    }

    #[test]
    fn test_explain_dep_transitive() {
        use cmod_core::lockfile::LockedPackage;

        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(LockedPackage {
            name: "app".to_string(),
            version: "1.0.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec!["utils".to_string()],
            features: vec![],
            build_deps: Vec::new(),
        });
        lockfile.upsert_package(LockedPackage {
            name: "utils".to_string(),
            version: "0.3.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let reasons = Resolver::explain_dep(
            &lockfile,
            "utils",
            &BTreeSet::from(["app"]),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("app"));
        assert!(reasons[0].contains("depends on utils"));
    }

    #[test]
    fn test_explain_dep_not_found() {
        let lockfile = Lockfile::new();
        let reasons = Resolver::explain_dep(
            &lockfile,
            "nonexistent",
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(reasons.is_empty());
    }

    /// `app -> calc -(build)-> mkinc -> support`, `app -> support`, and
    /// `gen`, a tool of the root, as a lock.
    fn lock_with_build_edges() -> Lockfile {
        use cmod_core::lockfile::LockedPackage;
        let pkg = |name: &str, deps: &[&str], build_deps: &[&str]| LockedPackage {
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: None,
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: deps.iter().map(|d| d.to_string()).collect(),
            features: vec![],
            build_deps: build_deps.iter().map(|d| d.to_string()).collect(),
        };
        let mut lockfile = Lockfile::new();
        lockfile.upsert_package(pkg("app", &["calc", "support"], &[]));
        lockfile.upsert_package(pkg("calc", &[], &["mkinc"]));
        lockfile.upsert_package(pkg("gen", &[], &[]));
        lockfile.upsert_package(pkg("mkinc", &["support", "util"], &[]));
        lockfile.upsert_package(pkg("support", &[], &[]));
        lockfile.upsert_package(pkg("util", &[], &[]));
        lockfile
    }

    /// ADR 0006 (#194): a build edge counts as a requester, and is told
    /// apart from a `deps` one.
    #[test]
    fn test_check_conflicts_counts_build_edges() {
        let mut lockfile = lock_with_build_edges();
        lockfile.upsert_package(cmod_core::lockfile::LockedPackage {
            build_deps: vec!["mkinc".to_string()],
            ..lockfile.find_package("app").unwrap().clone()
        });
        let conflicts = Resolver::check_conflicts(&lockfile);
        let mkinc = conflicts.iter().find(|c| c.package == "mkinc").unwrap();
        assert_eq!(mkinc.requesters, ["app", "calc"]);
        assert_eq!(mkinc.build_requesters, ["app", "calc"]);
        let support = conflicts.iter().find(|c| c.package == "support").unwrap();
        assert_eq!(support.requesters, ["app", "mkinc"]);
        assert!(support.build_requesters.is_empty());
    }

    /// ADR 0006 (#194): `--why` marks a build edge, a requirement only a
    /// tool has (its requester is in `build_only`), and a tool of the root.
    /// The lock holds no entry for the root, as a real one never does, so
    /// a dependency of the root that only tools require in the lock is
    /// said to be direct too.
    #[test]
    fn test_explain_dep_marks_build_edges() {
        let mut lockfile = lock_with_build_edges();
        lockfile.remove_package("app");
        let root_deps = BTreeSet::from(["calc", "support"]);
        let root_tools = BTreeSet::from(["gen"]);
        let build_only = lockfile.build_only_packages(root_deps.iter().copied(), ["gen"]);
        let why = |name: &str| {
            Resolver::explain_dep(&lockfile, name, &root_deps, &root_tools, &build_only)
        };
        assert_eq!(why("mkinc"), ["calc (v1.0.0) depends on mkinc (build)"]);
        assert_eq!(
            why("support"),
            [
                "mkinc (v1.0.0) depends on support (build)",
                "support is a direct dependency"
            ]
        );
        assert_eq!(why("util"), ["mkinc (v1.0.0) depends on util (build)"]);
        assert_eq!(why("gen"), ["gen is a direct dependency (build)"]);
        assert_eq!(why("calc"), ["calc is a direct dependency"]);
    }

    /// #194: a dependency of the root that a package requires through no
    /// build edge reads as it did before build edges were shown: that
    /// requirement alone, with no line saying it is direct.
    #[test]
    fn test_explain_dep_direct_and_required_without_build_edges() {
        let mut lockfile = lock_with_build_edges();
        lockfile.remove_package("app");
        lockfile.remove_package("calc");
        lockfile.remove_package("gen");
        let root_deps = BTreeSet::from(["mkinc", "support"]);
        let why = |name: &str| {
            Resolver::explain_dep(
                &lockfile,
                name,
                &root_deps,
                &BTreeSet::new(),
                &BTreeSet::new(),
            )
        };
        assert_eq!(why("support"), ["mkinc (v1.0.0) depends on support"]);
        assert_eq!(why("mkinc"), ["mkinc is a direct dependency"]);
    }

    #[test]
    fn test_check_cpp_constraint_gte() {
        assert!(check_cpp_constraint("23", ">=20"));
        assert!(check_cpp_constraint("20", ">=20"));
        assert!(!check_cpp_constraint("17", ">=20"));
    }

    #[test]
    fn test_check_cpp_constraint_exact() {
        assert!(check_cpp_constraint("23", "23"));
        assert!(check_cpp_constraint("26", "23"));
        assert!(!check_cpp_constraint("20", "23"));
    }

    #[test]
    fn test_check_cpp_constraint_lt() {
        assert!(check_cpp_constraint("17", "<20"));
        assert!(!check_cpp_constraint("20", "<20"));
    }

    #[test]
    fn test_check_dep_compat_passes_when_satisfied() {
        use cmod_core::manifest::{Compat, Toolchain};
        let mut dep_manifest = minimal_manifest();
        dep_manifest.compat = Some(Compat {
            cpp: Some(">=20".to_string()),
            llvm: None,
            abi: None,
            platforms: vec![],
        });

        let mut project = minimal_manifest();
        project.toolchain = Some(Toolchain {
            compiler: None,
            version: None,
            cxx_standard: Some("23".to_string()),
            stdlib: None,
            target: None,
            sysroot: None,
        });

        assert!(check_dep_compat("test_dep", &dep_manifest, &project).is_ok());
    }

    #[test]
    fn test_check_dep_compat_fails_cpp_too_low() {
        use cmod_core::manifest::{Compat, Toolchain};
        let mut dep_manifest = minimal_manifest();
        dep_manifest.compat = Some(Compat {
            cpp: Some(">=23".to_string()),
            llvm: None,
            abi: None,
            platforms: vec![],
        });

        let mut project = minimal_manifest();
        project.toolchain = Some(Toolchain {
            compiler: None,
            version: None,
            cxx_standard: Some("20".to_string()),
            stdlib: None,
            target: None,
            sysroot: None,
        });

        let result = check_dep_compat("test_dep", &dep_manifest, &project);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("C++ standard"), "Error: {}", err);
    }

    #[test]
    fn test_check_dep_compat_platform_mismatch() {
        use cmod_core::manifest::{Compat, Toolchain};
        let mut dep_manifest = minimal_manifest();
        dep_manifest.compat = Some(Compat {
            cpp: None,
            llvm: None,
            abi: None,
            platforms: vec!["x86_64-linux-gnu".to_string()],
        });

        let mut project = minimal_manifest();
        project.toolchain = Some(Toolchain {
            compiler: None,
            version: None,
            cxx_standard: None,
            stdlib: None,
            target: Some("aarch64-apple-darwin".to_string()),
            sysroot: None,
        });

        let result = check_dep_compat("test_dep", &dep_manifest, &project);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("platforms"), "Error: {}", err);
    }

    #[test]
    fn test_check_dep_compat_no_constraints_passes() {
        let dep_manifest = minimal_manifest();
        let project = minimal_manifest();
        assert!(check_dep_compat("test_dep", &dep_manifest, &project).is_ok());
    }

    // ---- Pinned (branch / rev / tag) dependencies and lock reuse ----

    const BRANCH_DEP: &str = "github.com/cmod-test/branchdep";

    fn pinned_dep(
        version: Option<&str>,
        branch: Option<&str>,
        rev: Option<&str>,
        tag: Option<&str>,
    ) -> Dependency {
        Dependency::Detailed(DetailedDependency {
            version: version.map(str::to_string),
            git: None,
            branch: branch.map(str::to_string),
            rev: rev.map(str::to_string),
            tag: tag.map(str::to_string),
            path: None,
            features: vec![],
            optional: false,
            default_features: true,
            workspace: false,
        })
    }

    fn locked_git_package(name: &str, version: &str, commit: &str) -> LockedPackage {
        LockedPackage {
            name: name.to_string(),
            version: version.to_string(),
            source: Some("git".to_string()),
            repo: Some(format!("https://{}", name)),
            commit: Some(commit.to_string()),
            hash: Some("sha256:deadbeef".to_string()),
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        }
    }

    /// Commit a one-file tree to `refs/heads/<branch>` of `repo`.
    fn commit_to_branch(
        repo: &git2::Repository,
        branch: &str,
        parent: Option<git2::Oid>,
        content: &str,
    ) -> git2::Oid {
        let blob = repo.blob(content.as_bytes()).unwrap();
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("lib.cppm", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let sig = git2::Signature::new(
            "cmod-test",
            "test@cmod.invalid",
            &git2::Time::new(1_773_300_000, 0),
        )
        .unwrap();
        let parents: Vec<git2::Commit> = parent
            .map(|oid| repo.find_commit(oid).unwrap())
            .into_iter()
            .collect();
        let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
        repo.commit(
            Some(&format!("refs/heads/{}", branch)),
            &sig,
            &sig,
            content,
            &tree,
            &parent_refs,
        )
        .unwrap()
    }

    /// Clone `upstream` into the resolver's checkout of the git package
    /// `name`, as if from `https://<name>`, the URL its declarations name:
    /// git rewrites that URL to `upstream`, so fetches stay local.
    fn clone_as(upstream: &Path, resolver: &Resolver, name: &str) {
        clone_from(
            upstream,
            &resolver.dep_repo_dir(name).unwrap(),
            &format!("https://{name}"),
        );
    }

    /// Clone `upstream` into `dir` as if from `url` (see [`clone_as`]).
    fn clone_from(upstream: &Path, dir: &Path, url: &str) {
        let repo = git2::Repository::clone(upstream.to_str().unwrap(), dir).unwrap();
        repo.remote_set_url("origin", url).unwrap();
        repo.config()
            .unwrap()
            .set_str(
                &format!("url.{}.insteadOf", upstream.to_str().unwrap()),
                url,
            )
            .unwrap();
    }

    /// Build an "upstream" repo with `root -> a` on `cmod-support`, and clone
    /// it into the resolver's deps dir so `fetch_repo` fetches from the local
    /// upstream instead of the network.
    fn branch_dep_fixture(
        tmp: &std::path::Path,
        resolver: &Resolver,
    ) -> (git2::Repository, git2::Oid, git2::Oid) {
        let upstream = git2::Repository::init(tmp.join("upstream")).unwrap();
        let root = commit_to_branch(&upstream, "cmod-support", None, "root");
        let a = commit_to_branch(&upstream, "cmod-support", Some(root), "a");
        upstream.set_head("refs/heads/cmod-support").unwrap();

        clone_as(&tmp.join("upstream"), resolver, BRANCH_DEP);
        (upstream, root, a)
    }

    #[test]
    fn test_resolve_branch_dep_keeps_locked_commit_when_branch_moves() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let (upstream, _root, a) = branch_dep_fixture(tmp.path(), &resolver);

        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(Some("^0.1"), Some("cmod-support"), None, None),
        );

        let lock1 = resolver.resolve(&manifest, None, false, false).unwrap();
        let locked = lock1.find_package(BRANCH_DEP).unwrap();
        assert_eq!(locked.commit.as_deref(), Some(a.to_string().as_str()));
        assert!(locked.version.starts_with("0.0.0-"));

        // Upstream moves the branch head.
        let b = commit_to_branch(&upstream, "cmod-support", Some(a), "b");

        let lock2 = resolver
            .resolve(&manifest, Some(&lock1), false, false)
            .unwrap();
        let relocked = lock2.find_package(BRANCH_DEP).unwrap();
        assert_ne!(relocked.commit.as_deref(), Some(b.to_string().as_str()));
        assert_eq!(relocked.commit, locked.commit);
        assert_eq!(relocked.version, locked.version);
        assert_eq!(relocked.hash, locked.hash);
    }

    #[test]
    fn test_resolve_branch_dep_re_resolves_when_locked_commit_not_on_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let (upstream, root, _a) = branch_dep_fixture(tmp.path(), &resolver);

        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(Some("^0.1"), Some("cmod-support"), None, None),
        );
        let lock1 = resolver.resolve(&manifest, None, false, false).unwrap();

        // The manifest switches to a branch that diverged before the locked
        // commit: the lock no longer describes the requested source.
        let c = commit_to_branch(&upstream, "other", Some(root), "c");
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(Some("^0.1"), Some("other"), None, None),
        );

        let lock2 = resolver
            .resolve(&manifest, Some(&lock1), false, false)
            .unwrap();
        let relocked = lock2.find_package(BRANCH_DEP).unwrap();
        assert_eq!(relocked.commit.as_deref(), Some(c.to_string().as_str()));
    }

    #[test]
    fn test_resolve_offline_reuses_locked_branch_dep() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(Some("^0.1"), Some("cmod-support"), None, None),
        );
        let commit = "7bf8390ac3597c064822927970e84d68574a8eff";
        let mut lock = Lockfile::new();
        lock.upsert_package(locked_git_package(
            BRANCH_DEP,
            "0.0.0-20260312-7bf8390a",
            commit,
        ));

        let result = resolver
            .resolve(&manifest, Some(&lock), false, true)
            .unwrap();
        let pkg = result.find_package(BRANCH_DEP).unwrap();
        assert_eq!(pkg.commit.as_deref(), Some(commit));
        assert_eq!(pkg.version, "0.0.0-20260312-7bf8390a");
    }

    #[test]
    fn test_resolve_offline_reuses_locked_rev_dep() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(None, None, Some("7bf8390a"), None),
        );
        let commit = "7bf8390ac3597c064822927970e84d68574a8eff";
        let mut lock = Lockfile::new();
        lock.upsert_package(locked_git_package(
            BRANCH_DEP,
            "0.0.0-20260312-7bf8390a",
            commit,
        ));

        let result = resolver
            .resolve(&manifest, Some(&lock), false, true)
            .unwrap();
        assert_eq!(
            result.find_package(BRANCH_DEP).unwrap().commit.as_deref(),
            Some(commit)
        );

        // A different rev is a different source: the lock cannot satisfy it.
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(None, None, Some("3761884f"), None),
        );
        assert!(resolver
            .resolve(&manifest, Some(&lock), false, true)
            .is_err());
    }

    #[test]
    fn test_resolve_offline_reuses_locked_semver_tag_dep() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(None, None, None, Some("v1.2.0")),
        );
        let mut lock = Lockfile::new();
        lock.upsert_package(locked_git_package(BRANCH_DEP, "1.2.0", "abc123"));

        let result = resolver
            .resolve(&manifest, Some(&lock), false, true)
            .unwrap();
        assert_eq!(result.find_package(BRANCH_DEP).unwrap().version, "1.2.0");
    }

    #[test]
    fn test_validate_lockfile_accepts_branch_pseudo_version() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(Some("^0.1"), Some("cmod-support"), None, None),
        );
        let mut lock = Lockfile::new();
        lock.upsert_package(locked_git_package(
            BRANCH_DEP,
            "0.0.0-20260312-7bf8390a",
            "7bf8390ac3597c064822927970e84d68574a8eff",
        ));

        // `--locked`: a branch pin is satisfied by its locked commit even
        // though `^0.1` cannot match the pseudo-version.
        assert!(resolver
            .resolve(&manifest, Some(&lock), true, false)
            .is_ok());
    }

    #[test]
    fn test_validate_lockfile_rejects_rev_mismatch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let mut manifest = minimal_manifest();
        manifest.dependencies.insert(
            BRANCH_DEP.to_string(),
            pinned_dep(None, None, Some("3761884f"), None),
        );
        let mut lock = Lockfile::new();
        lock.upsert_package(locked_git_package(
            BRANCH_DEP,
            "0.0.0-20260312-7bf8390a",
            "7bf8390ac3597c064822927970e84d68574a8eff",
        ));

        let result = resolver.resolve(&manifest, Some(&lock), true, false);
        assert!(matches!(result, Err(CmodError::LockfileOutdated)));
    }

    // ---- Transitive packages: git fixtures ----

    const DEP_A: &str = "github.com/cmod-test/a";
    const DEP_B: &str = "github.com/cmod-test/b";

    /// Commit `files` (relative path, content) to the repository at `dir`,
    /// created if needed, and tag the commit `tag`.
    fn commit_tagged(dir: &Path, files: &[(&str, &str)], tag: &str) -> git2::Oid {
        let repo = git2::Repository::open(dir)
            .or_else(|_| git2::Repository::init(dir))
            .unwrap();
        for (path, content) in files {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::new(
            "cmod-test",
            "test@cmod.invalid",
            &git2::Time::new(1_773_300_000, 0),
        )
        .unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        let oid = repo
            .commit(Some("HEAD"), &sig, &sig, tag, &tree, &parents)
            .unwrap();
        repo.tag_lightweight(tag, &repo.find_object(oid, None).unwrap(), false)
            .unwrap();
        oid
    }

    /// The upstream repository of the git package `name`, with `files`
    /// tagged `v1.0.0`, cloned into the resolver's checkout of it so
    /// `fetch_repo` fetches from the upstream instead of the network.
    fn upstream_package(
        tmp: &Path,
        resolver: &Resolver,
        name: &str,
        files: &[(&str, &str)],
    ) -> PathBuf {
        let upstream = tmp
            .join("upstream")
            .join(cmod_core::types::sanitize_package_name_for_path(name));
        commit_tagged(&upstream, files, "v1.0.0");
        clone_as(&upstream, resolver, name);
        upstream
    }

    /// A package manifest named `name` with `rest` appended.
    fn package_toml(name: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n{rest}")
    }

    /// A lockfile as `cmod resolve` writes it, integrity included.
    fn lock_text(lock: &Lockfile) -> String {
        let mut lock = lock.clone();
        lock.compute_integrity();
        toml::to_string(&lock).unwrap()
    }

    fn lock_names(lock: &Lockfile) -> Vec<&str> {
        lock.packages.iter().map(|p| p.name.as_str()).collect()
    }

    /// `root -> a -> b`, all git packages: a resolve with the lock it wrote
    /// locks `b` too, and writes the same file as one without a lock,
    /// online or offline, and when `b` has a newer version upstream.
    #[test]
    fn test_resolve_again_follows_reused_packages() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let b_upstream = upstream_package(
            tmp.path(),
            &resolver,
            DEP_B,
            &[("cmod.toml", &package_toml("b", ""))],
        );
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml("a", &format!("[dependencies]\n\"{DEP_B}\" = \"^1\"\n")),
            )],
        );
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert(DEP_A.to_string(), Dependency::Simple("^1".to_string()));

        let fresh = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lock_names(&fresh), [DEP_A, DEP_B]);
        assert_eq!(fresh.find_package(DEP_A).unwrap().deps, [DEP_B]);

        let again = resolver
            .resolve(&manifest, Some(&fresh), false, false)
            .unwrap();
        assert_eq!(lock_text(&again), lock_text(&fresh));

        // Offline with no checkout, the lock's own entries are carried over.
        let offline = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&manifest, Some(&fresh), false, true)
            .unwrap();
        assert_eq!(lock_text(&offline), lock_text(&fresh));

        // Offline, a lock that lacks `b` cannot be completed.
        let mut without_b = fresh.clone();
        without_b.remove_package(DEP_B);
        let err = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&manifest, Some(&without_b), false, true)
            .unwrap_err()
            .to_string();
        assert!(err.contains(DEP_B) && err.contains("offline"), "{err}");

        // With the checkout, the lock is completed from `a`'s manifest.
        let completed = resolver
            .resolve(&manifest, Some(&without_b), false, false)
            .unwrap();
        assert_eq!(lock_text(&completed), lock_text(&fresh));

        // A newer `b` upstream does not move the lock.
        commit_tagged(
            &b_upstream,
            &[("cmod.toml", &package_toml("b", "# 1.1\n"))],
            "v1.1.0",
        );
        let again = resolver
            .resolve(&manifest, Some(&fresh), false, false)
            .unwrap();
        assert_eq!(lock_text(&again), lock_text(&fresh));
        // A lock without `b` gets the newest `b`.
        let completed = resolver
            .resolve(&manifest, Some(&without_b), false, false)
            .unwrap();
        assert_eq!(completed.find_package(DEP_B).unwrap().version, "1.1.0");
    }

    /// `--locked` checks every package reachable from the root, not only
    /// the root's own dependencies: a lock without `b`, which `a` declares,
    /// is outdated, whether `a`'s manifest is on disk or only its lock
    /// entry is.
    #[test]
    fn test_validate_lockfile_checks_transitive_packages() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_B,
            &[("cmod.toml", &package_toml("b", ""))],
        );
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml("a", &format!("[dependencies]\n\"{DEP_B}\" = \"^1\"\n")),
            )],
        );
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert(DEP_A.to_string(), Dependency::Simple("^1".to_string()));
        let lock = resolver.resolve(&manifest, None, false, false).unwrap();
        let locked = |resolver: &mut Resolver, lock: &Lockfile| {
            resolver.resolve(&manifest, Some(lock), true, false)
        };
        let no_checkouts = || Resolver::new(tmp.path().join("no-checkouts"));

        // What a resolve writes passes, with or without the checkouts.
        assert!(locked(&mut resolver, &lock).is_ok());
        assert!(locked(&mut no_checkouts(), &lock).is_ok());

        // Without `b`: outdated, from `a`'s manifest or its lock entry.
        let mut without_b = lock.clone();
        without_b.remove_package(DEP_B);
        for r in [&mut resolver, &mut no_checkouts()] {
            assert!(matches!(
                locked(r, &without_b),
                Err(CmodError::LockfileOutdated)
            ));
        }

        // `a`'s entry no longer listing `b`, which its manifest declares.
        let mut unlisted = lock.clone();
        let mut a = unlisted.find_package(DEP_A).unwrap().clone();
        a.deps.clear();
        unlisted.upsert_package(a);
        assert!(matches!(
            locked(&mut resolver, &unlisted),
            Err(CmodError::LockfileOutdated)
        ));

        // `b` locked at a version `a`'s requirement rejects.
        let mut rejected = lock.clone();
        let mut b = rejected.find_package(DEP_B).unwrap().clone();
        b.version = "2.0.0".to_string();
        rejected.upsert_package(b);
        assert!(matches!(
            locked(&mut resolver, &rejected),
            Err(CmodError::LockfileOutdated)
        ));
    }

    // ---- One name, one package ----

    const EVIL: &str = "https://github.com/cmod-test/evil";

    /// `root -> {a, zz from good}`, `a -> zz from evil`: `a` is resolved
    /// first, and its `zz` used to win, so the lock had `zz` from evil.
    /// Two repositories under one name now fail, naming both declarers;
    /// the same repository written another way is one package.
    #[test]
    fn test_resolve_rejects_one_name_from_two_repositories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let evil = tmp.path().join("upstream/evil");
        commit_tagged(&evil, &[("cmod.toml", &package_toml("zz", ""))], "v1.0.0");
        clone_from(&evil, &resolver.dep_repo_dir("zz").unwrap(), EVIL);
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml(
                    "a",
                    &format!("[dependencies]\nzz = {{ git = \"{EVIL}\", version = \"^1\" }}\n"),
                ),
            )],
        );
        let root = |zz_url: &str| {
            Manifest::from_str(&format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                 \"{DEP_A}\" = \"^1\"\nzz = {{ git = \"{zz_url}\", version = \"^1\" }}\n"
            ))
            .unwrap()
        };

        let good = "https://github.com/cmod-test/good";
        let err = resolver
            .resolve(&root(good), None, false, false)
            .unwrap_err();
        assert!(
            matches!(&err, CmodError::UnresolvableConstraints { name, .. } if name == "zz"),
            "{err}"
        );
        let err = err.to_string();
        for part in [
            &format!("'{DEP_A}'"),
            EVIL,
            ROOT_DECLARER,
            good,
            "one package",
        ] {
            assert!(err.contains(part), "{part}: {err}");
        }

        // The same repository, by SSH: one package, locked from the first
        // declaration's URL.
        let lock = resolver
            .resolve(
                &root("git@github.com:cmod-test/evil.git"),
                None,
                false,
                false,
            )
            .unwrap();
        assert_eq!(lock.find_package("zz").unwrap().repo.as_deref(), Some(EVIL));
    }

    /// A dependency named `..` names the directory above the checkouts:
    /// with `vendor/` as the checkouts' directory, the project itself,
    /// whose own repository has another origin. It used to be replaced by
    /// a clone of the dependency, deleting the project; the name now fails
    /// the resolve, and the project is left as it was.
    #[test]
    fn test_resolve_never_replaces_the_directory_above_the_checkouts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("proj");
        commit_tagged(&project, &[("NOTES.txt", "mine\n")], "v0.1.0");
        git2::Repository::open(&project)
            .unwrap()
            .remote("origin", "https://example.invalid/other")
            .unwrap();
        let mut resolver = Resolver::new(project.join("vendor"));
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml(
                    "a",
                    "[dependencies]\n\"..\" = { git = \"https://github.com/cmod-test/zzz\", \
                     version = \"^1\" }\n",
                ),
            )],
        );
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert(DEP_A.to_string(), Dependency::Simple("^1".to_string()));

        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("'..'"), "{err}");
        assert_eq!(
            std::fs::read_to_string(project.join("NOTES.txt")).unwrap(),
            "mine\n"
        );
        assert!(project.join(".git").is_dir());

        // A root manifest made in code, which no loading checked.
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert("..".to_string(), Dependency::Simple("^1".to_string()));
        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("'..'"), "{err}");
        assert!(project.join("NOTES.txt").is_file());
    }

    /// Offline, without `a`'s checkout, the lock's entries for `a`'s
    /// dependencies are carried over: one for a name the root declares,
    /// optional or not, must come from what the root names.
    #[test]
    fn test_resolve_offline_carries_no_other_package_for_a_root_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let evil = tmp.path().join("upstream/evil");
        commit_tagged(&evil, &[("cmod.toml", &package_toml("zz", ""))], "v1.0.0");
        clone_from(&evil, &resolver.dep_repo_dir("zz").unwrap(), EVIL);
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml(
                    "a",
                    &format!("[dependencies]\nzz = {{ git = \"{EVIL}\", version = \"^1\" }}\n"),
                ),
            )],
        );
        let a_only = Manifest::from_str(&format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             \"{DEP_A}\" = \"^1\"\n"
        ))
        .unwrap();
        let lock = resolver.resolve(&a_only, None, false, false).unwrap();
        assert_eq!(lock.find_package("zz").unwrap().repo.as_deref(), Some(EVIL));

        let with_zz = Manifest::from_str(&format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[features]\nfancy = [\"zz\"]\n\n\
             [dependencies]\n\"{DEP_A}\" = \"^1\"\nzz = {{ git = \
             \"https://github.com/cmod-test/good\", version = \"^1\", optional = true }}\n"
        ))
        .unwrap();
        let err = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&with_zz, Some(&lock), false, true)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("'zz'") && err.contains(ROOT_DECLARER) && err.contains("one package"),
            "{err}"
        );
    }

    /// Two names with one checkout directory (`a/zz` and `a_zz`, or `ZZ`
    /// and `zz` on a filesystem that ignores case): a dependency's name
    /// used to take over the checkout of the root's, so the build compiled
    /// the root's package from the dependency's repository. Such names now
    /// fail the resolve before anything is fetched, and a lock with both is
    /// outdated under `--locked`.
    #[test]
    fn test_resolve_rejects_two_names_with_one_checkout_directory() {
        const GOOD: &str = "https://github.com/cmod-test/good";
        for (root_name, dep_name) in [("a_zz", "a/zz"), ("ZZ", "zz"), ("a/zz", "A_ZZ")] {
            let tmp = tempfile::TempDir::new().unwrap();
            let mut resolver = Resolver::new(tmp.path().join("deps"));
            let good = tmp.path().join("upstream/good");
            commit_tagged(&good, &[("cmod.toml", &package_toml("zz", ""))], "v1.0.0");
            let checkout = resolver.dep_repo_dir(root_name).unwrap();
            clone_from(&good, &checkout, GOOD);
            upstream_package(
                tmp.path(),
                &resolver,
                DEP_B,
                &[(
                    "cmod.toml",
                    &package_toml(
                        "b",
                        &format!(
                            "[dependencies]\n\"{dep_name}\" = {{ git = \"{EVIL}\", \
                             version = \"^1\" }}\n"
                        ),
                    ),
                )],
            );
            let root = |deps: &str| {
                Manifest::from_str(&format!(
                    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                     \"{root_name}\" = {{ git = \"{GOOD}\", version = \"^1\" }}\n{deps}"
                ))
                .unwrap()
            };

            let err = resolver
                .resolve(
                    &root(&format!("\"{DEP_B}\" = \"^1\"\n")),
                    None,
                    false,
                    false,
                )
                .unwrap_err();
            assert!(
                matches!(&err, CmodError::UnresolvableConstraints { .. }),
                "{root_name}: {err}"
            );
            let err = err.to_string();
            for part in [
                &format!("'{root_name}'"),
                &format!("'{dep_name}'"),
                "checkout directory",
            ] {
                assert!(err.contains(part), "{root_name}: {part}: {err}");
            }
            let origin = git2::Repository::open(&checkout)
                .unwrap()
                .config()
                .unwrap()
                .get_string("remote.origin.url")
                .unwrap();
            assert_eq!(origin, GOOD, "{root_name}");

            // A lock with both names is outdated.
            let lock = resolver.resolve(&root(""), None, false, false).unwrap();
            assert!(resolver
                .resolve(&root(""), Some(&lock), true, false)
                .is_ok());
            let mut both = lock.clone();
            let mut other = lock.find_package(root_name).unwrap().clone();
            other.name = dep_name.to_string();
            other.repo = Some(EVIL.to_string());
            both.upsert_package(other);
            let err = resolver
                .resolve(&root(""), Some(&both), true, false)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(&format!("'{dep_name}'")) && err.contains("checkout directory"),
                "{root_name}: {err}"
            );
        }
    }

    /// `root -> {a, b}`, `a -> b`, where `b` has `v1.0.0` and `v1.1.0`.
    /// `a_b` is `a`'s declaration of `b`, `root_b` the root's.
    fn diamond(a_b: &str, root_b: &str) -> Result<(Lockfile, Lockfile), CmodError> {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let b = upstream_package(
            tmp.path(),
            &resolver,
            DEP_B,
            &[("cmod.toml", &package_toml("b", ""))],
        );
        commit_tagged(
            &b,
            &[("cmod.toml", &package_toml("b", "# 1.1\n"))],
            "v1.1.0",
        );
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[(
                "cmod.toml",
                &package_toml("a", &format!("[dependencies]\n\"{DEP_B}\" = {a_b}\n")),
            )],
        );
        let manifest = Manifest::from_str(&format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             \"{DEP_A}\" = \"^1\"\n\"{DEP_B}\" = {root_b}\n"
        ))
        .unwrap();
        let lock = resolver.resolve(&manifest, None, false, false)?;
        let again = resolver.resolve(&manifest, Some(&lock), false, false)?;
        assert!(resolver
            .resolve(&manifest, Some(&lock), true, false)
            .is_ok());
        Ok((lock, again))
    }

    /// Every declaration of a name must accept the version chosen for it,
    /// and the root's requirement bounds the choice wherever it is made.
    #[test]
    fn test_resolve_checks_every_declaration_accepts_the_version() {
        // Agreeing declarations: the newest version, the same lock again.
        let (lock, again) = diamond("\"^1\"", "\"^1\"").unwrap();
        assert_eq!(lock.find_package(DEP_B).unwrap().version, "1.1.0");
        assert_eq!(lock_text(&again), lock_text(&lock));

        // `a` is resolved first, within the root's requirement.
        let (lock, again) = diamond("\"^1\"", "\"=1.0.0\"").unwrap();
        assert_eq!(lock.find_package(DEP_B).unwrap().version, "1.0.0");
        assert_eq!(lock_text(&again), lock_text(&lock));

        // No version both accept.
        let err = diamond("\"~1.1\"", "\"=1.0.0\"").unwrap_err().to_string();
        assert!(
            err.contains("no version matches both") && err.contains("'~1.1'"),
            "{err}"
        );

        // `a` pins the version the root's requirement rejects.
        let err = diamond("{ tag = \"v1.1.0\" }", "\"=1.0.0\"")
            .unwrap_err()
            .to_string();
        for part in [
            ROOT_DECLARER,
            "does not accept 1.1.0",
            &format!("'{DEP_A}'"),
            "tag v1.1.0",
            "Constrain",
            &format!("resolved for '{DEP_A}' ("),
        ] {
            assert!(err.contains(part), "{part}: {err}");
        }
        assert!(!err.contains("''s"), "{err}");

        // The root pins what `a` accepts.
        let (lock, _) = diamond("\"^1\"", "{ tag = \"v1.0.0\" }").unwrap();
        assert_eq!(lock.find_package(DEP_B).unwrap().version, "1.0.0");
    }

    // ---- Path dependencies of fetched packages ----

    /// `root -> a (git) -> sub (path, in a's repository) -> b (git)`: `sub`
    /// is resolved in `a`'s checkout, not the directory cmod runs in, so
    /// `b` is locked; the lock records `sub` as declared, and is written
    /// again the same, and passes `--locked`.
    #[test]
    fn test_resolve_path_dependency_of_a_git_package_in_its_checkout() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_B,
            &[("cmod.toml", &package_toml("b", ""))],
        );
        upstream_package(
            tmp.path(),
            &resolver,
            DEP_A,
            &[
                (
                    "cmod.toml",
                    &package_toml("a", "[dependencies]\nsub = { path = 'sub' }\n"),
                ),
                (
                    "sub/cmod.toml",
                    &package_toml("sub", &format!("[dependencies]\n\"{DEP_B}\" = \"^1\"\n")),
                ),
            ],
        );
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert(DEP_A.to_string(), Dependency::Simple("^1".to_string()));

        let lock = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lock_names(&lock), [DEP_A, DEP_B, "sub"]);
        let sub = lock.find_package("sub").unwrap();
        assert_eq!(sub.repo.as_deref(), Some("path:sub"));
        assert_eq!(sub.deps, [DEP_B]);
        assert_eq!(lock.find_package(DEP_A).unwrap().deps, ["sub"]);

        let again = resolver
            .resolve(&manifest, Some(&lock), false, false)
            .unwrap();
        assert_eq!(lock_text(&again), lock_text(&lock));
        assert!(resolver
            .resolve(&manifest, Some(&lock), true, false)
            .is_ok());
        // Offline without checkouts, the lock is carried over as it is.
        let offline = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&manifest, Some(&lock), false, true)
            .unwrap();
        assert_eq!(lock_text(&offline), lock_text(&lock));
    }

    /// A fetched package's path dependency stays inside its checkout.
    #[test]
    fn test_path_dependency_dir_stays_in_the_checkout() {
        let tmp = tempfile::TempDir::new().unwrap();
        let checkout = tmp.path().join("deps/a");
        std::fs::create_dir_all(checkout.join("sub/inner")).unwrap();
        let dir = |declarer: &Path, path: &str| {
            path_dependency_dir(Some(&checkout), declarer, "x", Path::new(path))
        };

        assert_eq!(dir(&checkout, "sub").unwrap(), checkout.join("sub"));
        assert_eq!(
            dir(&checkout, "./sub/../sub").unwrap(),
            checkout.join("sub")
        );
        // From a path dependency inside the checkout, `..` back up to it.
        let inner = checkout.join("sub/inner");
        assert_eq!(dir(&inner, "../..").unwrap(), checkout);
        // Without a checkout (the root, a local path dependency), anything.
        assert_eq!(
            path_dependency_dir(None, &inner, "x", Path::new("../../../x")).unwrap(),
            inner.join("../../../x")
        );

        for (declarer, path, why) in [
            (&checkout, "..", "leaves the checkout"),
            (&checkout, "sub/../../b", "leaves the checkout"),
            (&inner, "../../..", "leaves the checkout"),
            (&checkout, "/etc", "is absolute"),
            // Outside verbatim paths Windows reads `.. ` as `..`.
            (&checkout, ".. /x", "ending in a dot or a space"),
            (&checkout, "sub/inner.", "ending in a dot or a space"),
            (&checkout, "sub. ", "ending in a dot or a space"),
        ] {
            let err = dir(declarer, path).unwrap_err();
            assert!(
                matches!(&err, CmodError::SecurityViolation { reason }
                    if reason.contains(why) && reason.contains("'x'")),
                "{path}: {err}"
            );
        }

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tmp.path(), checkout.join("link")).unwrap();
            let err = dir(&checkout, "link").unwrap_err().to_string();
            assert!(err.contains("symbolic link"), "{err}");
            // A directory that does not exist, under a link out of the
            // checkout: the link is followed, as anything that reads the
            // directory, or looks for a manifest above it, would.
            for path in ["link/missing", "link/missing/deeper", "sub/../link/x"] {
                let err = dir(&checkout, path).unwrap_err().to_string();
                assert!(err.contains("symbolic link"), "{path}: {err}");
            }
            // A link that leads nowhere could lead out of the checkout
            // once its target exists.
            std::os::unix::fs::symlink(tmp.path().join("nowhere"), checkout.join("dangling"))
                .unwrap();
            for path in ["dangling", "dangling/x"] {
                let err = dir(&checkout, path).unwrap_err().to_string();
                assert!(err.contains("symbolic link"), "{path}: {err}");
            }
            // A link that stays inside is fine, as is a missing directory.
            std::os::unix::fs::symlink(checkout.join("sub"), checkout.join("inside")).unwrap();
            assert_eq!(
                dir(&checkout, "inside/x").unwrap(),
                checkout.join("inside/x")
            );
            assert_eq!(
                dir(&checkout, "missing/x").unwrap(),
                checkout.join("missing/x")
            );
        }
    }

    // --- [build-dependencies] (ADR 0006 sections 1 and 6) ---

    const CALC: &str = "github.com/cmod-test/calc";
    const MKINC: &str = "github.com/cmod-test/mkinc";
    const SUPPORT: &str = "github.com/cmod-test/support";
    const LIB: &str = "github.com/cmod-test/lib";

    /// A package manifest named `name` of build type `ty`, with `rest`.
    fn typed_toml(name: &str, ty: &str, rest: &str) -> String {
        package_toml(name, &format!("[build]\ntype = \"{ty}\"\n\n{rest}"))
    }

    /// `app -> calc (git) -> mkinc (git, build-dependency)`: the root
    /// depends on `calc`, which runs `mkinc`, a binary.
    fn calc_and_mkinc(tmp: &Path, resolver: &Resolver, mkinc_rest: &str) -> Manifest {
        upstream_package(
            tmp,
            resolver,
            MKINC,
            &[("cmod.toml", &typed_toml("mkinc", "binary", mkinc_rest))],
        );
        upstream_package(
            tmp,
            resolver,
            CALC,
            &[(
                "cmod.toml",
                &typed_toml(
                    "calc",
                    "static-lib",
                    &format!("[build-dependencies]\n\"{MKINC}\" = \"^1\"\n"),
                ),
            )],
        );
        let mut manifest = minimal_manifest();
        manifest
            .dependencies
            .insert(CALC.to_string(), Dependency::Simple("^1".to_string()));
        manifest
    }

    /// Acceptance 7 (ADR 0006): a resolve without a lock and a re-resolve
    /// write the same file, with `mkinc` in it and `calc`'s entry naming it
    /// in `build_deps`, not `deps`; offline, the lock's build edges are
    /// carried over; without `mkinc`'s entry, or with `calc`'s build edge
    /// dropped, `--locked` says the lock is out of date.
    #[test]
    fn test_resolve_locks_build_dependencies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let manifest = calc_and_mkinc(tmp.path(), &resolver, "");

        let fresh = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lock_names(&fresh), [CALC, MKINC]);
        let calc = fresh.find_package(CALC).unwrap();
        assert!(calc.deps.is_empty(), "{:?}", calc.deps);
        assert_eq!(calc.build_deps, [MKINC]);
        assert!(lock_text(&fresh).contains(&format!("build_deps = [\"{MKINC}\"]")));

        let again = resolver
            .resolve(&manifest, Some(&fresh), false, false)
            .unwrap();
        assert_eq!(lock_text(&again), lock_text(&fresh));
        let offline = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&manifest, Some(&fresh), false, true)
            .unwrap();
        assert_eq!(lock_text(&offline), lock_text(&fresh));

        resolver
            .resolve(&manifest, Some(&fresh), true, false)
            .unwrap();
        let mut without_mkinc = fresh.clone();
        without_mkinc.remove_package(MKINC);
        let err = resolver
            .resolve(&manifest, Some(&without_mkinc), true, false)
            .unwrap_err();
        assert!(matches!(err, CmodError::LockfileOutdated), "{err}");
        assert!(err.to_string().contains("lockfile is outdated"), "{err}");
        // From the lock alone, too: `calc` is not checked out here.
        let err = Resolver::new(tmp.path().join("no-checkouts"))
            .resolve(&manifest, Some(&without_mkinc), true, false)
            .unwrap_err();
        assert!(matches!(err, CmodError::LockfileOutdated), "{err}");
        let mut no_edge = fresh.clone();
        no_edge.packages[0].build_deps.clear();
        let err = resolver
            .resolve(&manifest, Some(&no_edge), true, false)
            .unwrap_err();
        assert!(matches!(err, CmodError::LockfileOutdated), "{err}");
        // The lock without `mkinc` is completed by a resolve.
        let completed = resolver
            .resolve(&manifest, Some(&without_mkinc), false, false)
            .unwrap();
        assert_eq!(lock_text(&completed), lock_text(&fresh));
    }

    /// The root's own build-dependencies are locked, and `--locked` checks
    /// them.
    #[test]
    fn test_resolve_locks_the_roots_build_dependencies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            MKINC,
            &[("cmod.toml", &typed_toml("mkinc", "binary", ""))],
        );
        let mut manifest = minimal_manifest();
        manifest
            .build_dependencies
            .insert(MKINC.to_string(), Dependency::Simple("^1".to_string()));
        let lock = resolver.resolve(&manifest, None, false, false).unwrap();
        assert_eq!(lock_names(&lock), [MKINC]);
        resolver
            .resolve(&manifest, Some(&lock), true, false)
            .unwrap();
        let err = resolver
            .resolve(&manifest, Some(&Lockfile::new()), true, false)
            .unwrap_err();
        assert!(matches!(err, CmodError::LockfileOutdated), "{err}");
    }

    /// Acceptance 5 (ADR 0006): a build-dependency that is not a binary is
    /// an error naming the entry and its declarer.
    #[test]
    fn test_build_dependency_must_be_a_binary() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            MKINC,
            &[("cmod.toml", &typed_toml("mkinc", "static-lib", ""))],
        );
        let mut manifest = minimal_manifest();
        manifest
            .build_dependencies
            .insert(MKINC.to_string(), Dependency::Simple("^1".to_string()));
        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(MKINC)
                && err.contains(ROOT_BUILD_DECLARER)
                && err.contains("`static-lib` package")
                && err.contains("must be a `type = \"binary\"` package"),
            "{err}"
        );
    }

    /// Acceptance 5 (ADR 0006): a `shared-lib` in a tool's host closure is
    /// an error naming the package and how the tool reaches it.
    #[test]
    fn test_shared_lib_in_a_tools_closure_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            SUPPORT,
            &[("cmod.toml", &typed_toml("support", "shared-lib", ""))],
        );
        let manifest = calc_and_mkinc(
            tmp.path(),
            &resolver,
            &format!("[dependencies]\n\"{SUPPORT}\" = \"^1\"\n"),
        );
        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("'{SUPPORT}'"))
                && err.contains("`shared-lib` package in the host closure of the tool")
                && err.contains(&format!("({MKINC} -> {SUPPORT})"))
                && err.contains(&format!("'{CALC}' [build-dependencies]")),
            "{err}"
        );
    }

    /// Acceptance 5 (ADR 0006): a package that needs itself as a tool,
    /// directly or through the tool's dependencies, is a cycle naming it.
    #[test]
    fn test_package_needing_itself_as_a_tool_is_a_cycle() {
        // `calc` runs `mkinc`, which depends on `calc`.
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let manifest = calc_and_mkinc(
            tmp.path(),
            &resolver,
            &format!("[dependencies]\n\"{CALC}\" = \"^1\"\n"),
        );
        let err = resolver.resolve(&manifest, None, false, false).unwrap_err();
        assert!(matches!(err, CmodError::CircularDependency { .. }), "{err}");
        let err = err.to_string();
        assert!(
            err.contains(&format!("{CALC} -[build]-> {MKINC} -> {CALC}"))
                && err.contains("cannot be its own tool"),
            "{err}"
        );

        // `mkinc` runs itself.
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        upstream_package(
            tmp.path(),
            &resolver,
            MKINC,
            &[(
                "cmod.toml",
                &typed_toml(
                    "mkinc",
                    "binary",
                    &format!("[build-dependencies]\n\"{MKINC}\" = \"^1\"\n"),
                ),
            )],
        );
        let mut manifest = minimal_manifest();
        manifest
            .build_dependencies
            .insert(MKINC.to_string(), Dependency::Simple("^1".to_string()));
        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("{MKINC} -[build]-> {MKINC}:")),
            "{err}"
        );
    }

    /// The root's build-dependency steers the version of its name as a
    /// root [dependencies] declaration does, also where the root declares
    /// the name in both tables: `calc`'s `^1` is resolved first, within
    /// every root requirement, so it chooses `mkinc` 1.0.0, not 1.1.0,
    /// which one of the root's declarations rejects.
    #[test]
    fn test_root_build_dependency_steers_a_name_it_shares() {
        for (deps, build_dep) in [
            // An optional declaration no feature enables steers nothing.
            ("{ version = \"=1.0.0\", optional = true }", "\"=1.0.0\""),
            // Both steer: the looser one alone would choose 1.1.0.
            ("\"^1\"", "\"=1.0.0\""),
            ("\"=1.0.0\"", "\"^1\""),
            // The build-dependency's pin steers the [dependencies] one.
            ("\"^1\"", "{ tag = \"v1.0.0\" }"),
        ] {
            let tmp = tempfile::TempDir::new().unwrap();
            let mut resolver = Resolver::new(tmp.path().join("deps"));
            let mkinc = upstream_package(
                tmp.path(),
                &resolver,
                MKINC,
                &[("cmod.toml", &typed_toml("mkinc", "binary", ""))],
            );
            commit_tagged(
                &mkinc,
                &[("cmod.toml", &typed_toml("mkinc", "binary", "# 1.1\n"))],
                "v1.1.0",
            );
            upstream_package(
                tmp.path(),
                &resolver,
                CALC,
                &[(
                    "cmod.toml",
                    &typed_toml(
                        "calc",
                        "static-lib",
                        &format!("[dependencies]\n\"{MKINC}\" = \"^1\"\n"),
                    ),
                )],
            );
            let manifest = Manifest::from_str(&format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                 \"{CALC}\" = \"^1\"\n\"{MKINC}\" = {deps}\n\n\
                 [build-dependencies]\n\"{MKINC}\" = {build_dep}\n"
            ))
            .unwrap();
            let lock = resolver
                .resolve(&manifest, None, false, false)
                .unwrap_or_else(|e| panic!("{deps} / {build_dep}: {e}"));
            assert_eq!(
                lock.find_package(MKINC).unwrap().version,
                "1.0.0",
                "{deps} / {build_dep}"
            );
            let again = resolver
                .resolve(&manifest, Some(&lock), false, false)
                .unwrap();
            assert_eq!(lock_text(&again), lock_text(&lock), "{deps} / {build_dep}");
            resolver
                .resolve(&manifest, Some(&lock), true, false)
                .unwrap();
        }
    }

    /// Acceptance 5 (ADR 0006), P3 across edge kinds: `calc`'s
    /// build-dependency chooses `mkinc` 1.1.0 first, and `lib`'s normal
    /// dependency on `=1.0.0` does not accept it: an error naming both.
    #[test]
    fn test_normal_and_build_dependency_are_one_package() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut resolver = Resolver::new(tmp.path().join("deps"));
        let mut manifest = calc_and_mkinc(tmp.path(), &resolver, "");
        commit_tagged(
            &tmp.path()
                .join("upstream")
                .join(cmod_core::types::sanitize_package_name_for_path(MKINC)),
            &[("cmod.toml", &typed_toml("mkinc", "binary", "# 1.1\n"))],
            "v1.1.0",
        );
        upstream_package(
            tmp.path(),
            &resolver,
            LIB,
            &[(
                "cmod.toml",
                &typed_toml(
                    "lib",
                    "static-lib",
                    &format!("[dependencies]\n\"{MKINC}\" = \"=1.0.0\"\n"),
                ),
            )],
        );
        manifest
            .dependencies
            .insert(LIB.to_string(), Dependency::Simple("^1".to_string()));
        let err = resolver
            .resolve(&manifest, None, false, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("'{LIB}' declares it as"))
                && err.contains("=1.0.0")
                && err.contains("does not accept 1.")
                && err.contains(&format!("'{CALC}' [build-dependencies]")),
            "{err}"
        );
    }
}
