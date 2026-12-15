//! Shared utilities for dependency artifact discovery across CLI commands.
//!
//! Functions in this module are used by `build`, `test`, `compile-commands`,
//! and `plan` to locate vendored/resolved dependency artifacts on disk.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmod_build::runner;
use cmod_core::cfg::CfgContext;
use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::{LockedPackage, Lockfile};
use cmod_core::manifest::{Build, Dependency, Manifest};
use cmod_core::shell::Shell;
use cmod_core::types::{sanitize_package_name_for_path, Profile};

/// Print a manifest's notes about `[target.*]` keys that still work but
/// should change, such as the deprecated `target_os = "darwin"`.
/// `[build] optimization` wins over the profile, so `optimization =
/// "debug"` makes a `--release` build compile as a debug one. `cmod init`
/// wrote that line before 0.1.0-alpha.19 (#246): say so when it applies.
pub fn warn_optimization_override(
    shell: &Shell,
    manifest: &Manifest,
    manifest_path: &Path,
    profile: Profile,
) {
    use cmod_core::types::OptimizationLevel;
    let pinned = manifest.build.as_ref().and_then(|b| b.optimization);
    if profile == Profile::Release && pinned == Some(OptimizationLevel::Debug) {
        shell.warn(format!(
            "{}: `[build] optimization = \"debug\"` overrides --release, so this build \
             compiles without optimization and without NDEBUG. Remove the line to let the \
             profile decide (`cmod init` wrote it before 0.1.0-alpha.19)",
            manifest_path.display()
        ));
    }
}

/// Warn about `manifest`'s `[target.*]` keys that cannot match, and the
/// keys it sets that are deprecated (#249).
pub fn warn_cfg(shell: &Shell, manifest: &Manifest, manifest_path: &Path) {
    let mut warnings = manifest.cfg_warnings();
    warnings.extend(manifest.deprecation_warnings());
    if warnings.is_empty() {
        return;
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let shown = manifest_path.strip_prefix(&cwd).unwrap_or(manifest_path);
    for w in warnings {
        shell.warn(format!("{}: {}", shown.display(), w));
    }
}

/// One package's view of a build: the context its `[target.*]` blocks are
/// evaluated in, its `[build]` with the matching blocks folded in
/// (ADR 0003), and what the build as a whole uses: its packages and their
/// features.
///
/// The root's is made once, where the build resolves its compiler
/// ([`PackageCfg::root`]), and passed down. A dependency's has the root's
/// triple, profile and compiler with the dependency's own features (see
/// [`dependency_cfg_context`]) and shares the root's [`BuildPackages`] and
/// [`FeaturePlan`]: neither is worked out again per member or dependency.
#[derive(Debug, Clone)]
pub struct PackageCfg {
    pub cfg: CfgContext,
    pub build: Build,
    pub packages: Arc<BuildPackages>,
    pub features: Arc<FeaturePlan>,
    /// The build's host side (ADR 0006): which packages run at build
    /// time, and the host builds of the tools their steps run.
    pub host: Arc<super::host::HostBuilds>,
    /// The path dependencies this build has built so far, shared by every
    /// package of the build: each is built once per configuration.
    pub path_deps: Arc<PathDepBuilds>,
    /// The build's standard library modules (ADR 0009): shared, like
    /// `path_deps`, by every package of one build; a host build has its own.
    pub std: Arc<super::std_module::StdModuleBuilds>,
    /// Why this package's link must run whatever its inputs: set for a
    /// host tool whose executable is not the one cmod linked (ADR 0006).
    pub relink: Option<cmod_build::incremental::RebuildReason>,
}

/// What [`PackageCfg::root`] does when a fetched package would run code at
/// build time without the root's consent (ADR 0006 section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingConsent {
    /// Fail before anything is built: every command that may run a step
    /// (`build`, `test`, `run`, `plan`), and a dry run (`explain` too, as
    /// it asks one).
    Fail,
    /// Warn, and go on: for the root a command reads without running
    /// (`compile-commands`, which then skips an unconsented step, so an
    /// editor still gets its database).
    Warn,
}

impl PackageCfg {
    /// The root package of `config` in `cfg`: its `[build]` folded for
    /// `cfg`, the packages the build uses (one walk, see
    /// [`BuildPackages::new`], asking `checkout` for the git packages it
    /// reaches) and their features, worked out from `cfg`'s over those
    /// packages (see [`FeaturePlan::new`]).
    ///
    /// Before anything is built or generated (ADR 0006,
    /// [`super::host::HostBuilds`]): a fetched package that would run code
    /// at build time needs the root's consent (`[security] build_tools`),
    /// checked first from the lock and the checkouts the walk found, so an
    /// unconsented tool is not even fetched; then the checkouts of the
    /// fetched tools and their host closures are asked of `checkout` too,
    /// and consent is checked again with what they hold. Without consent,
    /// `missing_consent` says whether that fails or warns. So does a build
    /// with tool steps that cannot build their tools for the host
    /// ([`super::host::HostBuilds::check_host`]: a GCC cross build without
    /// `HOST_CXX`, an MSVC cross build); after a warning it builds no tool
    /// and runs no step.
    pub fn root(
        config: &Config,
        cfg: CfgContext,
        lockfile: Option<&Lockfile>,
        mut checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
        shell: &Shell,
        missing_consent: MissingConsent,
    ) -> Result<Self, CmodError> {
        let build = package_build(&config.manifest, &cfg, shell)?;
        let mut packages = BuildPackages::new(config, &cfg, lockfile, &mut checkout)?;
        let consent = |result: Result<(), CmodError>| match (result, missing_consent) {
            (Err(e), MissingConsent::Warn) => {
                shell.warn(e.to_string());
                Ok(())
            }
            (result, _) => result,
        };
        let found = super::host::find_build_time(config, &cfg, &packages, lockfile)?;
        let policy = cmod_security::policy::BuildToolsPolicy::from_manifest(
            config.manifest.security.as_ref(),
        )?;
        let first = super::host::check_consent(&found, &policy, lockfile);
        let warned = first.is_err();
        consent(first)?;
        packages.add_checkouts(
            super::host::checkouts_to_find(&found, lockfile),
            &mut checkout,
        )?;
        let packages = Arc::new(packages);
        let host = super::host::HostBuilds::new(config, &cfg, packages.clone(), lockfile)?;
        // Again, with the fetched tools' own manifests read: fail closed on
        // anything they add. A warning is given once.
        let again = host.check_consent();
        if !(warned && again.is_err()) {
            consent(again)?;
        }
        consent(host.check_host(config))?;
        let features = FeaturePlan::new(config, &cfg, &packages)?;
        let std = Arc::new(super::std_module::StdModuleBuilds::for_root(config, &build));
        Ok(PackageCfg {
            cfg,
            build,
            packages,
            features: Arc::new(features),
            host: Arc::new(host),
            path_deps: Default::default(),
            std,
            relink: None,
        })
    }

    /// The context the workspace member in `dir` is evaluated in: this
    /// (the workspace root's) context with the member's features from the
    /// plan, which are its defaults plus what the members depending on it
    /// ask for.
    pub fn member_cfg(&self, dir: &Path, manifest: &Manifest) -> CfgContext {
        self.cfg.with_features(
            self.features
                .features_of(dir, &manifest.package.name, manifest)
                .unwrap_or_else(|| manifest.activated_features(&[], true)),
        )
    }

    /// This (the workspace root's) context for the workspace member in
    /// `dir`: the same, but its packages are those the member's own walk
    /// reaches (its dependencies, the members it depends on and theirs),
    /// as a build inside the member picks them (#278). With `tests`, its
    /// `[dev-dependencies]` are followed too. Nothing is fetched: a package
    /// the root's walk did not find (a dev-dependency only) stays unfound.
    pub fn for_member(
        &self,
        dir: &Path,
        manifest: &Manifest,
        lockfile: Option<&Lockfile>,
        tests: bool,
    ) -> Result<PackageCfg, CmodError> {
        let mut manifest = manifest.clone();
        if tests {
            for (name, dep) in manifest.dev_dependencies.clone() {
                manifest.dependencies.entry(name).or_insert(dep);
            }
        }
        let packages =
            self.packages
                .walk_from(&[(manifest, dir.to_path_buf())], lockfile, &self.cfg)?;
        Ok(PackageCfg {
            packages: Arc::new(packages),
            ..self.clone()
        })
    }
}

/// `manifest`'s `[build]` folded for `cfg` (`Manifest::effective_build`).
/// Under `--verbose`, lists the `[target.*.build]` blocks that matched.
pub fn package_build(
    manifest: &Manifest,
    cfg: &CfgContext,
    shell: &Shell,
) -> Result<Build, CmodError> {
    for key in manifest.matched_build_blocks(cfg)? {
        shell.verbose(
            "Matched",
            format!("[target.'{}'.build] for {}", key, manifest.package.name),
        );
    }
    manifest.effective_build(cfg)
}

/// The assembly files a build of the package in `root` (whose manifest is
/// `manifest`) assembles with `compiler`, `build` being its `[build]`
/// folded for the build (ADR 0005). Fails, naming the package, the
/// manifest and each pattern or file, when:
///
/// - an `assembly` pattern, in `[build]` or in any `[target.*.build]`
///   block whether or not it matches this build, matches no file under the
///   source directories of every context, so a typo in another platform's
///   pattern fails here too;
/// - such a pattern matches a file that is not `.S`, `.s` or `.asm`;
/// - this build would assemble a `.asm` file with Clang or GCC, or a `.S`
///   or `.s` file with MSVC.
pub fn package_assembly(
    root: &Path,
    manifest: &Manifest,
    build: &Build,
    compiler: &cmod_core::types::Compiler,
) -> Result<Vec<PathBuf>, CmodError> {
    let patterns = manifest.assembly_patterns();
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let shown = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let dirs = manifest.all_contexts_build().source_dirs(root);
    let mut errors = Vec::new();
    for (place, pattern) in &patterns {
        let matched = match runner::files_matching_assembly_pattern(&dirs, pattern) {
            Ok(matched) => matched,
            Err(e) => {
                errors.push(format!("`{}` in {}: {}", pattern, place, e));
                continue;
            }
        };
        if matched.is_empty() {
            errors.push(format!(
                "assembly pattern `{}` in {} matches no file under {}",
                pattern,
                place,
                dirs.iter().map(|d| shown(d)).collect::<Vec<_>>().join(", ")
            ));
        }
        for file in matched.iter().filter(|f| !runner::is_assembly_source(f)) {
            errors.push(format!(
                "assembly pattern `{}` in {} matches {}, which is not an assembly source \
                 (.S, .s or .asm)",
                pattern,
                place,
                shown(file)
            ));
        }
    }
    let files = if errors.is_empty() {
        runner::discover_assembly(root, build)?
    } else {
        Vec::new()
    };
    let msvc = *compiler == cmod_core::types::Compiler::Msvc;
    for file in &files {
        let masm = file.extension().and_then(|e| e.to_str()) == Some("asm");
        if masm != msvc {
            errors.push(format!(
                "{} cannot be assembled with compiler = \"{}\": {} (list `.asm` files in a \
                 [target.'cfg(compiler = \"msvc\")'.build] block and `.S` files in a \
                 [target.'cfg(not(compiler = \"msvc\"))'.build] block)",
                shown(file),
                compiler,
                if masm {
                    "`.asm` files are MASM, which only MSVC's ml64 assembles"
                } else {
                    "MSVC assembles only `.asm` (MASM) files"
                }
            ));
        }
    }
    if errors.is_empty() {
        Ok(files)
    } else {
        Err(CmodError::InvalidManifest {
            reason: format!(
                "{}: package `{}`: {}",
                root.join("cmod.toml").display(),
                manifest.package.name,
                errors.join("; ")
            ),
        })
    }
}

/// Check, before anything is built, that `backend` can assemble each of
/// `assembly`, the files [`package_assembly`] listed for the package in
/// `root`: under MSVC, that `ml64.exe` is next to `cl.exe` (ADR 0005). The
/// error names the package, its manifest, the file and the reason.
pub fn check_assembler(
    root: &Path,
    manifest: &Manifest,
    backend: &dyn cmod_build::compiler::CompilerBackend,
    assembly: &[PathBuf],
) -> Result<(), CmodError> {
    for file in assembly {
        let unit = cmod_build::compiler::CompileUnit {
            source: file,
            kind: cmod_build::compiler::UnitKind::Assembly,
            obj: Path::new("assembly.o"),
            bmis: &[],
        };
        if let Err(e) = backend.unit_commands(&unit) {
            let reason = match e {
                CmodError::BuildFailed { reason } => reason,
                other => other.to_string(),
            };
            return Err(CmodError::BuildFailed {
                reason: format!(
                    "{}: package `{}`: {}",
                    root.join("cmod.toml").display(),
                    manifest.package.name,
                    reason
                ),
            });
        }
    }
    Ok(())
}

/// The `.S`, `.s` and `.asm` files under the source directories of every
/// context of the package in `root` that no `assembly` pattern names, in
/// `[build]` or in any `[target.*.build]` block: cmod ignores them (ADR
/// 0005), and `cmod build --verbose` and `cmod check` say so. A file listed
/// only for another platform is not among them, nor one `[build] exclude`
/// removes from the package.
pub fn unlisted_assembly(root: &Path, manifest: &Manifest) -> Result<Vec<PathBuf>, CmodError> {
    let patterns: Vec<String> = manifest
        .assembly_patterns()
        .into_iter()
        .map(|(_, p)| p)
        .collect();
    let build = manifest.all_contexts_build();
    runner::unmatched_assembly(&build.source_dirs(root), &patterns, &build.exclude)
}

/// The context a dependency's `[target.*]` blocks are evaluated in: the
/// consuming build's triple, profile and compiler (`cfg`), with the
/// dependency's own active features from the build's `plan`. The
/// consumer's `--features` are never among them.
///
/// A dependency the plan did not reach (its manifest was not on disk when
/// the plan was made) gets what `consumer_manifest`'s declaration of it in
/// `cfg` asks for, and its defaults unless that declaration sets
/// `default_features = false`.
pub fn dependency_cfg_context(
    cfg: &CfgContext,
    plan: &FeaturePlan,
    consumer_manifest: &Manifest,
    dep_name: &str,
    dep_dir: &Path,
    dep_manifest: &Manifest,
) -> CfgContext {
    let features = plan
        .features_of(dep_dir, dep_name, dep_manifest)
        .unwrap_or_else(
            || match consumer_manifest.dependencies_for(cfg).get(dep_name) {
                Some(Dependency::Detailed(d)) => {
                    dep_manifest.activated_features(&d.features, d.default_features)
                }
                _ => dep_manifest.activated_features(&[], true),
            },
        );
    cfg.with_features(features)
}

/// The features each package a build uses is built with (ADR 0003),
/// worked out once per build from the root's active features. They are
/// never read from `cmod.lock`, which holds the features of whichever
/// `cmod resolve` wrote it, not those of this build.
///
/// A dependency gets the features every declaration of it in the build's
/// context asks for (`features = [...]`, in `[dependencies]` and in the
/// matching `[target.*.dependencies]` blocks), those its consumers' active
/// features enable through `dep/feature` entries, and its `default`
/// features unless every declaration sets `default_features = false`;
/// each of those then enables features further down, as far as the graph
/// goes. A workspace member is also built on its own, so it keeps its
/// defaults and adds what the members that depend on it ask for.
///
/// The plan covers the packages of the build's one walk
/// ([`BuildPackages`]) and reads their manifests from it: it fetches
/// nothing and never reaches a package only another target uses. Path
/// dependencies and members are keyed by directory, so a path dependency
/// and the workspace member it points at are one package; git
/// dependencies by name, as `cmod.lock` holds one package per name,
/// wherever it is checked out.
///
/// Each package is planned per [`Side`] (ADR 0006): a host tool and what
/// it needs are built for the host, apart from the target build, so the
/// features one side asks for never reach the other, as Cargo's resolver
/// v2 keeps host and target features apart. The host side is planned
/// only when the host's context is known ([`FeaturePlan::with_host`]).
#[derive(Debug, Default, Clone)]
pub struct FeaturePlan {
    requests: HashMap<(Side, PlanKey), FeatureRequest>,
    /// The canonical checkout directory of each git package the plan
    /// reached, so a reader that knows a package by its directory alone
    /// (`cmod emit-cmake`) finds it too.
    checkouts: HashMap<PathBuf, PlanKey>,
    /// The side [`FeaturePlan::features_of`] reads.
    side: Side,
}

/// Which build of a package a plan entry is for (ADR 0006): the build's
/// target, or the host, for tools and what they need.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Side {
    #[default]
    Target,
    Host,
}

/// How the plan names a package: by its directory (path dependencies and
/// workspace members) or by its locked name (git dependencies).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PlanKey {
    Dir(PathBuf),
    Locked(String),
}

/// What a package's consumers ask of it.
#[derive(Debug, Clone, Default)]
struct FeatureRequest {
    features: BTreeSet<String>,
    default_features: bool,
}

impl FeatureRequest {
    /// Add `other` to this request; whether that changed it.
    fn merge(&mut self, other: &FeatureRequest) -> bool {
        let before = (self.features.len(), self.default_features);
        self.features.extend(other.features.iter().cloned());
        self.default_features |= other.default_features;
        before != (self.features.len(), self.default_features)
    }
}

impl FeaturePlan {
    /// The plan for a build of `config` in `cfg`, over `packages`: `cfg`'s
    /// features are the root's active ones and its triple selects
    /// `[target.*.dependencies]`, as it did for the walk. A path
    /// dependency's manifest that exists but does not load is an error.
    pub fn new(
        config: &Config,
        cfg: &CfgContext,
        packages: &BuildPackages,
    ) -> Result<Self, CmodError> {
        Self::with_host(config, cfg, None, packages)
    }

    /// [`FeaturePlan::new`], and with `host`, the host's context (its
    /// triple, `release`, the root's compiler), the host side too: each
    /// `[build-dependencies]` declaration of a package either side plans
    /// asks the host side for features, as a `[dependencies]` one asks its
    /// own side, and a host package's dependencies are those it has in
    /// `host`.
    pub fn with_host(
        config: &Config,
        cfg: &CfgContext,
        host: Option<&CfgContext>,
        packages: &BuildPackages,
    ) -> Result<Self, CmodError> {
        let mut plan = FeaturePlan::default();
        let mut manifests: HashMap<PlanKey, (Manifest, PathBuf)> = HashMap::new();
        let mut todo: Vec<(Side, PlanKey)> = Vec::new();
        let contexts = Contexts { target: cfg, host };

        let root_active = cfg.features().cloned().unwrap_or_default();
        plan.request(
            &config.manifest,
            &config.root,
            &root_active,
            Side::Target,
            &contexts,
            packages,
            &mut manifests,
            &mut todo,
        )?;

        if config.manifest.is_workspace() {
            let root_dir = canonical(&config.root);
            let ws = cmod_workspace::WorkspaceManager::load(&config.root)?;
            for member in ws.members {
                let dir = canonical(&member.path);
                if dir == root_dir {
                    continue;
                }
                let key = PlanKey::Dir(dir);
                plan.requests
                    .entry((Side::Target, key.clone()))
                    .or_default()
                    .merge(&FeatureRequest {
                        features: BTreeSet::new(),
                        default_features: true,
                    });
                manifests
                    .entry(key.clone())
                    .or_insert((member.manifest, member.path));
                todo.push((Side::Target, key));
            }
        }

        while let Some((side, key)) = todo.pop() {
            let Some((manifest, dir)) = manifests.get(&key).cloned() else {
                continue;
            };
            let request = plan.requests.get(&(side, key)).cloned().unwrap_or_default();
            let requested: Vec<String> = request.features.into_iter().collect();
            let active = manifest.activated_features(&requested, request.default_features);
            plan.request(
                &manifest,
                &dir,
                &active,
                side,
                &contexts,
                packages,
                &mut manifests,
                &mut todo,
            )?;
        }
        Ok(plan)
    }

    /// This plan, read for `side`: [`FeaturePlan::features_of`] of the
    /// copy answers for that side's builds. A host package's
    /// [`PackageCfg`] carries the host view, so its dependencies get their
    /// host features from code that knows nothing of sides.
    pub fn view(&self, side: Side) -> FeaturePlan {
        FeaturePlan {
            side,
            ..self.clone()
        }
    }

    /// The active features of the package `name` in `dir` (whose manifest
    /// is `manifest`) on this plan's side (the target's, unless this is a
    /// [`FeaturePlan::view`]), or `None` when the plan did not reach it
    /// there. A git package is found by its locked name or by the checkout
    /// the build's walk found it in.
    pub fn features_of(
        &self,
        dir: &Path,
        name: &str,
        manifest: &Manifest,
    ) -> Option<BTreeSet<String>> {
        let dir = canonical(dir);
        let side = self.side;
        self.requests
            .get(&(side, PlanKey::Dir(dir.clone())))
            .or_else(|| {
                self.requests
                    .get(&(side, self.checkouts.get(&dir)?.clone()))
            })
            .or_else(|| {
                self.requests
                    .get(&(side, PlanKey::Locked(name.to_string())))
            })
            .map(|request| {
                let requested: Vec<String> = request.features.iter().cloned().collect();
                manifest.activated_features(&requested, request.default_features)
            })
    }

    /// Record what `manifest` (the package in `dir`, planned on `side`
    /// with `active` features) asks of each dependency it has in that
    /// side's context, and, when the host side is planned, of each of its
    /// build-dependencies on the host side; queue every package whose
    /// request that changed. A git dependency is found where the build's
    /// walk found it, and only there.
    #[allow(clippy::too_many_arguments)]
    fn request(
        &mut self,
        manifest: &Manifest,
        dir: &Path,
        active: &BTreeSet<String>,
        side: Side,
        contexts: &Contexts<'_>,
        packages: &BuildPackages,
        manifests: &mut HashMap<PlanKey, (Manifest, PathBuf)>,
        todo: &mut Vec<(Side, PlanKey)>,
    ) -> Result<(), CmodError> {
        let cfg = match side {
            Side::Target => contexts.target,
            Side::Host => contexts.host.unwrap_or(contexts.target),
        };
        let mut tables = vec![(side, manifest.dependencies_for(cfg))];
        if contexts.host.is_some() && !manifest.build_dependencies.is_empty() {
            tables.push((Side::Host, manifest.build_dependencies.clone()));
        }
        for (dep_side, deps) in &tables {
            self.request_table(
                manifest, dir, active, *dep_side, deps, packages, manifests, todo,
            )?;
        }
        Ok(())
    }

    /// [`FeaturePlan::request`] for one of `manifest`'s tables, `deps`,
    /// whose packages are planned on `side`.
    #[allow(clippy::too_many_arguments)]
    fn request_table(
        &mut self,
        manifest: &Manifest,
        dir: &Path,
        active: &BTreeSet<String>,
        side: Side,
        deps: &BTreeMap<String, Dependency>,
        packages: &BuildPackages,
        manifests: &mut HashMap<PlanKey, (Manifest, PathBuf)>,
        todo: &mut Vec<(Side, PlanKey)>,
    ) -> Result<(), CmodError> {
        let mut requests: BTreeMap<&str, FeatureRequest> = BTreeMap::new();
        for (name, dep) in deps {
            let request = requests.entry(name.as_str()).or_default();
            match dep {
                Dependency::Detailed(d) => {
                    request.features.extend(d.features.iter().cloned());
                    request.default_features = d.default_features;
                }
                Dependency::Simple(_) => request.default_features = true,
            }
        }
        for feature in active {
            for entry in manifest.features.get(feature).into_iter().flatten() {
                // The last `/`: a git dependency's name has slashes of its
                // own (`github.com/acme/lib/fast`), a feature name none.
                if let Some((dep, dep_feature)) = entry.rsplit_once('/') {
                    if let Some(request) = requests.get_mut(dep.trim_end_matches('?')) {
                        request.features.insert(dep_feature.to_string());
                    }
                }
            }
        }

        for (name, request) in requests {
            let (key, dep_dir) = match deps[name].path() {
                Some(path) => {
                    let dep_dir = dir.join(path);
                    (PlanKey::Dir(canonical(&dep_dir)), dep_dir)
                }
                None => match packages.checkout_of(name) {
                    Some(dep_dir) => (PlanKey::Locked(name.to_string()), dep_dir.to_path_buf()),
                    None => continue,
                },
            };
            if !manifests.contains_key(&key) {
                let Some(dep_manifest) = packages.manifest(&dep_dir)? else {
                    continue;
                };
                if matches!(key, PlanKey::Locked(_)) {
                    self.checkouts.insert(canonical(&dep_dir), key.clone());
                }
                manifests.insert(key.clone(), (dep_manifest, dep_dir));
            }
            let changed = match self.requests.entry((side, key.clone())) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(request);
                    true
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    slot.get_mut().merge(&request)
                }
            };
            if changed {
                todo.push((side, key));
            }
        }
        Ok(())
    }
}

/// The contexts a [`FeaturePlan`] evaluates `[target.*.dependencies]`
/// blocks in: the build's, and the host's when the host side is planned.
struct Contexts<'a> {
    target: &'a CfgContext,
    host: Option<&'a CfgContext>,
}

/// `path` with symlinks and `..` resolved, or as given when it does not
/// exist.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Collected artifacts from a built dependency.
#[derive(Debug, Default, Clone)]
pub struct DepArtifacts {
    /// Module name → PCM file path.
    pub pcms: HashMap<String, PathBuf>,
    /// Object and static library files for linking.
    pub objs: Vec<PathBuf>,
    /// Include directories (`-I` paths) from dependencies.
    pub include_dirs: Vec<PathBuf>,
    /// The dependencies with `[[generate]]` entries, for a command that
    /// does not build them but needs their generated headers on disk
    /// (`cmod compile-commands`).
    pub generators: Vec<DepGenerator>,
    /// The system libraries and frameworks the dependencies need linked
    /// (ADR 0007), each once.
    pub link: cmod_build::compiler::LinkLibs,
    /// The compile flags the dependencies' `public_defines` and
    /// `public_flags` give the packages that use them (ADR 0008), each once.
    pub compile_flags: Vec<String>,
}

impl DepArtifacts {
    /// Add `other`'s artifacts after these. An object or include directory
    /// already here is not added again: a package reached through two
    /// dependencies is linked and searched once.
    pub fn merge(&mut self, other: &DepArtifacts) {
        self.pcms.extend(other.pcms.clone());
        for obj in &other.objs {
            if !self.objs.contains(obj) {
                self.objs.push(obj.clone());
            }
        }
        for dir in &other.include_dirs {
            if !self.include_dirs.contains(dir) {
                self.include_dirs.push(dir.clone());
            }
        }
        self.generators.extend(other.generators.clone());
        self.link.merge(&other.link);
        add_flags(&mut self.compile_flags, &other.compile_flags);
    }
}

/// Append each of `flags` not already in `to`.
pub fn add_flags(to: &mut Vec<String>, flags: &[String]) {
    for flag in flags {
        if !to.contains(flag) {
            to.push(flag.clone());
        }
    }
}

/// The compile flags a package's effective `[build]` passes to its own
/// compiles and to those of the packages that use it (ADR 0008), for the
/// compiler of the build.
pub fn public_flags(config: &Config, build: &cmod_core::manifest::Build) -> Vec<String> {
    build.public_compile_flags(&super::build::manifest_compiler(config))
}

/// The path dependencies a build has built, each with the artifacts a
/// package depending on it uses: its own and, after them, those of its own
/// path dependencies, transitively.
#[derive(Debug, Default)]
pub struct PathDepBuilds {
    state: std::sync::Mutex<PathDepState>,
}

/// Where each build's artifacts are, the configuration last built into each
/// build directory, and the packages being built.
#[derive(Debug, Default)]
struct PathDepState {
    built: HashMap<String, BuiltPathDep>,
    /// Build directory → the key of the configuration last built into it.
    last: HashMap<PathBuf, String>,
    /// The package directories being built, outermost first.
    active: Vec<PathBuf>,
}

#[derive(Debug)]
struct BuiltPathDep {
    artifacts: DepArtifacts,
    /// The build directory and key of every build the artifacts come from.
    outputs: Vec<(PathBuf, String)>,
}

impl PathDepBuilds {
    /// The artifacts of the build with this key, and the builds they come
    /// from, if it was built and no build of another configuration has
    /// since written over any of them (two packages may need one library
    /// with and without `-fPIC`, in the same build directory).
    pub fn get(&self, key: &str) -> Option<(DepArtifacts, Vec<(PathBuf, String)>)> {
        let state = self.lock();
        let built = state.built.get(key)?;
        built
            .outputs
            .iter()
            .all(|(dir, key)| state.last.get(dir) == Some(key))
            .then(|| (built.artifacts.clone(), built.outputs.clone()))
    }

    /// Record that the configuration `key` was built into `build_dir`.
    pub fn built_into(&self, build_dir: &Path, key: &str) {
        self.lock()
            .last
            .insert(build_dir.to_path_buf(), key.to_string());
    }

    /// Record a build's artifacts under its key, with the builds they come
    /// from.
    pub fn insert(&self, key: String, artifacts: DepArtifacts, outputs: Vec<(PathBuf, String)>) {
        self.lock()
            .built
            .insert(key, BuiltPathDep { artifacts, outputs });
    }

    /// Start building the package in `dir`: false when it is being built
    /// already, as a path dependency of itself (a cycle).
    pub fn enter(&self, dir: &Path) -> bool {
        let mut state = self.lock();
        if state.active.iter().any(|d| d == dir) {
            return false;
        }
        state.active.push(dir.to_path_buf());
        true
    }

    /// Finish building the package in `dir`.
    pub fn leave(&self, dir: &Path) {
        let mut state = self.lock();
        if let Some(i) = state.active.iter().rposition(|d| d == dir) {
            state.active.remove(i);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PathDepState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// The system libraries and frameworks a package's effective `[build]`
/// names (ADR 0007).
pub fn link_libs(build: &cmod_core::manifest::Build) -> cmod_build::compiler::LinkLibs {
    cmod_build::compiler::LinkLibs::new(&build.system_libs, &build.frameworks)
}

/// The workspace the package `config` is a member of, as Cargo finds it:
/// the nearest directory above the package whose `cmod.toml` has a
/// `[workspace]`, when that workspace's members include the package. Its
/// configuration, whose lockfile the members share (#269). `None` for a
/// package outside a workspace, for a workspace root, and when a
/// `cmod.toml` on the way cannot be read: the package is then used alone.
///
/// Only the lockfile, its packages and the resolution are the workspace's:
/// callers never run the root's hooks for a command started in a member.
/// The search stops at a `cmod.toml` another user owns (a shared directory
/// such as `/tmp`), and the root is checked as [`Config::load`] checks a
/// package.
pub fn enclosing_workspace(config: &Config) -> Option<Config> {
    if config.manifest.is_workspace() {
        return None;
    }
    let package = path_dep_dir(&config.root, Path::new("."));
    for ancestor in package.ancestors().skip(1) {
        let path = ancestor.join("cmod.toml");
        if !path.is_file() {
            continue;
        }
        if !owned_like(&path, &config.manifest_path) {
            return None;
        }
        let root = Config::load_package(ancestor).ok()?;
        if let Some(security) = &root.manifest.security {
            security.check_build_tools().ok()?;
        }
        if !root.manifest.is_workspace() {
            continue;
        }
        let ws = cmod_workspace::WorkspaceManager::load(ancestor).ok()?;
        let member = ws
            .members
            .iter()
            .any(|m| path_dep_dir(&m.path, Path::new(".")) == package);
        return member.then_some(root);
    }
    None
}

/// Whether the `cmod.toml` at `path` can be trusted as `reference`'s
/// workspace: a regular file, not a link, owned by `reference`'s owner, in
/// a directory that owner owns and no group or other user can write to, so
/// no one else
/// can put it there or swap it after this check. Always on platforms
/// without Unix owners.
fn owned_like(path: &Path, reference: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(owner) = std::fs::metadata(reference).map(|m| m.uid()) else {
            return false;
        };
        let file = std::fs::symlink_metadata(path);
        let dir = path.parent().map(std::fs::symlink_metadata);
        match (file, dir) {
            (Ok(file), Some(Ok(dir))) => {
                file.file_type().is_file()
                    && file.uid() == owner
                    && dir.is_dir()
                    && dir.uid() == owner
                    && dir.mode() & 0o022 == 0
            }
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, reference);
        true
    }
}

/// `config`, or for a workspace member its workspace's: the package whose
/// lockfile `cmod resolve` and `cmod update` write (#269). For a member,
/// the process moves to the workspace root, as if run there: the resolver
/// reads the root manifest's path dependencies from the directory it runs
/// in.
pub fn lockfile_owner(config: Config, shell: &Shell) -> Result<Config, CmodError> {
    match enclosing_workspace(&config) {
        Some(ws) => {
            enter_workspace_root(&ws, shell)?;
            Ok(ws)
        }
        None => Ok(config),
    }
}

/// Run from the root of the workspace `ws`, as [`lockfile_owner`] does.
pub fn enter_workspace_root(ws: &Config, shell: &Shell) -> Result<(), CmodError> {
    shell.verbose(
        "Workspace",
        format!("{} (its cmod.lock)", ws.root.display()),
    );
    std::env::set_current_dir(&ws.root)?;
    Ok(())
}

/// Run in `dir` until dropped, then in the directory it was entered from.
pub struct InDir(PathBuf);

impl InDir {
    pub fn enter(dir: &Path) -> Result<Self, CmodError> {
        let back = std::env::current_dir()?;
        std::env::set_current_dir(dir)?;
        Ok(InDir(back))
    }
}

impl Drop for InDir {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

/// The configuration of the package in `dir` or the nearest directory
/// above it, as [`Config::load`] finds it. In a workspace member, with the
/// workspace's lockfile, dependency checkouts and vendored copies (#271);
/// a lockfile of the member's own, written by an earlier cmod, is not
/// read, and a warning says so.
pub fn load_config(dir: &Path, shell: &Shell) -> Result<Config, CmodError> {
    let mut config = Config::load(dir)?;
    if let Some(ws) = enclosing_workspace(&config) {
        let own = config.lockfile_path.clone();
        config.join_workspace(ws.root);
        if own.is_file() {
            shell.warn(format!(
                "{} is not used: a workspace member uses the workspace's {}; delete it",
                own.display(),
                config.lockfile_path.display()
            ));
        }
    }
    Ok(config)
}

/// The directory of a path dependency declared as `path` by the package in
/// `declarer_dir`, in one spelling however it is reached (`app/../leaf`
/// and `app/../mid/../leaf` are the same package): symbolic links and `..`
/// resolved, without the verbatim prefix Windows adds. As joined when it
/// does not exist.
pub fn path_dep_dir(declarer_dir: &Path, path: &Path) -> PathBuf {
    let dir = declarer_dir.join(path);
    match dir.canonicalize() {
        Ok(real) => super::host::plain(&real),
        Err(_) => dir,
    }
}

/// A dependency that generates headers, with what `cmod build` generates
/// them from: its root, its manifest and its context (the build's, with
/// the dependency's own features).
#[derive(Debug, Clone)]
pub struct DepGenerator {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub cfg: CfgContext,
    pub origin: cmod_build::generate::PackageOrigin,
    /// Its generated include directory in the build: a host build's for a
    /// package built for the host (ADR 0006).
    pub gen_dir: PathBuf,
}

/// Map each module that `sources` declare to its BMI in `bmi_dir`.
///
/// `bmi_ext` must come from the backend that built `bmi_dir`
/// (`CompilerBackend::bmi_extension`): Clang writes `.pcm`, GCC `.gcm` and
/// MSVC `.ifc`. Modules whose BMI is missing are left out.
pub fn collect_module_bmis(
    bmi_dir: &Path,
    sources: &[PathBuf],
    bmi_ext: &str,
) -> HashMap<String, PathBuf> {
    let mut bmis = HashMap::new();
    if !bmi_dir.exists() {
        return bmis;
    }
    for source in sources {
        if let Ok(Some(mod_name)) = runner::extract_module_name(source) {
            let sanitized = cmod_build::plan::sanitize_name(&mod_name);
            let bmi_path = bmi_dir.join(format!("{}.{}", sanitized, bmi_ext));
            if bmi_path.exists() {
                bmis.insert(mod_name, bmi_path);
            }
        }
    }
    bmis
}

/// Build an HTTP remote-cache client honoring the manifest's `[cache]`
/// settings: `auth_token_env` (bearer token read from the environment),
/// `timeout`, and `retries`.
pub fn remote_cache_client(
    config: &Config,
    url: &str,
    mode: cmod_cache::RemoteCacheMode,
) -> cmod_cache::HttpRemoteCache {
    let cache_cfg = config.manifest.cache.as_ref();
    let token = cache_cfg
        .and_then(|c| c.auth_token_env.as_deref())
        .and_then(|name| std::env::var(name).ok());

    let mut client = cmod_cache::HttpRemoteCache::new(url, mode).with_auth_token(token);
    if let Some(secs) = cache_cfg.and_then(|c| c.timeout) {
        client = client.with_timeout(std::time::Duration::from_secs(secs));
    }
    if let Some(retries) = cache_cfg.and_then(|c| c.retries) {
        client = client.with_retries(retries);
    }
    client
}

/// Find a dependency on disk, checking `vendor/` first, then `build/deps/`.
///
/// Both directories name a package's directory after it with path
/// separators replaced (`github.com_user_repo`), as `cmod vendor` and the
/// resolver write it. `vendor/github.com/user/repo`, laid out by hand, is
/// found too.
pub fn find_dep_on_disk(vendor_dir: &Path, deps_dir: &Path, pkg_name: &str) -> Option<PathBuf> {
    let sanitized = sanitize_package_name_for_path(pkg_name);
    [
        vendor_dir.join(&sanitized),
        vendor_dir.join(pkg_name),
        deps_dir.join(&sanitized),
    ]
    .into_iter()
    .find(|path| path.exists())
}

/// The file `cmod vendor` writes in each package it vendors: the commit it
/// exported and the SHA-256 of every file, so a build can tell the vendored
/// copy is still that commit.
pub const VENDOR_CHECKSUM_FILE: &str = ".cmod-checksum.json";

/// The contents of [`VENDOR_CHECKSUM_FILE`].
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct VendorChecksum {
    /// The locked commit the files were exported from.
    pub commit: String,
    /// Path relative to the package (with `/`) → SHA-256 of its contents.
    pub files: BTreeMap<String, String>,
}

/// Hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// The first eight characters of a commit, for messages.
fn short_commit(commit: &str) -> &str {
    &commit[..8.min(commit.len())]
}

/// Check that the vendored copy of `pkg` in `dir` is its locked commit: the
/// commit [`VENDOR_CHECKSUM_FILE`] records, with every file it lists
/// unchanged, or for a vendored git checkout its HEAD. A copy without
/// either, or a package with no locked commit, is taken as it is.
pub fn verify_vendored(pkg: &LockedPackage, dir: &Path) -> Result<(), CmodError> {
    let Some(expected) = pkg.commit.as_deref() else {
        return Ok(());
    };
    let stale = |actual: &str| {
        CmodError::Other(format!(
            "vendored {} is commit {}, but cmod.lock locks {}; run `cmod vendor --sync`",
            pkg.name,
            short_commit(actual),
            short_commit(expected)
        ))
    };

    let checksum_path = dir.join(VENDOR_CHECKSUM_FILE);
    if checksum_path.exists() {
        let checksum: VendorChecksum =
            serde_json::from_str(&std::fs::read_to_string(&checksum_path)?).map_err(|e| {
                CmodError::Other(format!("unreadable {}: {}", checksum_path.display(), e))
            })?;
        if checksum.commit != expected {
            return Err(stale(&checksum.commit));
        }
        let changed: Vec<&str> = checksum
            .files
            .iter()
            .filter(|(rel, sum)| {
                std::fs::read(dir.join(rel))
                    .map(|bytes| sha256_hex(&bytes))
                    .ok()
                    != Some((*sum).clone())
            })
            .map(|(rel, _)| rel.as_str())
            .collect();
        if !changed.is_empty() {
            let shown: Vec<&str> = changed.iter().take(5).copied().collect();
            let more = match changed.len() - shown.len() {
                0 => String::new(),
                n => format!(" and {} more", n),
            };
            return Err(CmodError::SecurityViolation {
                reason: format!(
                    "vendored {} differs from commit {}: {}{} changed or missing; run `cmod vendor --sync` to restore it",
                    pkg.name,
                    short_commit(expected),
                    shown.join(", "),
                    more
                ),
            });
        }
        return Ok(());
    }

    if dir.join(".git").exists() {
        let head = git2::Repository::open(dir)
            .and_then(|repo| repo.head()?.peel_to_commit().map(|c| c.id().to_string()))
            .map_err(|e| CmodError::GitError {
                reason: format!("vendored {}: {}", pkg.name, e),
            })?;
        if head != expected {
            return Err(stale(&head));
        }
    }
    Ok(())
}

/// Tracked files of the git checkout in `dir` that differ from its HEAD
/// (build outputs and other untracked files aside), relative to `dir`.
pub fn modified_tracked_files(dir: &Path) -> Result<Vec<String>, CmodError> {
    let repo = git2::Repository::open(dir).map_err(|e| CmodError::GitError {
        reason: format!("failed to open {}: {}", dir.display(), e),
    })?;
    let mut options = git2::StatusOptions::new();
    options.include_untracked(false).include_ignored(false);
    let statuses = repo
        .statuses(Some(&mut options))
        .map_err(|e| CmodError::GitError {
            reason: format!("failed to read the status of {}: {}", dir.display(), e),
        })?;
    Ok(statuses
        .iter()
        .filter(|entry| entry.status() != git2::Status::CURRENT)
        .filter_map(|entry| entry.path().map(String::from))
        .collect())
}

/// Files directly in `dir` with extension `ext`, sorted. Sorted because the
/// order becomes a link command's order: unsorted, the link key changes
/// from one build to the next and the output is not reproducible.
pub fn files_with_extension(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some(ext))
        .collect();
    files.sort();
    files
}

/// What a built dependency contributes to a link: its `.a` archives, or
/// its `.o` objects when it produced no archive. Sorted.
pub fn linkable_artifacts(build_dir: &Path) -> Vec<PathBuf> {
    let archives = files_with_extension(build_dir, "a");
    if !archives.is_empty() {
        return archives;
    }
    files_with_extension(&build_dir.join("obj"), "o")
}

/// Whether the build fetches `pkg` when it is not on disk, as
/// [`ensure_dep_on_disk`] does: a git URL and a locked commit. Path
/// dependencies (`path:` URLs) are not fetched.
pub fn is_fetched(pkg: &LockedPackage) -> bool {
    pkg.commit.is_some()
        && pkg
            .repo
            .as_deref()
            .is_some_and(|url| !url.starts_with("path:"))
}

/// The dependency's checkout, if it is on disk at the locked commit (or
/// vendored). Unlike [`ensure_dep_on_disk`], never fetches or removes
/// anything: for dry runs.
pub fn locked_checkout_on_disk(
    pkg: &LockedPackage,
    vendor_dir: &Path,
    deps_dir: &Path,
) -> Option<PathBuf> {
    let d = find_dep_on_disk(vendor_dir, deps_dir, &pkg.name)?;
    if !d.join("cmod.toml").exists() {
        return None;
    }
    match &pkg.commit {
        Some(expected) if d.starts_with(deps_dir) => git2::Repository::open(&d)
            .and_then(|repo| repo.head()?.peel_to_commit().map(|c| c.id()))
            .ok()
            .filter(|head| head.to_string() == *expected)
            .map(|_| d),
        _ => verify_vendored(pkg, &d).ok().map(|_| d),
    }
}

/// Ensure a git dependency is present on disk, cloning it if necessary.
///
/// First checks `vendor/` and `build/deps/` via `find_dep_on_disk()`. A
/// vendored copy must be the locked commit ([`verify_vendored`]); a
/// checkout in `build/deps/` at another commit is replaced when cmod
/// cloned it ([`cmod_resolver::git::cmod_checkout`]), and is an error
/// otherwise: a repository the user put there is never deleted. A dependency
/// not on disk is cloned from the lockfile's `repo` URL at the locked
/// `commit`, except `offline`, which fails instead (and leaves a stale
/// checkout alone). Returns the path if the dep has a `cmod.toml`, or `None`.
pub fn ensure_dep_on_disk(
    pkg: &LockedPackage,
    vendor_dir: &Path,
    deps_dir: &Path,
    offline: bool,
    shell: &cmod_core::shell::Shell,
) -> Result<Option<PathBuf>, cmod_core::error::CmodError> {
    // Its name names its directory: never `..` or a drive.
    cmod_core::types::check_dependency_name(&pkg.name)
        .map_err(|reason| CmodError::InvalidManifest { reason })?;
    // Try finding it on disk first
    if let Some(d) = find_dep_on_disk(vendor_dir, deps_dir, &pkg.name) {
        if d.join("cmod.toml").exists() {
            // For deps in build/deps/ (not vendor), verify the checked-out commit
            // matches the lockfile to avoid reusing stale checkouts.
            let is_in_deps_dir = d.starts_with(deps_dir);
            if is_in_deps_dir {
                if let Some(expected_commit) = &pkg.commit {
                    let matches = git2::Repository::open(&d)
                        .and_then(|repo| repo.head()?.peel_to_commit().map(|c| c.id()))
                        .map(|head_oid| head_oid.to_string() == *expected_commit)
                        .unwrap_or(false);
                    if !matches {
                        if offline {
                            return Err(not_fetched_offline(pkg));
                        }
                        // A stale checkout cmod cloned is removed, so the
                        // locked commit is cloned into a clean directory.
                        // Anything else there is the user's: never deleted.
                        if cmod_resolver::git::cmod_checkout(deps_dir, &d).is_none() {
                            return Err(CmodError::GitError {
                                reason: format!(
                                    "{} in {} is not at the commit cmod.lock locks ({}), and \
                                     cmod did not clone it, so it is left alone: delete it \
                                     (or run `cmod clean`) and build again",
                                    pkg.name,
                                    d.display(),
                                    &expected_commit[..12.min(expected_commit.len())]
                                ),
                            });
                        }
                        std::fs::remove_dir_all(&d)?;
                    } else {
                        return Ok(Some(d));
                    }
                } else {
                    return Ok(Some(d));
                }
            } else {
                verify_vendored(pkg, &d)?;
                return Ok(Some(d));
            }
        }
    }

    // Extract repo URL and commit from lockfile
    let repo_url = match &pkg.repo {
        Some(url) => url.clone(),
        None => return Ok(None),
    };

    // Skip path dependencies — they must already exist on disk
    if repo_url.starts_with("path:") {
        return Ok(None);
    }

    let commit_hex = match &pkg.commit {
        Some(c) => c.clone(),
        None => return Ok(None),
    };

    if offline {
        return Err(not_fetched_offline(pkg));
    }

    // Clone to build/deps/ using sanitized name
    let sanitized = sanitize_package_name_for_path(&pkg.name);
    let dest = deps_dir.join(&sanitized);

    shell.status(
        "Fetching",
        format!("{} ({})", pkg.name, &commit_hex[..8.min(commit_hex.len())]),
    );

    std::fs::create_dir_all(deps_dir)?;
    let repo = cmod_resolver::git::fetch_checkout(&repo_url, deps_dir, &dest)?;

    let oid =
        git2::Oid::from_str(&commit_hex).map_err(|e| cmod_core::error::CmodError::GitError {
            reason: format!("invalid commit hash '{}': {}", commit_hex, e),
        })?;

    cmod_resolver::git::checkout_commit(&repo, oid)?;

    if dest.join("cmod.toml").exists() {
        Ok(Some(dest))
    } else {
        Ok(None)
    }
}

/// The error for a git dependency an `--offline` build would have to fetch.
fn not_fetched_offline(pkg: &LockedPackage) -> CmodError {
    CmodError::GitError {
        reason: format!(
            "{} is not vendored or checked out at commit {}, and --offline does not fetch; run `cmod vendor` (or build once without --offline)",
            pkg.name,
            short_commit(pkg.commit.as_deref().unwrap_or_default())
        ),
    }
}

/// The manifests a build of `config` starts from, with their directories:
/// the package, or for a workspace the root and every member.
pub(crate) fn build_roots(config: &Config) -> Result<Vec<(Manifest, PathBuf)>, CmodError> {
    let mut roots = vec![(config.manifest.clone(), config.root.clone())];
    if config.manifest.is_workspace() {
        let ws = cmod_workspace::WorkspaceManager::load(&config.root)?;
        roots.extend(
            ws.members
                .into_iter()
                .filter(|m| m.path != config.root)
                .map(|m| (m.manifest, m.path)),
        );
    }
    Ok(roots)
}

/// What one walk of a build's dependency graph found (see
/// [`DependencyWalk::new`]).
#[derive(Debug, Default)]
struct DependencyWalk {
    /// The dependency names the walk reached: those the build uses.
    active: BTreeSet<String>,
    /// Names a manifest the walk read declares only in `[target.*]` blocks
    /// that do not match.
    seeds: BTreeSet<String>,
    /// The `[build-dependencies]` of every manifest the walk read: host
    /// tools (ADR 0006), which the walk does not follow.
    tools: BTreeSet<String>,
    /// Every manifest the walk read, the roots' included, by canonical
    /// directory: the [`FeaturePlan`] reads them from here.
    manifests: HashMap<PathBuf, Manifest>,
    /// The directory of each path dependency a fetched package declares
    /// (in its checkout), `None` when it has no `cmod.toml` there: the
    /// build builds it like a git dependency, as nothing else does, and
    /// looks for it nowhere else. The roots' own path dependencies are
    /// built with them.
    fetched_paths: HashMap<String, Option<PathBuf>>,
}

/// A dependency the walk has yet to visit.
struct Queued {
    name: String,
    /// The directory of a path dependency.
    path_dir: Option<PathBuf>,
    /// The checkout of the fetched package the path dependency is in.
    checkout: Option<PathBuf>,
}

impl DependencyWalk {
    /// Walk the dependencies a build in `ctx` uses.
    ///
    /// `cmod.lock` covers every target (the resolver locks `[dependencies]`
    /// and every target block), so the build picks its own packages.
    /// Starting from `roots` (each manifest with its directory), it follows
    /// the dependencies each manifest has in `ctx`
    /// ([`Manifest::dependencies_for`]), reading the manifest of each
    /// package it reaches: a path dependency from its directory, a git one
    /// from `checkout` (which may fetch it). `checkout` is only ever asked
    /// about a package the walk reached, so a package only another target
    /// uses is never fetched. A package whose manifest cannot be read keeps
    /// every dependency the lockfile lists for it.
    ///
    /// A path dependency is in its declarer's directory; one a fetched
    /// package declares must stay inside its checkout, as the resolver
    /// requires ([`cmod_resolver::resolver::path_dependency_dir`]).
    fn new(
        roots: &[(Manifest, PathBuf)],
        lockfile: Option<&Lockfile>,
        ctx: &CfgContext,
        mut checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
    ) -> Result<Self, CmodError> {
        let mut walk = DependencyWalk::default();
        let mut queue: Vec<Queued> = Vec::new();

        // Queue what `manifest`, in `dir` (in the fetched checkout
        // `fetched`, if any), uses.
        let follow = |manifest: &Manifest,
                      dir: &Path,
                      fetched: Option<&Path>,
                      queue: &mut Vec<Queued>,
                      seeds: &mut BTreeSet<String>,
                      tools: &mut BTreeSet<String>|
         -> Result<(), CmodError> {
            let used = manifest.dependencies_for(ctx);
            // `[dev-dependencies]` are locked for the package's tests
            // (#256) and built only for them: left out like another
            // target's
            let declared = manifest
                .all_dependencies()
                .into_keys()
                .chain(manifest.dev_dependencies.keys().cloned());
            for name in declared.collect::<Vec<_>>().iter() {
                if !used.contains_key(name) {
                    seeds.insert(name.clone());
                }
            }
            // A build-dependency is a host tool (ADR 0006), never built for
            // the target: not followed, and left out unless the target uses
            // it too (see `DependencyWalk::inactive`).
            tools.extend(manifest.build_dependencies.keys().cloned());
            // Reversed so the walk pops them in key order.
            for (name, dep) in used.into_iter().rev() {
                let path_dir = match dep.path() {
                    Some(path) => Some(cmod_resolver::resolver::path_dependency_dir(
                        fetched, dir, &name, path,
                    )?),
                    None => None,
                };
                queue.push(Queued {
                    name,
                    checkout: path_dir.as_ref().and(fetched.map(Path::to_path_buf)),
                    path_dir,
                });
            }
            Ok(())
        };

        for (manifest, dir) in roots {
            follow(
                manifest,
                dir,
                None,
                &mut queue,
                &mut walk.seeds,
                &mut walk.tools,
            )?;
            walk.manifests.insert(canonical(dir), manifest.clone());
        }

        while let Some(Queued {
            name,
            path_dir,
            checkout: path_checkout,
        }) = queue.pop()
        {
            if !walk.active.insert(name.clone()) {
                continue;
            }
            let pkg = lockfile.and_then(|lock| lock.find_package(&name));
            // The directory, and the fetched checkout it is in.
            let (dir, fetched) = match (path_dir, pkg) {
                (Some(dir), _) => {
                    if path_checkout.is_some() {
                        let built = dir.join("cmod.toml").is_file().then(|| dir.clone());
                        walk.fetched_paths.insert(name.clone(), built);
                    }
                    (Some(dir), path_checkout)
                }
                (None, Some(pkg)) if is_fetched(pkg) => {
                    let dir = checkout(pkg)?;
                    (dir.clone(), dir)
                }
                (None, _) => (None, None),
            };
            match dir.filter(|d| d.join("cmod.toml").is_file()) {
                Some(dir) => {
                    let key = canonical(&dir);
                    let manifest = match walk.manifests.get(&key) {
                        Some(manifest) => manifest.clone(),
                        None => Manifest::load(&dir.join("cmod.toml"))?,
                    };
                    follow(
                        &manifest,
                        &dir,
                        fetched.as_deref(),
                        &mut queue,
                        &mut walk.seeds,
                        &mut walk.tools,
                    )?;
                    walk.manifests.insert(key, manifest);
                }
                // Without its manifest, every locked dependency counts.
                None => {
                    if let Some(pkg) = pkg {
                        for dep in pkg.deps.iter().rev() {
                            queue.push(Queued {
                                name: dep.clone(),
                                path_dir: None,
                                checkout: None,
                            });
                        }
                    }
                }
            }
        }
        Ok(walk)
    }

    /// The packages of `lockfile` the build leaves out: those reachable,
    /// through the lockfile's `deps`, from a dependency of a non-matching
    /// block, and not reached by the walk. Nothing is read or fetched, so
    /// this holds for any lockfile the build meets (a path dependency's own
    /// too), not only the one the walk followed.
    ///
    /// Every other locked package stays, including any the walk never
    /// sees, so a manifest without target dependencies builds exactly what
    /// it did before.
    fn inactive(&self, lockfile: &Lockfile) -> BTreeSet<String> {
        let mut inactive = BTreeSet::new();
        let mut todo: Vec<String> = self.seeds.iter().cloned().collect();
        while let Some(name) = todo.pop() {
            let Some(pkg) = lockfile.find_package(&name) else {
                continue;
            };
            if self.active.contains(&name) || !inactive.insert(name) {
                continue;
            }
            todo.extend(pkg.deps.iter().cloned());
        }
        inactive.extend(self.host_only(lockfile, &inactive));
        inactive
    }

    /// The packages of `lockfile` only host tools need (ADR 0006): those
    /// reachable, through `deps` and `build_deps`, from a build-dependency
    /// (of a manifest the walk read, or of a locked package), and not
    /// through `deps` alone from what the target builds: the packages the
    /// walk reached, and every other package that stays
    /// (`inactive` being those already left out). The target build never
    /// compiles or links them; a package used both ways stays.
    fn host_only(&self, lockfile: &Lockfile, inactive: &BTreeSet<String>) -> BTreeSet<String> {
        let tools = lockfile.packages.iter().flat_map(|p| p.build_deps.iter());
        let mut host = BTreeSet::new();
        let mut todo: Vec<&String> = self.tools.iter().chain(tools).collect();
        while let Some(name) = todo.pop() {
            let Some(pkg) = lockfile.find_package(name) else {
                continue;
            };
            if host.insert(name.clone()) {
                todo.extend(pkg.deps.iter().chain(&pkg.build_deps));
            }
        }
        if host.is_empty() {
            return host;
        }
        let mut target = BTreeSet::new();
        let mut todo: Vec<&String> = lockfile
            .packages
            .iter()
            .map(|p| &p.name)
            .filter(|name| {
                self.active.contains(*name) || !(host.contains(*name) || inactive.contains(*name))
            })
            .collect();
        while let Some(name) = todo.pop() {
            let Some(pkg) = lockfile.find_package(name) else {
                continue;
            };
            if target.insert(name.clone()) {
                todo.extend(&pkg.deps);
            }
        }
        host.retain(|name| !target.contains(name));
        host
    }
}

/// The locked packages a build in `ctx` leaves out: those it reaches only
/// through `[target.*.dependencies]` blocks that do not match (see
/// [`DependencyWalk::new`] and [`DependencyWalk::inactive`]).
#[cfg(test)]
fn inactive_lock_packages(
    roots: &[(Manifest, PathBuf)],
    lockfile: &Lockfile,
    ctx: &CfgContext,
    checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
) -> Result<BTreeSet<String>, CmodError> {
    Ok(DependencyWalk::new(roots, Some(lockfile), ctx, checkout)?.inactive(lockfile))
}

/// The packages a build uses, worked out once per build by one walk of its
/// dependency graph ([`BuildPackages::new`]), and the directories that
/// walk found for them.
///
/// Every command that builds or describes a build (`cmod build`, `test`,
/// `run`, `plan`, `compile-commands`) picks its packages here, and the
/// build's [`FeaturePlan`] is worked out over the same packages, from the
/// manifests the walk read.
#[derive(Debug, Default)]
pub struct BuildPackages {
    /// The directory of the package the walk started from.
    root: PathBuf,
    walk: DependencyWalk,
    /// What `checkout` returned, for each package it was asked about.
    checkouts: HashMap<String, Option<PathBuf>>,
}

impl BuildPackages {
    /// Walk the dependencies of a build of `config` in `cfg` (only its
    /// triple matters: dependency blocks may only use platform keys): the
    /// package, or the workspace root and every member, and what they use,
    /// through `lockfile` for git dependencies.
    ///
    /// `checkout` finds (or fetches) a git package's directory, for its
    /// manifest: only packages the build uses reach it, each at most once,
    /// and [`BuildPackages::checkout`] gives back what it found.
    pub fn new(
        config: &Config,
        cfg: &CfgContext,
        lockfile: Option<&Lockfile>,
        mut checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
    ) -> Result<Self, CmodError> {
        let mut checkouts = HashMap::new();
        let walk = DependencyWalk::new(&build_roots(config)?, lockfile, cfg, |pkg| {
            let dir = checkout(pkg)?;
            checkouts.insert(pkg.name.clone(), dir.clone());
            Ok(dir)
        })?;
        // A fetched package's path dependencies are built where the walk
        // found them, in its checkout, or not at all.
        for (name, dir) in &walk.fetched_paths {
            checkouts.entry(name.clone()).or_insert_with(|| dir.clone());
        }
        Ok(BuildPackages {
            root: config.root.clone(),
            walk,
            checkouts,
        })
    }

    /// The packages a walk from `roots` reaches, with what this walk found
    /// on disk: a workspace member's share of the workspace's (#278). It
    /// fetches nothing; a package this walk did not find stays unfound.
    pub fn walk_from(
        &self,
        roots: &[(Manifest, PathBuf)],
        lockfile: Option<&Lockfile>,
        cfg: &CfgContext,
    ) -> Result<Self, CmodError> {
        let walk = DependencyWalk::new(roots, lockfile, cfg, |pkg| {
            Ok(self.checkouts.get(&pkg.name).cloned().flatten())
        })?;
        Ok(BuildPackages {
            root: self.root.clone(),
            walk,
            checkouts: self.checkouts.clone(),
        })
    }

    /// The packages of `lockfile` the build uses, dependencies first: those
    /// the walk reached, but not those only another target needs
    /// ([`DependencyWalk::inactive`]). A package no manifest it read
    /// declares is left out: in a workspace member, whose lockfile is the
    /// workspace's (#271), another member's dependencies and
    /// dev-dependencies (#256). `lockfile` is the build's, or a path
    /// dependency's own, which is filtered by the same walk.
    pub fn packages<'a>(&self, lockfile: &'a Lockfile) -> Vec<&'a LockedPackage> {
        let inactive = self.walk.inactive(lockfile);
        topo_sort_packages(&lockfile.packages)
            .into_iter()
            .filter(|pkg| self.walk.active.contains(&pkg.name) && !inactive.contains(&pkg.name))
            .collect()
    }

    /// Every package the walk read the manifest of, with its directory: the
    /// roots, and the path and git packages the build uses.
    pub fn read_packages(&self) -> impl Iterator<Item = (&Path, &Manifest)> {
        self.walk
            .manifests
            .iter()
            .map(|(dir, m)| (dir.as_path(), m))
    }

    /// The directory of `pkg`, a package of `config`'s lockfile: the one
    /// the walk found when `config` is the package the walk started from,
    /// so it is not looked for (and a vendored copy not verified) twice,
    /// or else `find`'s (a path dependency looks in its own `build/deps/`).
    pub fn checkout(
        &self,
        config: &Config,
        pkg: &LockedPackage,
        find: impl FnOnce() -> Result<Option<PathBuf>, CmodError>,
    ) -> Result<Option<PathBuf>, CmodError> {
        match self.checkouts.get(&pkg.name) {
            Some(dir) if config.root == self.root => Ok(dir.clone()),
            _ => find(),
        }
    }

    /// The packages a command that reads a build without running it
    /// (`cmod graph`, `emit-cmake`) sees in `cfg`: the walk reads git
    /// dependencies where they already are in `vendor/` or `build/deps/`,
    /// and fetches nothing.
    pub fn on_disk(
        config: &Config,
        cfg: &CfgContext,
        lockfile: Option<&Lockfile>,
    ) -> Result<Self, CmodError> {
        let vendor_dir = config.vendor_dir();
        let deps_dir = config.deps_dir();
        BuildPackages::new(config, cfg, lockfile, |pkg| {
            Ok(find_dep_on_disk(&vendor_dir, &deps_dir, &pkg.name))
        })
    }

    /// Ask `checkout` for the directories of `pkgs` the walk did not ask
    /// about: the fetched packages a build runs at build time that the
    /// target does not use (ADR 0006), so that their manifests are read and
    /// [`BuildPackages::checkout_of`] (and the feature plan) find them.
    pub(crate) fn add_checkouts(
        &mut self,
        pkgs: Vec<&LockedPackage>,
        mut checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
    ) -> Result<(), CmodError> {
        for pkg in pkgs {
            if self.checkouts.contains_key(&pkg.name) {
                continue;
            }
            let dir = checkout(pkg)?;
            self.checkouts.insert(pkg.name.clone(), dir);
        }
        Ok(())
    }

    /// Whether any manifest the walk read, or any package of `lockfile`,
    /// has build-dependencies (ADR 0006): without one, nothing in the
    /// build runs code at build time.
    pub(crate) fn has_build_dependencies(&self, lockfile: Option<&Lockfile>) -> bool {
        !self.walk.tools.is_empty()
            || lockfile.is_some_and(|l| l.packages.iter().any(|p| !p.build_deps.is_empty()))
    }

    /// The directory the walk found for the locked package `name`, if it
    /// asked for one and got one.
    pub(crate) fn checkout_of(&self, name: &str) -> Option<&Path> {
        self.checkouts.get(name)?.as_deref()
    }

    /// The manifest in `dir`, as the walk read it, or read now when the
    /// walk did not (a path dependency); `None` when there is none.
    pub(crate) fn manifest(&self, dir: &Path) -> Result<Option<Manifest>, CmodError> {
        if let Some(manifest) = self.walk.manifests.get(&canonical(dir)) {
            return Ok(Some(manifest.clone()));
        }
        let path = dir.join("cmod.toml");
        if path.is_file() {
            Manifest::load(&path).map(Some)
        } else {
            Ok(None)
        }
    }
}

/// Topologically sort lockfile packages so dependencies are built before dependents.
///
/// Uses a DFS-based topological sort on the `deps` field of each package.
pub fn topo_sort_packages(packages: &[LockedPackage]) -> Vec<&LockedPackage> {
    let name_to_idx: HashMap<&str, usize> = packages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.as_str(), i))
        .collect();

    let mut visited = vec![false; packages.len()];
    let mut order: Vec<&LockedPackage> = Vec::new();

    fn visit<'a>(
        idx: usize,
        packages: &'a [LockedPackage],
        name_to_idx: &HashMap<&str, usize>,
        visited: &mut Vec<bool>,
        order: &mut Vec<&'a LockedPackage>,
    ) {
        if visited[idx] {
            return;
        }
        visited[idx] = true;

        // Visit dependencies first
        for dep_name in &packages[idx].deps {
            if let Some(&dep_idx) = name_to_idx.get(dep_name.as_str()) {
                visit(dep_idx, packages, name_to_idx, visited, order);
            }
        }

        order.push(&packages[idx]);
    }

    for i in 0..packages.len() {
        visit(i, packages, &name_to_idx, &mut visited, &mut order);
    }

    order
}

/// The generated include directory of the package in `dir` for a build in
/// `profile` ([`cmod_core::manifest::generated_include_dir`]), or `None`
/// when `manifest` has no `[[generate]]` entries: a package without them
/// keeps its include path, and so its build flags, as they were.
pub fn generated_include(dir: &Path, manifest: &Manifest, profile: Profile) -> Option<PathBuf> {
    manifest
        .has_generate()
        .then(|| cmod_core::manifest::generated_include_dir(dir, profile))
}

/// The include directories the package of `config` offers its consumers,
/// `build` being its `[build]` folded for the build: its generated include
/// directory first ([`Config::generated_include_dir`], when it has
/// `[[generate]]` entries), then [`detect_include_dirs`]. The generated one
/// is listed whether or not it exists yet, so a consumer's flags do not
/// change once it does.
pub fn exported_include_dirs(config: &Config, build: &Build) -> Vec<PathBuf> {
    config
        .manifest
        .has_generate()
        .then(|| config.generated_include_dir())
        .into_iter()
        .chain(detect_include_dirs(&config.root, build))
        .collect()
}

/// Auto-detect conventional include directories for a dependency.
///
/// Checks for `include/`, `inc/`, and the `include_dirs` of `build`, the
/// dependency's `[build]` folded for the build (see [`PackageCfg`]): a
/// matching block's include directories reach its consumers too.
/// Returns absolute paths.
pub fn detect_include_dirs(dep_dir: &Path, build: &Build) -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    // Check for conventional include/ directory
    let include_dir = dep_dir.join("include");
    if include_dir.is_dir() {
        dirs.push(include_dir);
    }

    // Check for inc/ directory (less common convention)
    let inc_dir = dep_dir.join("inc");
    if inc_dir.is_dir() {
        dirs.push(inc_dir);
    }

    // Add declared include_dirs from the dep's folded [build] section
    for dir in &build.include_dirs {
        let abs = dep_dir.join(dir);
        if abs.is_dir() && !dirs.contains(&abs) {
            dirs.push(abs);
        }
    }

    dirs
}

/// Collect already-built artifacts (PCMs, objects, include dirs) from path dependencies.
///
/// Walks the build's dependencies with `path = "..."` (`[dependencies]` and
/// the `[target.*.dependencies]` blocks that match `root`'s context), and
/// theirs, transitively, loads their config, and collects BMIs, static
/// archives, and include dirs: a package's before its own dependencies',
/// each package once.
/// Dependencies are built with the root's compiler, so `bmi_ext` is the root
/// backend's extension. Each dependency's `[target.*.build]` blocks are
/// evaluated as the build evaluates them: in its consumer's context with the
/// dependency's own features from the build's [`FeaturePlan`].
///
/// A dependency without a `cmod.toml` is skipped; one whose `cmod.toml` does
/// not load is an error, so its artifacts are never dropped silently.
///
/// `members` are the directories of a workspace's members, as
/// [`path_dep_dir`] gives them. A workspace build writes a member's BMIs and
/// objects under the workspace root, not under the member's own `build/`, so
/// for a path dependency that is one only the rest is collected: the caller
/// takes those from the workspace's build directory.
pub fn collect_path_dep_artifacts(
    config: &Config,
    root: &PackageCfg,
    bmi_ext: &str,
    members: &BTreeSet<PathBuf>,
) -> Result<DepArtifacts, CmodError> {
    let mut result = DepArtifacts::default();
    let mut seen = BTreeSet::new();
    // Every package builds with the root's compiler (ADR 0002)
    let compiler = super::build::manifest_compiler(config);
    collect_path_deps_of(
        config,
        &root.cfg,
        &PathDepWalk {
            root,
            bmi_ext,
            compiler: &compiler,
            members,
        },
        &mut seen,
        &mut result,
    )?;
    Ok(result)
}

/// What stays the same through [`collect_path_deps_of`]'s walk.
struct PathDepWalk<'a> {
    root: &'a PackageCfg,
    bmi_ext: &'a str,
    /// The root's compiler.
    compiler: &'a cmod_core::types::Compiler,
    /// See [`collect_path_dep_artifacts`].
    members: &'a BTreeSet<PathBuf>,
}

/// [`collect_path_dep_artifacts`] for the path dependencies of the package
/// `config`, evaluated in `cfg`, skipping the directories in `seen`.
fn collect_path_deps_of(
    config: &Config,
    cfg: &CfgContext,
    walk: &PathDepWalk<'_>,
    seen: &mut BTreeSet<PathBuf>,
    result: &mut DepArtifacts,
) -> Result<(), CmodError> {
    let PathDepWalk {
        root,
        bmi_ext,
        compiler,
        members,
    } = *walk;
    for (dep_name, dep) in &config.manifest.dependencies_for(cfg) {
        let dep_path = match dep.path() {
            Some(p) => path_dep_dir(&config.root, p),
            None => continue,
        };

        if !dep_path.join("cmod.toml").exists() || !seen.insert(dep_path.clone()) {
            continue;
        }

        let mut dep_config = Config::load_package(&dep_path)?;
        dep_config.profile = config.profile;
        // A host build's path dependencies are built for the host too, each
        // under its own `build/host/` (ADR 0006).
        dep_config.host = config.host.clone();
        dep_config.host_cxx = config.host_cxx.clone();
        dep_config.host_scan_deps = config.host_scan_deps.clone();
        let dep_cfg = dependency_cfg_context(
            cfg,
            &root.features,
            &config.manifest,
            dep_name,
            &dep_path,
            &dep_config.manifest,
        );
        let dep_build = dep_config.manifest.effective_build(&dep_cfg)?;

        // Include directories, generated headers' first, what it needs
        // linked (ADR 0007) and the defines and flags it passes on (ADR 0008)
        result.merge(&DepArtifacts {
            include_dirs: exported_include_dirs(&dep_config, &dep_build),
            link: link_libs(&dep_build),
            compile_flags: dep_build.public_compile_flags(compiler),
            ..Default::default()
        });
        if dep_config.manifest.has_generate() {
            result.generators.push(DepGenerator {
                root: dep_path.clone(),
                manifest: dep_config.manifest.clone(),
                cfg: dep_cfg.clone(),
                origin: cmod_build::generate::PackageOrigin::Local,
                gen_dir: dep_config.generated_include_dir(),
            });
        }

        // PCM files, and .a archives over individual .o files, unless a
        // workspace build put them elsewhere
        if !members.contains(&dep_path) {
            let dep_build_dir = dep_config.build_dir();
            let dep_sources =
                runner::discover_build_sources(&dep_config.root, &dep_build).unwrap_or_default();
            result.pcms.extend(collect_module_bmis(
                &dep_build_dir.join("pcm"),
                &dep_sources,
                bmi_ext,
            ));
            result.merge(&DepArtifacts {
                objs: linkable_artifacts(&dep_build_dir),
                ..Default::default()
            });
        }

        // Its own path dependencies, after it
        collect_path_deps_of(&dep_config, &dep_cfg, walk, seen, result)?;
    }

    Ok(())
}

/// Collect already-built artifacts (PCMs, objects, include dirs) for the
/// lockfile git dependencies the build uses (`root`'s [`BuildPackages`]),
/// without triggering a build or a fetch.
///
/// This is useful for commands like `compile-commands` and `test` that need to
/// reference dependency artifacts without building them.
///
/// `bmi_ext` is the root backend's BMI extension, and each dependency's
/// blocks are evaluated in `root`'s context with its own features, as for
/// [`collect_path_dep_artifacts`]. As there, a dependency whose `cmod.toml`
/// does not load is an error. A dependency is read only at its locked
/// commit ([`locked_checkout_on_disk`]): its steps may run.
pub fn collect_dep_artifacts(
    config: &Config,
    root: &PackageCfg,
    lockfile: &Lockfile,
    bmi_ext: &str,
) -> Result<DepArtifacts, CmodError> {
    let mut result = DepArtifacts::default();

    let vendor_dir = config.vendor_dir();
    let deps_dir = config.deps_dir();
    for pkg in root.packages.packages(lockfile) {
        if pkg.source.as_deref() != Some("git") {
            continue;
        }

        let find = || Ok(locked_checkout_on_disk(pkg, &vendor_dir, &deps_dir));
        let dep_dir = match root.packages.checkout(config, pkg, find)? {
            Some(d) if d.join("cmod.toml").exists() => d,
            _ => continue,
        };

        // Load dep config to determine build dir and include dirs
        let mut dep_config = Config::load_package(&dep_dir)?;
        dep_config.profile = config.profile;
        let dep_cfg = dependency_cfg_context(
            &root.cfg,
            &root.features,
            &config.manifest,
            &pkg.name,
            &dep_dir,
            &dep_config.manifest,
        );
        let dep_build = dep_config.manifest.effective_build(&dep_cfg)?;

        // Collect include directories, generated headers' first, and what
        // it needs linked (ADR 0007)
        result
            .include_dirs
            .extend(exported_include_dirs(&dep_config, &dep_build));
        result.link.merge(&link_libs(&dep_build));
        // And the defines and flags it passes on (ADR 0008), for the root's
        // compiler (ADR 0002)
        add_flags(&mut result.compile_flags, &public_flags(config, &dep_build));
        if dep_config.manifest.has_generate() {
            result.generators.push(DepGenerator {
                root: dep_dir.clone(),
                manifest: dep_config.manifest.clone(),
                cfg: dep_cfg.clone(),
                origin: cmod_build::generate::PackageOrigin::Fetched,
                gen_dir: dep_config.generated_include_dir(),
            });
        }

        // Collect PCM files from the dep's build directory
        let dep_build_dir = dep_config.build_dir();
        let dep_sources =
            runner::discover_build_sources(&dep_config.root, &dep_build).unwrap_or_default();
        result.pcms.extend(collect_module_bmis(
            &dep_build_dir.join("pcm"),
            &dep_sources,
            bmi_ext,
        ));

        // Collect linkable artifacts: prefer .a archives over individual .o files
        result.objs.extend(linkable_artifacts(&dep_build_dir));
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // --- assembly (ADR 0005) ---

    /// A package `asmpkg` whose `src/` holds `files` (paths relative to it),
    /// with `tables` after `[package]`.
    fn asm_package(files: &[&str], tables: &str) -> (TempDir, Manifest) {
        let tmp = TempDir::new().unwrap();
        for file in files {
            let path = tmp.path().join("src").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        let text = format!("[package]\nname = \"asmpkg\"\nversion = \"0.1.0\"\n\n{tables}");
        std::fs::write(tmp.path().join("cmod.toml"), &text).unwrap();
        (tmp, Manifest::from_str(&text).unwrap())
    }

    fn assemble(
        tmp: &TempDir,
        manifest: &Manifest,
        triple: &str,
        compiler: cmod_core::types::Compiler,
    ) -> Result<Vec<String>, String> {
        let ctx = CfgContext::new(
            triple,
            Profile::Debug,
            compiler.clone(),
            Vec::<String>::new(),
        );
        let build = manifest.effective_build(&ctx).unwrap();
        package_assembly(tmp.path(), manifest, &build, &compiler)
            .map(|files| {
                files
                    .iter()
                    .map(|f| {
                        f.strip_prefix(tmp.path())
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/")
                    })
                    .collect()
            })
            .map_err(|e| e.to_string())
    }

    /// Patterns match relative paths and file names, `exclude` removes,
    /// and only the listed files are assembled.
    #[test]
    fn test_package_assembly_lists_what_patterns_name() {
        use cmod_core::types::Compiler::Clang;
        let (tmp, manifest) = asm_package(
            &["a.S", "x86/b.S", "x86/skip.S", "stray.s", "main.c"],
            "[build]\nassembly = [\"a.S\", \"x86/*.S\"]\nexclude = [\"skip.S\"]\n",
        );
        assert_eq!(
            assemble(&tmp, &manifest, LINUX, Clang).unwrap(),
            ["src/a.S", "src/x86/b.S"]
        );
        // `stray.s` is listed by no pattern: named as unlisted, not built.
        let unlisted: Vec<String> = unlisted_assembly(tmp.path(), &manifest)
            .unwrap()
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(unlisted, ["stray.s"]);
    }

    /// Acceptance 9: each error names the package, the manifest and the
    /// pattern or file.
    #[test]
    fn test_package_assembly_errors() {
        use cmod_core::types::Compiler::{Clang, Msvc};
        // A pattern in a block that does not apply still has to match.
        let (tmp, manifest) = asm_package(
            &["f_unix.S"],
            "[target.'cfg(unix)'.build]\nassembly = [\"f_unix.S\"]\n\n\
             [target.'cfg(windows)'.build]\nassembly = [\"f_windwos.asm\"]\n",
        );
        let err = assemble(&tmp, &manifest, LINUX, Clang).unwrap_err();
        for part in [
            "package `asmpkg`",
            "cmod.toml",
            "`f_windwos.asm`",
            "[target.'cfg(windows)'.build]",
            "matches no file",
        ] {
            assert!(err.contains(part), "{part}: {err}");
        }

        // A listed file that is not assembly.
        let (tmp, manifest) = asm_package(&["f.c"], "[build]\nassembly = [\"f.*\"]\n");
        let err = assemble(&tmp, &manifest, LINUX, Clang).unwrap_err();
        assert!(
            err.contains("asmpkg") && err.contains("src/f.c") && err.contains("not an assembly"),
            "{err}"
        );

        // MASM under Clang, and `.S` under MSVC, with the predicates to use.
        let (tmp, manifest) = asm_package(
            &["f.asm", "g.S"],
            "[build]\nassembly = [\"f.asm\", \"g.S\"]\n",
        );
        let err = assemble(&tmp, &manifest, LINUX, Clang).unwrap_err();
        assert!(err.contains("asmpkg") && err.contains("src/f.asm"), "{err}");
        assert!(!err.contains("src/g.S"), "{err}");
        assert!(err.contains("cfg(compiler = \"msvc\")"), "{err}");
        let err = assemble(&tmp, &manifest, "x86_64-pc-windows-msvc", Msvc).unwrap_err();
        assert!(
            err.contains("src/g.S") && !err.contains("src/f.asm"),
            "{err}"
        );
        assert!(err.contains("cfg(not(compiler = \"msvc\"))"), "{err}");
    }

    /// A file `exclude` removes from the package is not named as unlisted:
    /// it was left out on purpose (another package builds it).
    #[test]
    fn test_excluded_assembly_is_not_unlisted() {
        let (tmp, manifest) = asm_package(
            &["a.S", "sub/x86.S", "sub/x86.asm"],
            "[build]\nassembly = [\"a.S\"]\nexclude = [\"sub/*\"]\n",
        );
        assert!(unlisted_assembly(tmp.path(), &manifest).unwrap().is_empty());
    }

    /// A file only a non-matching block lists is neither built nor named as
    /// unlisted.
    #[test]
    fn test_assembly_listed_for_another_platform_is_not_unlisted() {
        use cmod_core::types::Compiler::Clang;
        let (tmp, manifest) = asm_package(
            &["f_unix.S", "f_win.asm"],
            "[target.'cfg(unix)'.build]\nassembly = [\"f_unix.S\"]\n\n\
             [target.'cfg(windows)'.build]\nassembly = [\"f_win.asm\"]\n",
        );
        assert_eq!(
            assemble(&tmp, &manifest, LINUX, Clang).unwrap(),
            ["src/f_unix.S"]
        );
        assert!(unlisted_assembly(tmp.path(), &manifest).unwrap().is_empty());
    }

    fn git_package(commit: &str) -> LockedPackage {
        serde_json::from_value(serde_json::json!({
            "name": "github.com/acme/dep",
            "version": "1.0.0",
            "source": "git",
            "commit": commit,
        }))
        .unwrap()
    }

    /// A checkout of `github.com/acme/dep` in `deps_dir` with one commit.
    fn checkout(deps_dir: &Path) -> (PathBuf, String) {
        let dir = deps_dir.join("github.com_acme_dep");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cmod.toml"), "[package]\nname = \"dep\"\n").unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("cmod.toml")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        let commit = repo
            .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
        (dir, commit.to_string())
    }

    #[test]
    fn locked_checkout_on_disk_finds_the_locked_commit() {
        let tmp = TempDir::new().unwrap();
        let deps = tmp.path().join("deps");
        let (dir, commit) = checkout(&deps);
        assert_eq!(
            locked_checkout_on_disk(&git_package(&commit), &tmp.path().join("vendor"), &deps),
            Some(dir)
        );
    }

    /// A dry run must neither fetch a missing checkout nor delete a stale
    /// one, which `ensure_dep_on_disk` does.
    #[test]
    fn locked_checkout_on_disk_reports_missing_and_stale_without_touching_them() {
        let tmp = TempDir::new().unwrap();
        let deps = tmp.path().join("deps");
        let vendor = tmp.path().join("vendor");
        let pkg = git_package("0000000000000000000000000000000000000000");
        assert_eq!(locked_checkout_on_disk(&pkg, &vendor, &deps), None);
        assert!(!deps.exists());

        let (dir, _) = checkout(&deps);
        assert_eq!(locked_checkout_on_disk(&pkg, &vendor, &deps), None);
        assert!(dir.join("cmod.toml").exists(), "stale checkout was removed");
    }

    /// A vendored copy of `github.com/acme/dep` at `commit`, as `cmod
    /// vendor` writes it.
    fn vendored(vendor: &Path, commit: &str) -> PathBuf {
        let dir = vendor.join("github.com_acme_dep");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("cmod.toml"), "[package]\nname = \"dep\"\n").unwrap();
        std::fs::write(dir.join("src/lib.cppm"), "export module dep;\n").unwrap();
        let files = ["cmod.toml", "src/lib.cppm"]
            .iter()
            .map(|rel| {
                let bytes = std::fs::read(dir.join(rel)).unwrap();
                (rel.to_string(), sha256_hex(&bytes))
            })
            .collect();
        let checksum = VendorChecksum {
            commit: commit.to_string(),
            files,
        };
        std::fs::write(
            dir.join(VENDOR_CHECKSUM_FILE),
            serde_json::to_string(&checksum).unwrap(),
        )
        .unwrap();
        dir
    }

    const COMMIT: &str = "1111111111111111111111111111111111111111";

    #[test]
    fn find_dep_on_disk_finds_what_cmod_vendor_writes() {
        let tmp = TempDir::new().unwrap();
        let vendor = tmp.path().join("vendor");
        let deps = tmp.path().join("deps");
        let name = "github.com/acme/dep";
        assert_eq!(find_dep_on_disk(&vendor, &deps, name), None);

        let (checkout_dir, _) = checkout(&deps);
        assert_eq!(find_dep_on_disk(&vendor, &deps, name), Some(checkout_dir));

        // Laid out by hand, then as `cmod vendor` writes it: vendor/ wins.
        let by_hand = vendor.join("github.com/acme/dep");
        std::fs::create_dir_all(&by_hand).unwrap();
        assert_eq!(find_dep_on_disk(&vendor, &deps, name), Some(by_hand));
        let dir = vendored(&vendor, COMMIT);
        assert_eq!(find_dep_on_disk(&vendor, &deps, name), Some(dir));
    }

    #[test]
    fn verify_vendored_checks_the_commit_and_every_file() {
        let tmp = TempDir::new().unwrap();
        let dir = vendored(tmp.path(), COMMIT);
        assert!(verify_vendored(&git_package(COMMIT), &dir).is_ok());
        // A package without a locked commit is taken as it is.
        let mut unlocked = git_package(COMMIT);
        unlocked.commit = None;
        assert!(verify_vendored(&unlocked, &dir).is_ok());

        // Locked at another commit: stale.
        let other = "2222222222222222222222222222222222222222";
        let err = verify_vendored(&git_package(other), &dir).unwrap_err();
        assert!(
            err.to_string()
                .contains("is commit 11111111, but cmod.lock locks 22222222"),
            "{}",
            err
        );

        // Build outputs beside the files are fine; a changed or deleted file is not.
        std::fs::create_dir_all(dir.join("build/debug")).unwrap();
        std::fs::write(dir.join("build/debug/libdep.a"), "x").unwrap();
        assert!(verify_vendored(&git_package(COMMIT), &dir).is_ok());
        std::fs::write(dir.join("src/lib.cppm"), "export module evil;\n").unwrap();
        std::fs::remove_file(dir.join("cmod.toml")).unwrap();
        let err = verify_vendored(&git_package(COMMIT), &dir).unwrap_err();
        assert!(
            matches!(err, CmodError::SecurityViolation { .. }),
            "{:?}",
            err
        );
        assert!(
            err.to_string()
                .contains("cmod.toml, src/lib.cppm changed or missing"),
            "{}",
            err
        );
    }

    /// A vendored git checkout (as older `cmod vendor` left them) must be
    /// at the locked commit.
    #[test]
    fn verify_vendored_checks_the_head_of_a_vendored_checkout() {
        let tmp = TempDir::new().unwrap();
        let (dir, commit) = checkout(&tmp.path().join("vendor"));
        assert!(verify_vendored(&git_package(&commit), &dir).is_ok());
        assert!(verify_vendored(&git_package(COMMIT), &dir).is_err());
    }

    #[test]
    fn modified_tracked_files_ignores_untracked_files() {
        let tmp = TempDir::new().unwrap();
        let (dir, _) = checkout(tmp.path());
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("build/out.o"), "x").unwrap();
        assert!(modified_tracked_files(&dir).unwrap().is_empty());
        std::fs::write(dir.join("cmod.toml"), "changed").unwrap();
        assert_eq!(modified_tracked_files(&dir).unwrap(), vec!["cmod.toml"]);
    }

    /// Offline, a missing or stale checkout is an error: nothing is fetched,
    /// and the stale checkout is left where it is.
    #[test]
    fn ensure_dep_on_disk_offline_never_fetches_or_removes() {
        let tmp = TempDir::new().unwrap();
        let deps = tmp.path().join("deps");
        let vendor = tmp.path().join("vendor");
        let shell = cmod_core::shell::Shell::from_write(
            Box::new(std::io::sink()),
            cmod_core::shell::Verbosity::Quiet,
        );
        let mut pkg = git_package(COMMIT);
        pkg.repo = Some("https://github.com/acme/dep".to_string());

        let err = ensure_dep_on_disk(&pkg, &vendor, &deps, true, &shell).unwrap_err();
        assert!(
            err.to_string().contains("--offline does not fetch"),
            "{}",
            err
        );
        assert!(!deps.exists());

        let (dir, _) = checkout(&deps);
        assert!(ensure_dep_on_disk(&pkg, &vendor, &deps, true, &shell).is_err());
        assert!(dir.join("cmod.toml").exists(), "stale checkout was removed");

        // Vendored at the locked commit, it is used, offline or not.
        let vendored_dir = vendored(&vendor, COMMIT);
        assert_eq!(
            ensure_dep_on_disk(&pkg, &vendor, &deps, true, &shell).unwrap(),
            Some(vendored_dir)
        );
    }

    /// A stale checkout that cmod did not clone (the user's own repository,
    /// or one an older cmod left unmarked) is never deleted: the build
    /// stops and asks for it to be removed.
    #[test]
    fn ensure_dep_on_disk_never_deletes_a_repository_cmod_did_not_clone() {
        let tmp = TempDir::new().unwrap();
        let deps = tmp.path().join("deps");
        let vendor = tmp.path().join("vendor");
        let shell = cmod_core::shell::Shell::from_write(
            Box::new(std::io::sink()),
            cmod_core::shell::Verbosity::Quiet,
        );
        let mut pkg = git_package(COMMIT);
        pkg.repo = Some("https://github.com/acme/dep".to_string());
        let (dir, _) = checkout(&deps);
        std::fs::write(dir.join("notes.txt"), "mine\n").unwrap();

        let err = ensure_dep_on_disk(&pkg, &vendor, &deps, false, &shell)
            .unwrap_err()
            .to_string();
        assert!(err.contains("cmod did not clone it"), "{err}");
        assert!(err.contains("cmod clean"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "mine\n"
        );
    }

    /// The root package in the default context, with an empty feature plan
    /// (dependencies get what the root's declarations ask for).
    fn default_pkg(config: &Config) -> PackageCfg {
        let cfg = config.manifest.default_cfg_context();
        let packages: Arc<BuildPackages> = Default::default();
        PackageCfg {
            host: Arc::new(
                super::super::host::HostBuilds::new(config, &cfg, packages.clone(), None).unwrap(),
            ),
            cfg,
            build: config.default_build().unwrap(),
            packages,
            features: Default::default(),
            path_deps: Default::default(),
            std: Arc::new(super::super::std_module::StdModuleBuilds::for_root(
                config,
                &config.default_build().unwrap(),
            )),
            relink: None,
        }
    }

    /// A root package with a path dependency `dep` whose build left one BMI,
    /// `build/debug/pcm/dep_core.<ext>`, for module `dep.core`.
    fn root_with_built_path_dep(ext: &str) -> (TempDir, Config) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("app");
        let dep = tmp.path().join("dep");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(dep.join("src")).unwrap();
        std::fs::create_dir_all(dep.join("build/debug/pcm")).unwrap();
        std::fs::write(
            root.join("cmod.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"gcc\"\n\n\
             [dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(
            dep.join("cmod.toml"),
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(dep.join("src/core.cppm"), "export module dep.core;\n").unwrap();
        std::fs::write(dep.join(format!("build/debug/pcm/dep_core.{}", ext)), "").unwrap();
        let config = Config::load(&root).unwrap();
        (tmp, config)
    }

    #[test]
    fn path_dep_bmis_use_the_backend_extension() {
        let (tmp, config) = root_with_built_path_dep("gcm");
        let artifacts =
            collect_path_dep_artifacts(&config, &default_pkg(&config), "gcm", &BTreeSet::new())
                .unwrap();
        assert_eq!(
            artifacts.pcms.get("dep.core"),
            Some(&path_dep_dir(tmp.path(), Path::new("dep")).join("build/debug/pcm/dep_core.gcm")),
        );
    }

    #[test]
    fn path_dep_bmis_ignore_other_extensions() {
        let (_tmp, config) = root_with_built_path_dep("pcm");
        let artifacts =
            collect_path_dep_artifacts(&config, &default_pkg(&config), "gcm", &BTreeSet::new())
                .unwrap();
        assert!(artifacts.pcms.is_empty(), "{:?}", artifacts.pcms);
    }

    /// A path dependency whose manifest does not load is an error, not a
    /// dependency without artifacts.
    #[test]
    fn path_dep_with_invalid_manifest_is_an_error() {
        let (tmp, config) = root_with_built_path_dep("gcm");
        let manifest = tmp.path().join("dep/cmod.toml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        text.push_str("\n[target.'cfg(taget_os = \"linux\")'.dependencies]\n");
        text.push_str("x = { path = \"../x\" }\n");
        std::fs::write(&manifest, text).unwrap();

        let err =
            collect_path_dep_artifacts(&config, &default_pkg(&config), "gcm", &BTreeSet::new())
                .unwrap_err()
                .to_string();
        assert!(err.contains("taget_os"), "{}", err);
    }

    #[test]
    fn is_fetched_excludes_path_dependencies() {
        let mut pkg = git_package("0123abcd");
        pkg.repo = Some("https://github.com/acme/dep".into());
        assert!(is_fetched(&pkg));
        pkg.repo = Some("path:libs/dep".into());
        assert!(!is_fetched(&pkg));
        pkg.repo = Some("https://github.com/acme/dep".into());
        pkg.commit = None;
        assert!(!is_fetched(&pkg));
    }

    #[test]
    fn linkable_artifacts_are_sorted_and_prefer_archives() {
        let tmp = TempDir::new().unwrap();
        let obj = tmp.path().join("obj");
        std::fs::create_dir_all(&obj).unwrap();
        for name in ["c.o", "a.o", "b.o", "a.o.d"] {
            std::fs::write(obj.join(name), "").unwrap();
        }
        assert_eq!(
            linkable_artifacts(tmp.path()),
            vec![obj.join("a.o"), obj.join("b.o"), obj.join("c.o")]
        );

        for name in ["libz.a", "liba.a"] {
            std::fs::write(tmp.path().join(name), "").unwrap();
        }
        assert_eq!(
            linkable_artifacts(tmp.path()),
            vec![tmp.path().join("liba.a"), tmp.path().join("libz.a")]
        );
        assert!(linkable_artifacts(&tmp.path().join("missing")).is_empty());
    }

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const WINDOWS: &str = "x86_64-pc-windows-msvc";

    /// A locked git package `github.com/acme/<name>` depending on `deps`
    /// (also under `github.com/acme/`).
    fn locked(name: &str, deps: &[&str]) -> LockedPackage {
        serde_json::from_value(serde_json::json!({
            "name": format!("github.com/acme/{}", name),
            "version": "1.0.0",
            "source": "git",
            "repo": format!("https://github.com/acme/{}", name),
            "commit": COMMIT,
            "deps": deps.iter().map(|d| format!("github.com/acme/{}", d)).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    fn lock_of(packages: Vec<LockedPackage>) -> Lockfile {
        let mut lock = Lockfile::new();
        for p in packages {
            lock.upsert_package(p);
        }
        lock
    }

    fn manifest(dir: &Path, text: &str) -> Manifest {
        std::fs::create_dir_all(dir).unwrap();
        let text = format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n{}", text);
        std::fs::write(dir.join("cmod.toml"), &text).unwrap();
        Manifest::from_str(&text).unwrap()
    }

    fn names(set: &BTreeSet<String>) -> Vec<&str> {
        set.iter()
            .map(|n| n.strip_prefix("github.com/acme/").unwrap_or(n))
            .collect()
    }

    /// The lockfile holds every target's packages; a build leaves out those
    /// only another target needs, and never asks for them.
    #[test]
    fn inactive_lock_packages_leaves_out_other_targets_packages() {
        let tmp = TempDir::new().unwrap();
        let root = manifest(
            &tmp.path().join("app"),
            "[dependencies]\n\"github.com/acme/base\" = \"^1\"\n\n\
             [target.'cfg(windows)'.dependencies]\n\
             \"github.com/acme/win\" = \"^1\"\n\n\
             [target.'cfg(unix)'.dependencies]\n\
             \"github.com/acme/unixy\" = \"^1\"\n",
        );
        let lock = lock_of(vec![
            locked("base", &["shared"]),
            locked("win", &["shared", "winonly"]),
            locked("winonly", &[]),
            locked("shared", &[]),
            locked("unixy", &[]),
            // In the lockfile, reached by nothing: kept, as before.
            locked("orphan", &[]),
        ]);
        let roots = vec![(root, tmp.path().join("app"))];

        let mut asked = Vec::new();
        let inactive = inactive_lock_packages(&roots, &lock, &CfgContext::platform(LINUX), |pkg| {
            asked.push(pkg.name.clone());
            Ok(None)
        })
        .unwrap();
        assert_eq!(names(&inactive), ["win", "winonly"]);
        asked.sort();
        assert_eq!(
            asked,
            [
                "github.com/acme/base",
                "github.com/acme/shared",
                "github.com/acme/unixy"
            ],
            "only packages the build uses are fetched"
        );

        let inactive =
            inactive_lock_packages(&roots, &lock, &CfgContext::platform(WINDOWS), |_| Ok(None))
                .unwrap();
        assert_eq!(names(&inactive), ["unixy"]);
    }

    /// A dependency's own target blocks count, read from its manifest: a
    /// git dependency's from its checkout, a path dependency's from its
    /// directory. Without the manifest, all its locked dependencies stay.
    #[test]
    fn inactive_lock_packages_reads_dependencies_target_blocks() {
        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("app");
        let root = manifest(
            &app,
            "[dependencies]\n\"github.com/acme/base\" = \"^1\"\n\n\
             [target.'cfg(unix)'.dependencies]\nlocal = { path = \"../local\" }\n",
        );
        manifest(
            &tmp.path().join("local"),
            "[target.'cfg(windows)'.dependencies]\n\"github.com/acme/localwin\" = \"^1\"\n",
        );
        let base_dir = tmp.path().join("checkouts/base");
        manifest(
            &base_dir,
            "[target.'cfg(windows)'.dependencies]\n\"github.com/acme/basewin\" = \"^1\"\n",
        );
        let mut local: LockedPackage = locked("x", &["localwin"]);
        local.name = "local".into();
        local.repo = Some("path:../local".into());
        local.commit = Some("local".into());
        let lock = lock_of(vec![
            locked("base", &["basewin"]),
            locked("basewin", &[]),
            local,
            locked("localwin", &[]),
        ]);
        let roots = vec![(root, app)];
        let linux = CfgContext::platform(LINUX);

        let inactive = inactive_lock_packages(&roots, &lock, &linux, |pkg| {
            assert_eq!(pkg.name, "github.com/acme/base", "{}", pkg.name);
            Ok(Some(base_dir.clone()))
        })
        .unwrap();
        assert_eq!(names(&inactive), ["basewin", "localwin"]);

        // Without base's checkout, its locked dependencies all stay.
        let inactive = inactive_lock_packages(&roots, &lock, &linux, |_| Ok(None)).unwrap();
        assert_eq!(names(&inactive), ["localwin"]);
    }

    /// A manifest without target dependencies keeps every locked package.
    #[test]
    fn inactive_lock_packages_is_empty_without_target_dependencies() {
        let tmp = TempDir::new().unwrap();
        let root = manifest(
            &tmp.path().join("app"),
            "[dependencies]\n\"github.com/acme/base\" = \"^1\"\n\n[target.'cfg(windows)']\n",
        );
        let lock = lock_of(vec![locked("base", &["dep"]), locked("dep", &[])]);
        let roots = vec![(root, tmp.path().join("app"))];
        for triple in [LINUX, WINDOWS] {
            let inactive =
                inactive_lock_packages(&roots, &lock, &CfgContext::platform(triple), |_| Ok(None))
                    .unwrap();
            assert!(inactive.is_empty(), "{:?}", inactive);
        }
    }

    /// `base` with build edges: `calc`'s tool `mkinc` (which needs
    /// `support`), and the root's own tool `gen`.
    fn with_tools(mkinc: LockedPackage) -> Lockfile {
        let mut calc = locked("calc", &["shared"]);
        calc.build_deps = vec!["github.com/acme/mkinc".into()];
        lock_of(vec![
            calc,
            mkinc,
            locked("support", &[]),
            locked("shared", &[]),
            locked("gen", &[]),
        ])
    }

    /// ADR 0006: a build-dependency, of the root or of a locked package,
    /// and what only it needs, are host tools, never built for the target
    /// (from the lock alone, when no manifest is on disk); a package the
    /// target also uses stays.
    #[test]
    fn build_dependencies_are_left_out_of_the_target_build() {
        let tmp = TempDir::new().unwrap();
        let root = manifest(
            &tmp.path().join("app"),
            "[dependencies]\n\"github.com/acme/calc\" = \"^1\"\n\n\
             [build-dependencies]\n\"github.com/acme/gen\" = \"^1\"\n",
        );
        let roots = vec![(root, tmp.path().join("app"))];
        let lock = with_tools(locked("mkinc", &["support", "shared"]));
        let mut asked = Vec::new();
        let inactive = inactive_lock_packages(&roots, &lock, &CfgContext::platform(LINUX), |pkg| {
            asked.push(pkg.name.clone());
            Ok(None)
        })
        .unwrap();
        // `shared` is linked into `calc` too, so it stays.
        assert_eq!(names(&inactive), ["gen", "mkinc", "support"]);
        // The walk never asks for a tool's checkout.
        assert_eq!(asked, ["github.com/acme/calc", "github.com/acme/shared"]);

        // A tool the target also links stays, with what it needs; `gen`,
        // no longer anyone's tool, is an ordinary locked package again.
        let root = manifest(
            &tmp.path().join("app2"),
            "[dependencies]\n\"github.com/acme/calc\" = \"^1\"\n\"github.com/acme/mkinc\" = \"^1\"\n",
        );
        let roots = vec![(root, tmp.path().join("app2"))];
        let inactive =
            inactive_lock_packages(&roots, &lock, &CfgContext::platform(LINUX), |_| Ok(None))
                .unwrap();
        assert!(inactive.is_empty(), "{:?}", inactive);
    }

    /// ADR 0006: a local package's tool steps run, so a graph with one is
    /// no longer refused up front (a fetched one is, by origin: see
    /// `host::tests`); neither is a [build-dependencies] table without one.
    #[test]
    fn local_tool_steps_are_not_refused_up_front() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("calc");
        manifest(
            &dir,
            "[build-dependencies]\nmkinc = { path = \"../mkinc\" }\n\n\
             [[generate]]\ntemplate = \"cfg.h.in\"\noutput = \"cfg.h\"\n\n\
             [[generate]]\ntool = \"mkinc\"\nargs = [\"{input}\", \"{output}\"]\n\
             inputs = [\"ops.def\"]\noutputs = [\"calc/ops.inc\"]\n",
        );
        let config = Config::load(&dir).unwrap();
        let cfg = CfgContext::platform(LINUX);
        let root = PackageCfg::root(
            &config,
            cfg.clone(),
            None,
            |_| Ok(None),
            &Shell::new(cmod_core::shell::Verbosity::Quiet),
            MissingConsent::Fail,
        )
        .unwrap();
        assert_eq!(root.host.first_with_steps().unwrap().name, "p");

        // A [build-dependencies] table without a tool step builds as before.
        manifest(
            &dir,
            "[build-dependencies]\nmkinc = { path = \"../mkinc\" }\n",
        );
        let config = Config::load(&dir).unwrap();
        PackageCfg::root(
            &config,
            cfg,
            None,
            |_| Ok(None),
            &Shell::new(cmod_core::shell::Verbosity::Quiet),
            MissingConsent::Fail,
        )
        .unwrap();
    }

    /// The walk finds each used package's checkout once, and the build
    /// reuses it rather than looking (and verifying a vendored copy) again;
    /// a package the walk never asked about is looked for, and a path
    /// dependency's own lockfile is filtered by the same walk.
    #[test]
    fn build_packages_remember_the_checkouts_the_walk_found() {
        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("app");
        manifest(
            &app,
            "[dependencies]\n\"github.com/acme/base\" = \"^1\"\n\n\
             [target.'cfg(all(unix, windows))'.dependencies]\n\"github.com/acme/never\" = \"^1\"\n",
        );
        let config = Config::load(&app).unwrap();
        let lock = lock_of(vec![
            locked("base", &[]),
            locked("never", &["neverdep"]),
            locked("neverdep", &[]),
            locked("orphan", &[]),
        ]);
        let base_dir = tmp.path().join("checkouts/base");

        let mut asked = Vec::new();
        let picked =
            BuildPackages::new(&config, &CfgContext::platform(LINUX), Some(&lock), |pkg| {
                asked.push(pkg.name.clone());
                Ok(Some(base_dir.clone()))
            })
            .unwrap();
        assert_eq!(asked, ["github.com/acme/base"]);
        let short = |pkgs: Vec<&LockedPackage>| {
            let mut names: Vec<String> = pkgs
                .iter()
                .map(|p| p.name.strip_prefix("github.com/acme/").unwrap().to_string())
                .collect();
            names.sort();
            names
        };
        // `orphan`, which no manifest the walk read declares (another
        // workspace member's, #271, or a dev-dependency, #256), is left out
        assert_eq!(short(picked.packages(&lock)), ["base"]);

        let base = lock.find_package("github.com/acme/base").unwrap();
        let found = picked
            .checkout(&config, base, || panic!("base was looked for twice"))
            .unwrap();
        assert_eq!(found, Some(base_dir.clone()));
        let orphan = lock.find_package("github.com/acme/orphan").unwrap();
        assert_eq!(picked.checkout(&config, orphan, || Ok(None)).unwrap(), None);

        // Another package's lockfile (a path dependency's own) is filtered
        // by the same walk, and its checkouts are its own.
        let other_lock = lock_of(vec![
            locked("never", &["neverdep"]),
            locked("neverdep", &[]),
        ]);
        assert!(picked.packages(&other_lock).is_empty());
        let other = Config::load(&tmp.path().join("app")).map(|mut c| {
            c.root = tmp.path().join("elsewhere");
            c
        });
        assert_eq!(
            picked.checkout(&other.unwrap(), base, || Ok(None)).unwrap(),
            None
        );
    }

    /// A path dependency of a fetched package is found in its checkout and
    /// handed to the build like a git package; the root's own path
    /// dependencies are not (they are built with the root). One that leaves
    /// the checkout, as a lock from an earlier cmod can still list, fails
    /// the walk.
    #[test]
    fn build_packages_find_path_dependencies_in_checkouts() {
        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("app");
        manifest(
            &app,
            "[dependencies]\n\"github.com/acme/g\" = \"^1\"\nlocal = { path = 'local' }\n",
        );
        manifest(&app.join("local"), "");
        let config = Config::load(&app).unwrap();
        let checkout = tmp.path().join("checkouts/g");
        manifest(&checkout, "[dependencies]\nsub = { path = 'sub' }\n");
        manifest(&checkout.join("sub"), "");
        let mut sub = locked("sub", &[]);
        sub.name = "sub".into();
        sub.repo = Some("path:sub".into());
        let mut local = locked("local", &[]);
        local.name = "local".into();
        local.repo = Some("path:local".into());
        let mut g = locked("g", &[]);
        g.deps = vec!["sub".into()];
        let lock = lock_of(vec![g, sub, local]);
        let walk = |lock: &Lockfile| {
            BuildPackages::new(&config, &CfgContext::platform(LINUX), Some(lock), |_| {
                Ok(Some(checkout.clone()))
            })
        };

        let picked = walk(&lock).unwrap();
        let find = |name: &str| {
            picked
                .checkout(&config, lock.find_package(name).unwrap(), || Ok(None))
                .unwrap()
        };
        assert_eq!(find("sub"), Some(checkout.join("sub")));
        assert_eq!(find("local"), None);

        // A path dependency of the checkout without a manifest there is not
        // built: not from its directory (where a manifest above it would be
        // found instead), nor from anywhere else its name is found.
        manifest(
            &checkout,
            "[dependencies]\nsub = { path = 'sub' }\ngone = { path = 'sub/gone' }\n",
        );
        let mut gone = locked("gone", &[]);
        gone.name = "gone".into();
        gone.repo = Some("path:sub/gone".into());
        let mut lock = lock.clone();
        lock.upsert_package(gone);
        let mut g = lock.find_package("github.com/acme/g").unwrap().clone();
        g.deps = vec!["gone".into(), "sub".into()];
        lock.upsert_package(g);
        let picked = walk(&lock).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        let found = picked
            .checkout(&config, lock.find_package("gone").unwrap(), || {
                Ok(Some(elsewhere.clone()))
            })
            .unwrap();
        assert_eq!(found, None);

        manifest(
            &checkout,
            "[dependencies]\nsub = { path = '../../outside' }\n",
        );
        let err = walk(&lock).unwrap_err().to_string();
        assert!(
            err.contains("'sub'") && err.contains("must stay inside its checkout"),
            "{err}"
        );
    }

    /// Write `dir/cmod.toml` for package `name` with `body` after
    /// `[package]`.
    fn write_manifest(dir: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{body}"),
        )
        .unwrap();
    }

    /// The features the plan gives the package in `dir`, named `name` (a
    /// git package is known by its locked name, a path one by its
    /// directory).
    fn planned_as(plan: &FeaturePlan, dir: &Path, name: &str) -> Vec<String> {
        let manifest = Manifest::load(&dir.join("cmod.toml")).unwrap();
        plan.features_of(dir, name, &manifest)
            .unwrap_or_else(|| panic!("{} not planned", dir.display()))
            .into_iter()
            .collect()
    }

    /// The features the plan gives the path package in `dir`.
    fn planned(plan: &FeaturePlan, dir: &Path) -> Vec<String> {
        planned_as(plan, dir, "")
    }

    /// The plan for a build of `config` in `cfg`, over the packages its walk
    /// finds on disk with `lockfile`.
    fn plan_for(config: &Config, cfg: &CfgContext, lockfile: Option<&Lockfile>) -> FeaturePlan {
        let packages = BuildPackages::on_disk(config, cfg, lockfile).unwrap();
        FeaturePlan::new(config, cfg, &packages).unwrap()
    }

    /// `app` → `a` (path) → `b` (path), `c` (path, no defaults) and a git
    /// dependency checked out in `app/build/deps`.
    fn feature_graph() -> (TempDir, Config, Lockfile) {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write_manifest(
            &t.join("app"),
            "app",
            "[features]\nturbo = [\"a/x\"]\n\n[dependencies]\na = { path = \"../a\" }\n",
        );
        write_manifest(
            &t.join("a"),
            "a",
            "[features]\nx = [\"b/fast\"]\n\n[dependencies]\n\
             b = { path = \"../b\" }\n\
             c = { path = \"../c\", default_features = false }\n\
             \"github.com/acme/g\" = { version = \"1\", features = [\"gf\"] }\n",
        );
        write_manifest(
            &t.join("b"),
            "b",
            "[features]\ndefault = [\"slow\"]\nfast = []\nslow = []\n",
        );
        write_manifest(
            &t.join("c"),
            "c",
            "[features]\ndefault = [\"d1\"]\nd1 = []\n",
        );
        write_manifest(
            &t.join("app/build/deps/github.com_acme_g"),
            "g",
            "[features]\ngf = []\n",
        );
        let config = Config::load(&t.join("app")).unwrap();
        (tmp, config, lock_of(vec![locked("g", &[])]))
    }

    #[test]
    fn feature_plan_follows_the_builds_features_down_the_graph() {
        let (tmp, config, lock) = feature_graph();
        let t = tmp.path();
        let cfg = CfgContext::platform(LINUX)
            .with_features(config.manifest.activated_features(&["turbo".into()], true));
        let plan = plan_for(&config, &cfg, Some(&lock));
        assert_eq!(planned(&plan, &t.join("a")), ["x"]);
        assert_eq!(planned(&plan, &t.join("b")), ["default", "fast", "slow"]);
        assert!(planned(&plan, &t.join("c")).is_empty());
        assert_eq!(
            planned_as(
                &plan,
                &t.join("app/build/deps/github.com_acme_g"),
                "github.com/acme/g"
            ),
            ["gf"]
        );

        // Without `turbo`, nothing asks for `x`, so nothing asks for `fast`.
        let cfg = CfgContext::platform(LINUX)
            .with_features(config.manifest.activated_features(&[], true));
        let plan = plan_for(&config, &cfg, Some(&lock));
        assert!(planned(&plan, &t.join("a")).is_empty());
        assert_eq!(planned(&plan, &t.join("b")), ["default", "slow"]);
    }

    #[test]
    fn feature_plan_keeps_defaults_when_any_declaration_wants_them() {
        let (tmp, _, lock) = feature_graph();
        let t = tmp.path();
        // The root also depends on `c`, with its defaults.
        write_manifest(
            &t.join("app"),
            "app",
            "[dependencies]\na = { path = \"../a\" }\nc = { path = \"../c\" }\n",
        );
        let config = Config::load(&t.join("app")).unwrap();
        let plan = plan_for(&config, &config.manifest.default_cfg_context(), Some(&lock));
        assert_eq!(planned(&plan, &t.join("c")), ["d1", "default"]);
    }

    #[test]
    fn feature_plan_gives_a_member_what_its_dependents_ask_for() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write_manifest(t, "ws", "[workspace]\nmembers = [\"lib\", \"app\"]\n");
        write_manifest(
            &t.join("lib"),
            "lib",
            "[features]\ndefault = [\"base\"]\nbase = []\nfast = []\n",
        );
        write_manifest(
            &t.join("app"),
            "app",
            "[dependencies]\nlib = { path = \"../lib\", features = [\"fast\"], \
             default_features = false }\n",
        );
        let config = Config::load(t).unwrap();
        let plan = plan_for(&config, &config.manifest.default_cfg_context(), None);
        // A member is built on its own too, so it keeps its defaults.
        assert_eq!(planned(&plan, &t.join("lib")), ["base", "default", "fast"]);
        assert!(planned(&plan, &t.join("app")).is_empty());
    }

    /// The plan covers the packages of the build's walk only: a git
    /// dependency of a block that does not match is never asked for (so
    /// never fetched) and gets no features, while the features a matching
    /// block's declaration asks for (`features = [...]` and `dep/feature`)
    /// reach its dependency.
    #[test]
    fn feature_plan_follows_matching_target_blocks_only() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write_manifest(
            &t.join("app"),
            "app",
            "[features]\nturbo = [\"github.com/acme/u/fast\", \"github.com/acme/w/fast\"]\n\n\
             [target.'cfg(unix)'.dependencies]\n\
             \"github.com/acme/u\" = { version = \"1\", features = [\"posix\"] }\n\n\
             [target.'cfg(windows)'.dependencies]\n\
             \"github.com/acme/w\" = { version = \"1\", features = [\"win32\"] }\n",
        );
        for name in ["u", "w"] {
            write_manifest(
                &t.join(format!("app/build/deps/github.com_acme_{name}")),
                name,
                "[features]\nfast = []\nposix = []\nwin32 = []\n",
            );
        }
        let config = Config::load(&t.join("app")).unwrap();
        let lock = lock_of(vec![locked("u", &[]), locked("w", &[])]);
        let cfg = CfgContext::platform(LINUX)
            .with_features(config.manifest.activated_features(&["turbo".into()], true));

        let mut asked = Vec::new();
        let deps = t.join("app/build/deps");
        let packages = BuildPackages::new(&config, &cfg, Some(&lock), |pkg| {
            asked.push(pkg.name.clone());
            Ok(find_dep_on_disk(&t.join("app/vendor"), &deps, &pkg.name))
        })
        .unwrap();
        let plan = FeaturePlan::new(&config, &cfg, &packages).unwrap();
        assert_eq!(
            asked,
            ["github.com/acme/u"],
            "only the matching block's package"
        );
        assert_eq!(
            planned_as(&plan, &deps.join("github.com_acme_u"), "github.com/acme/u"),
            ["fast", "posix"]
        );
        // Known by its checkout alone, as `cmod emit-cmake` knows it.
        assert_eq!(
            planned_as(&plan, &deps.join("github.com_acme_u"), "u"),
            ["fast", "posix"]
        );
        let w = deps.join("github.com_acme_w");
        let w_manifest = Manifest::load(&w.join("cmod.toml")).unwrap();
        assert_eq!(plan.features_of(&w, "github.com/acme/w", &w_manifest), None);
    }

    fn features(plan: &FeaturePlan, dir: &Path) -> Option<Vec<String>> {
        let manifest = Manifest::load(&dir.join("cmod.toml")).unwrap();
        plan.features_of(dir, "", &manifest)
            .map(|f| f.into_iter().collect())
    }

    /// ADR 0006: `app` links `shared` with `big`, and its tool `gen` uses
    /// `shared` with `small` (and, on a macOS host only, `mac`, through a
    /// target block): one package, planned once per side, each side with
    /// what that side asks for. Without the host's context there is no
    /// host side.
    #[test]
    fn feature_plan_keeps_host_and_target_features_apart() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write_manifest(
            &t.join("app"),
            "app",
            "[dependencies]\nshared = { path = \"../shared\", features = [\"big\"] }\n\n\
             [build-dependencies]\ngen = { path = \"../gen\", features = [\"fast\"] }\n",
        );
        write_manifest(
            &t.join("gen"),
            "gen",
            "[build]\ntype = \"binary\"\n\n[features]\nfast = [\"shared/small\"]\n\n\
             [dependencies]\nshared = { path = \"../shared\", default_features = false }\n\n\
             [target.'cfg(target_os = \"macos\")'.dependencies]\n\
             mac = { path = \"../mac\" }\n",
        );
        write_manifest(
            &t.join("shared"),
            "shared",
            "[features]\ndefault = [\"std\"]\nstd = []\nbig = []\nsmall = []\n",
        );
        write_manifest(
            &t.join("mac"),
            "mac",
            "[features]\ndefault = [\"m\"]\nm = []\n",
        );
        let config = Config::load(&t.join("app")).unwrap();
        let cfg = CfgContext::platform(LINUX);
        let packages = BuildPackages::on_disk(&config, &cfg, None).unwrap();

        let target_only = FeaturePlan::new(&config, &cfg, &packages).unwrap();
        assert_eq!(
            features(&target_only, &t.join("shared")).unwrap(),
            ["big", "default", "std"]
        );
        assert_eq!(
            features(&target_only.view(Side::Host), &t.join("gen")),
            None
        );

        let host = CfgContext::platform("arm64-apple-darwin27.2.0");
        let plan = FeaturePlan::with_host(&config, &cfg, Some(&host), &packages).unwrap();
        // The target side is what it was without the host's.
        assert_eq!(
            features(&plan, &t.join("shared")).unwrap(),
            ["big", "default", "std"]
        );
        assert_eq!(features(&plan, &t.join("gen")), None);
        assert_eq!(features(&plan, &t.join("mac")), None);
        // The host side: the tool with what `app` asks of it, and its
        // dependencies with what the tool asks, in the host's context.
        let host_view = plan.view(Side::Host);
        assert_eq!(features(&host_view, &t.join("gen")).unwrap(), ["fast"]);
        assert_eq!(features(&host_view, &t.join("shared")).unwrap(), ["small"]);
        assert_eq!(
            features(&host_view, &t.join("mac")).unwrap(),
            ["default", "m"]
        );
        // A Linux host has no `mac`.
        let linux = CfgContext::platform("x86_64-pc-linux-gnu");
        let plan = FeaturePlan::with_host(&config, &cfg, Some(&linux), &packages).unwrap();
        assert_eq!(features(&plan.view(Side::Host), &t.join("mac")), None);
    }

    /// A member finds its workspace; a package below the workspace's
    /// directory that is not a member, or one outside it, does not (#269).
    #[test]
    fn test_enclosing_workspace_is_found_only_by_members() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(
            root.join("cmod.toml"),
            "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"crates/a\"]\n",
        )
        .unwrap();
        for dir in ["crates/a", "other"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(
                root.join(dir).join("cmod.toml"),
                "[package]\nname = \"p\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
        }
        let member = Config::load_package(&root.join("crates/a")).unwrap();
        let ws = enclosing_workspace(&member).expect("the member's workspace");
        assert_eq!(
            path_dep_dir(&ws.root, Path::new(".")),
            path_dep_dir(root, Path::new("."))
        );
        let other = Config::load_package(&root.join("other")).unwrap();
        assert!(enclosing_workspace(&other).is_none());
        let ws_root = Config::load_package(root).unwrap();
        assert!(enclosing_workspace(&ws_root).is_none());
    }

    /// A workspace `cmod.toml` that is a link is not trusted: in a shared
    /// directory, anyone could link one of the user's own files there.
    #[cfg(unix)]
    #[test]
    fn test_enclosing_workspace_ignores_a_linked_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ws");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(
            tmp.path().join("real.toml"),
            "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"a\"]\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(tmp.path().join("real.toml"), root.join("cmod.toml")).unwrap();
        std::fs::write(
            root.join("a/cmod.toml"),
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let member = Config::load_package(&root.join("a")).unwrap();
        assert!(enclosing_workspace(&member).is_none());
    }
}
