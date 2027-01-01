use std::collections::BTreeSet;
use std::sync::Arc;

use cmod_build::compiler::BackendConfig;
use cmod_build::generate::PackageOrigin;
use cmod_build::graph::{ModuleGraph, ModuleNode};
use cmod_build::incremental::HeaderState;
use cmod_build::runner::{self, BuildRunner, BuildStats, DryRunReport};
use cmod_cache::{ArtifactCache, RemoteCacheMode};
use cmod_core::cfg::CfgContext;
use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::{LockedPackage, Lockfile};
use cmod_core::manifest::{Build, ToolStep};
use cmod_core::shell::{Shell, Verbosity};
use cmod_core::types::{Compiler, Profile};
use cmod_resolver::Resolver;
use cmod_workspace::WorkspaceManager;

/// Run `cmod build` — build the current module or workspace.
#[allow(clippy::too_many_arguments)]
pub fn run(
    release: bool,
    locked: bool,
    offline: bool,
    shell: &Shell,
    target_override: Option<String>,
    jobs: usize,
    force: bool,
    remote_cache_url: Option<String>,
    no_hooks: bool,
    verify: bool,
    timings: bool,
    features: &[String],
    no_default_features: bool,
    no_cache: bool,
    distributed: bool,
    workers: Vec<String>,
    dry_run: Option<Arc<DryRunReport>>,
    coverage: bool,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;
    super::common::warn_cfg(shell, &config.manifest, &config.manifest_path);

    config.profile = if release {
        Profile::Release
    } else {
        Profile::Debug
    };
    super::common::warn_optimization_override(
        shell,
        &config.manifest,
        &config.manifest_path,
        config.profile,
    );
    if coverage {
        // Refused before anything is built
        coverage_flags(&manifest_compiler(&config))?;
        config.coverage = true;
    }
    config.locked = locked;
    // `[build] parallel = false` builds one job at a time, unless `--jobs`
    // says otherwise, and `incremental = false` rebuilds everything, as
    // `--force` (#249)
    let declared = config.default_build().ok();
    let jobs = match declared.as_ref().and_then(|b| b.parallel) {
        Some(false) if jobs == 0 => 1,
        _ => jobs,
    };
    let force = force || declared.as_ref().and_then(|b| b.incremental) == Some(false);
    let no_hooks = no_hooks || dry_run.is_some();
    // Present tense for what a dry run does instead of building.
    let building = if dry_run.is_some() {
        "Checking"
    } else {
        "Building"
    };
    config.offline = offline;
    if let Some(t) = target_override {
        config.target = Some(t);
    }
    // `--locked` checks the lock with these, as `cmod --locked resolve`
    // does with the same flags (see `ensure_resolved`).
    config.enabled_features = features.to_vec();
    config.no_default_features = no_default_features;

    // Resolve remote cache URL: CLI flag > manifest [cache].shared_url
    let effective_remote_url = remote_cache_url.or_else(|| {
        config
            .manifest
            .cache
            .as_ref()
            .and_then(|c| c.shared_url.clone())
    });
    if effective_remote_url.is_some() {
        // ADR 0010 section 3
        shell.warn(
            "the remote cache (`[cache] shared_url`, `--remote-cache`) is experimental: it may \
             change in any release (ADR 0010)",
        );
    }

    let profile_name = match config.profile {
        Profile::Debug => "debug",
        Profile::Release => "release",
    };

    // The context every `[target.*]` block of this build is evaluated in:
    // made once, here, and passed down to dependencies and members.
    let cfg = build_cfg_context(&config, features, no_default_features);

    // Check if this is a workspace build
    if config.manifest.is_workspace() {
        return build_workspace(
            &config,
            &cfg,
            shell,
            jobs,
            force,
            &effective_remote_url,
            timings,
            no_cache,
            &dry_run,
        );
    }

    shell.status(
        building,
        format!("{} ({})", config.manifest.package.name, profile_name),
    );

    // Step 1: Ensure dependencies are resolved (with target-specific filtering)
    let lockfile = resolved_lockfile(&config, shell, dry_run.is_some())?;

    // Step 1.5: Verify lockfile integrity if --verify is set
    if verify {
        shell.status("Verifying", "lockfile integrity...");
        lockfile.verify_integrity()?;

        // Verify all package hashes are present
        for pkg in &lockfile.packages {
            if pkg.source.as_deref() == Some("git") && pkg.hash.is_none() {
                return Err(CmodError::SecurityViolation {
                    reason: format!(
                        "package '{}' has no content hash in lockfile; re-run `cmod resolve` to compute hashes",
                        pkg.name
                    ),
                });
            }
        }

        // A checkout the build would use must not have been changed: a
        // vendored copy is checked against its checksums when it is used,
        // a checkout in build/deps/ against its commit here.
        let deps_dir = config.deps_dir();
        for pkg in &lockfile.packages {
            if pkg.source.as_deref() != Some("git") {
                continue;
            }
            let Some(dir) =
                super::common::find_dep_on_disk(&config.vendor_dir(), &deps_dir, &pkg.name)
            else {
                continue;
            };
            if !dir.starts_with(&deps_dir) || !dir.join(".git").exists() {
                continue;
            }
            let modified = super::common::modified_tracked_files(&dir)?;
            if !modified.is_empty() {
                return Err(CmodError::SecurityViolation {
                    reason: format!(
                        "the checkout of '{}' in {} has local changes ({}); delete it to fetch the locked commit again",
                        pkg.name,
                        dir.display(),
                        modified.join(", ")
                    ),
                });
            }
        }

        shell.verbose(
            "Verified",
            format!("lockfile integrity ({} packages)", lockfile.packages.len()),
        );
    }

    // Step 1.7: Enforce signature policy from [security]
    enforce_signature_policy(&config, &lockfile, shell)?;

    // Step 1.8: The root package in the build's context, the packages its
    // target uses (one walk, which fetches those and only those) and the
    // features of each.
    let root = super::common::PackageCfg::root(
        &config,
        cfg,
        Some(&lockfile),
        dep_checkout(&config, shell, dry_run.is_some()),
        shell,
        super::common::MissingConsent::Fail,
    )?;

    // Step 2: Run pre-build hook
    if !no_hooks {
        run_hook(
            &config,
            "pre-build",
            config
                .manifest
                .hooks
                .as_ref()
                .and_then(|h| h.pre_build.as_deref()),
            shell,
        )?;
    }

    // Resolve activated features for compiler defines
    let activated_features =
        resolve_build_features(&config.manifest, features, no_default_features);

    // Step 3: Build the single module
    let result = build_module(
        &config,
        &root,
        shell,
        jobs,
        force,
        &effective_remote_url,
        timings,
        &activated_features,
        no_cache,
        distributed,
        &workers,
        Some(&lockfile),
        &dry_run,
    );

    // Step 4: Run post-build hook (only on success)
    if result.is_ok() && !no_hooks {
        run_hook(
            &config,
            "post-build",
            config
                .manifest
                .hooks
                .as_ref()
                .and_then(|h| h.post_build.as_deref()),
            shell,
        )?;
    }

    result
}

/// Print a dry run's findings to stdout, one line per build step in build
/// order: what would be rebuilt or relinked and why, and what is up to date.
pub fn print_dry_run(report: &DryRunReport) {
    // Generated headers come first: the build writes them before it scans.
    let headers = report.headers();
    for header in &headers {
        let what = format!(
            "header {} ({})",
            display_relative(&header.path),
            header.package
        );
        match &header.reason {
            Some(cmod_build::generate::GenerateReason::NoLongerGenerated) => {
                println!("remove      {}: no [[generate]] entry writes it", what)
            }
            Some(reason) => println!("generate    {}: {}", what, reason),
            None => println!("up-to-date  {}", what),
        }
    }
    if !headers.is_empty() {
        let stale = headers.iter().filter(|h| h.reason.is_some()).count();
        println!(
            "{} of {} generated headers would be written",
            stale,
            headers.len()
        );
    }
    // Tool steps run after the templates (ADR 0006).
    let steps = report.steps();
    for step in &steps {
        let what = format!("{} ({}, tool {})", step.label, step.package, step.tool);
        match &step.reason {
            Some(reason) => println!("run         {}: {}", what, reason),
            None => println!("up-to-date  {}", what),
        }
    }
    if !steps.is_empty() {
        let stale = steps.iter().filter(|s| s.reason.is_some()).count();
        println!("{} of {} tool steps would run", stale, steps.len());
    }
    let entries = report.entries();
    for entry in &entries {
        let what = match (&entry.source, entry.kind, entry.outputs.first()) {
            (Some(source), _, _) => format!(
                "{} ({})",
                match (&entry.module, &entry.reason) {
                    (Some(module), _) => module.as_str(),
                    (None, Some(cmod_build::incremental::RebuildReason::Reassembled)) => {
                        "assembly"
                    }
                    (None, _) => "?",
                },
                display_relative(source)
            ),
            (None, cmod_core::types::NodeKind::Link, Some(output)) => {
                format!("link {}", display_relative(output))
            }
            _ => entry.node_id.clone(),
        };
        // A unit of a tool's host build (ADR 0006).
        let what = if entry.host {
            format!("host {}", what)
        } else {
            what
        };
        match &entry.reason {
            Some(reason) => println!("rebuild     {}: {}", what, reason),
            None => println!("up-to-date  {}", what),
        }
    }
    let stale = entries.iter().filter(|e| e.reason.is_some()).count();
    println!("{} of {} build steps would run", stale, entries.len());
}

/// How a command runs a package's `[[generate]]` entries (ADR 0003 and
/// 0006): the build's host side, which builds the tools tool steps run, and
/// the options of the build.
#[derive(Clone, Copy)]
pub(crate) struct Generation<'a> {
    /// The build's host side ([`super::common::PackageCfg::host`]).
    pub host: &'a Arc<super::host::HostBuilds>,
    /// The build's options; a dry run (`opts.dry_run`) builds, runs and
    /// writes nothing.
    pub opts: super::host::HostBuildOptions<'a>,
    /// Whether tools may be built. `cmod compile-commands` never builds
    /// one: it runs a step only when its tool is built and up to date, and
    /// warns naming `cmod build` otherwise.
    pub build_tools: bool,
    /// The triple the outputs are for: steps see it as `CMOD_TARGET`.
    pub target: &'a str,
    /// The build's profile: steps see it as `CMOD_PROFILE`.
    pub profile: Profile,
}

/// Generate the `[[generate]]` headers of the package at `root` (whose
/// manifest is `manifest`) for a build in `cfg`, into `gen_dir`, its
/// generated include directory for the build: for a target build
/// [`cmod_core::manifest::generated_include_dir`], for a host build the one
/// under its host directory ([`Config::generated_include_dir`]). Runs
/// before the package's sources are scanned: the scan preprocesses them,
/// so the headers must exist.
///
/// In order (ADR 0006 section 4): the tools its tool steps run are built
/// for the host ([`super::host::HostBuilds::tools_for`]), and relinked if
/// their executable is not the one cmod linked; its templates are rendered
/// (ADR 0003); its tool steps run
/// ([`cmod_build::generate::run_tool_steps`]). Only a header whose content
/// changed is written.
///
/// A dry run builds, runs and writes nothing: it adds the host builds'
/// units, each header and each step, with why it would be written or run,
/// to the report, which also marks the units that last included one.
///
/// `origin` says whether the package is the user's own or a git
/// dependency's checkout, whose `build/` may not be a link at all
/// ([`cmod_build::generate::PackageOrigin`]).
pub(crate) fn generate_package_headers(
    manifest: &cmod_core::manifest::Manifest,
    root: &std::path::Path,
    gen_dir: &std::path::Path,
    cfg: &CfgContext,
    origin: PackageOrigin,
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<(), CmodError> {
    if !manifest.has_generate() {
        return Ok(());
    }
    let dry_run = gen.opts.dry_run;
    let name = &manifest.package.name;

    // The entries of this build: `[[generate]]`'s and the matching
    // `[[target.*.generate]]` blocks' (ADR 0006, Amendment 1).
    for key in manifest.matched_generate_blocks(cfg)? {
        shell.verbose(
            "Matched",
            format!("[target.'{}'.generate] for {}", key, name),
        );
    }
    let resolved = manifest.with_effective_generate(cfg)?;
    let manifest = &resolved;

    // The tools first, built for the host.
    let mut steps: Vec<(usize, ToolStep)> =
        manifest.tool_steps().map(|(i, s)| (i, s.clone())).collect();
    if !steps.is_empty() {
        // Fail closed here, where the steps would run, whatever the walk
        // before the build found: a local package, or a fetched one the
        // root consents to (ADR 0006 section 9). `compile-commands`, which
        // never fails for want of consent, skips the steps instead.
        if let Err(e) = gen.host.check_may_run(name, root, false) {
            if gen.build_tools {
                return Err(e);
            }
            shell.warn(format!("{}; its [[generate]] tool steps are not run", e));
            steps.clear();
        }
    }
    let tools = step_tools(manifest, root, &mut steps, shell, gen)?;

    for key in manifest.matched_configure_blocks(cfg)? {
        shell.verbose(
            "Matched",
            format!("[target.'{}'.configure] for {}", key, name),
        );
    }
    let vars = manifest.effective_configure(cfg)?;
    let step_outputs: Vec<String> = manifest
        .generate
        .iter()
        .filter(|g| matches!(g, cmod_core::manifest::GenerateStep::Tool(_)))
        .flat_map(|g| g.normalized_outputs())
        .collect();
    let statuses = cmod_build::generate::generate_headers(
        &cmod_build::generate::GenerateInput {
            package: name,
            origin,
            root,
            gen_dir,
            entries: &manifest.templates(),
            vars: &vars,
            step_outputs: &step_outputs,
        },
        dry_run.is_none(),
    )?;
    for status in statuses {
        if let Some(report) = dry_run {
            report.push_header(status);
            continue;
        }
        match &status.reason {
            Some(cmod_build::generate::GenerateReason::NoLongerGenerated) => shell.verbose(
                "Removed",
                format!("{} ({}, no longer generated)", status.output, name),
            ),
            Some(reason) => shell.status(
                "Generated",
                format!("{} ({}: {})", status.output, name, reason),
            ),
            None => shell.verbose("Fresh", format!("{} ({})", status.output, name)),
        }
    }

    if steps.is_empty() {
        return Ok(());
    }
    let deps = step_dep_roots(manifest, root, &steps, gen.host)?;
    let env = cmod_build::generate::StepEnv {
        // Both normalised alike (`arm64-apple-darwin27.2.0` and
        // `arm64-apple-darwin` are one platform), so a native build sees
        // equal triples, and an OS update does not change the step's
        // environment and rerun it.
        host: cmod_core::cfg::normalize_triple(&gen.host.context()?.triple),
        target: cmod_core::cfg::normalize_triple(gen.target),
        profile: match gen.profile {
            Profile::Debug => "debug",
            Profile::Release => "release",
        }
        .to_string(),
        compiler: gen.host.compiler().to_string(),
    };
    let statuses = cmod_build::generate::run_tool_steps(
        &cmod_build::generate::StepsInput {
            package: name,
            origin,
            root,
            gen_dir,
            steps: &steps,
            tools: &tools,
            deps: &deps,
            env: &env,
            force: gen.opts.force,
            jobs: gen.opts.jobs,
        },
        dry_run.is_none(),
    )?;
    for status in statuses {
        if let Some(report) = dry_run {
            report.push_step(status);
            continue;
        }
        let Some(reason) = &status.reason else {
            shell.verbose("Fresh", format!("{} ({})", status.label, name));
            continue;
        };
        shell.status(
            "Ran",
            format!(
                "{} {} ({}: {}){}",
                status.tool,
                status.label,
                name,
                reason,
                if status.written.is_empty() {
                    "; outputs unchanged".to_string()
                } else {
                    format!("; wrote {}", status.written.join(", "))
                }
            ),
        );
        for line in status.log.lines() {
            shell.verbose("Output", line);
        }
    }
    Ok(())
}

/// The tools the steps of `manifest` (the package in `root`) run, by
/// `[build-dependencies]` key, each built for the host and current
/// (relinked when its executable is not the one cmod linked). In a dry
/// run nothing is built: each tool has the hash of what is on disk, if cmod
/// linked it. Without [`Generation::build_tools`], only tools already built
/// and up to date are used: a step whose tool is not is dropped from
/// `steps`, with a warning naming `cmod build`.
fn step_tools(
    manifest: &cmod_core::manifest::Manifest,
    root: &std::path::Path,
    steps: &mut Vec<(usize, ToolStep)>,
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<std::collections::BTreeMap<String, cmod_build::generate::StepTool>, CmodError> {
    use cmod_build::generate::StepTool;
    let mut tools = std::collections::BTreeMap::new();
    if steps.is_empty() {
        return Ok(tools);
    }
    if !gen.build_tools {
        let mut missing = std::collections::BTreeSet::new();
        for (_, step) in steps.iter() {
            if tools.contains_key(&step.tool) || missing.contains(&step.tool) {
                continue;
            }
            match gen.host.built_tool(manifest, root, &step.tool) {
                Ok(Some(tool)) => {
                    tools.insert(
                        step.tool.clone(),
                        StepTool {
                            path: tool.path,
                            hash: tool.hash,
                        },
                    );
                }
                Ok(None) | Err(_) => {
                    missing.insert(step.tool.clone());
                }
            }
        }
        steps.retain(|(index, step)| {
            if !missing.contains(&step.tool) {
                return true;
            }
            shell.warn(format!(
                "{}: {} not run: its tool `{}` is not built or not up to date; run `cmod \
                 build` first",
                manifest.package.name,
                step.label(*index),
                step.tool
            ));
            false
        });
        return Ok(tools);
    }
    for (key, tool) in gen.host.tools_for(manifest, root, shell, gen.opts)? {
        let tool = if let Some(report) = gen.opts.dry_run {
            // What is on disk, if cmod linked it and the host build would
            // not link it again; otherwise none, which a step's record
            // reads as a changed tool.
            let host_dir = tool
                .host_dir
                .canonicalize()
                .unwrap_or(tool.host_dir.clone());
            let relinked = report.entries().iter().any(|e| {
                e.host
                    && e.reason.is_some()
                    && e.kind == cmod_core::types::NodeKind::Link
                    && e.outputs.iter().any(|o| {
                        o.parent()
                            .map(|p| p.canonicalize().unwrap_or(p.to_path_buf()))
                            .as_ref()
                            == Some(&host_dir)
                    })
            });
            let hash = match cmod_build::host::tool_state(&tool.path)? {
                cmod_build::host::ToolState::Linked(hash) if !relinked => Some(hash),
                _ => None,
            };
            StepTool {
                path: tool.path,
                hash,
            }
        } else {
            let tool = gen.host.ensure_current(&tool, shell, gen.opts)?;
            StepTool {
                path: tool.path,
                hash: tool.hash,
            }
        };
        tools.insert(key, tool);
    }
    Ok(tools)
}

/// The roots `{dep:<name>}` names in `steps` of `manifest` (the package in
/// `root`): a path dependency or build-dependency's directory, or a git
/// dependency's checkout as the build's walk found it.
pub(crate) fn step_dep_roots(
    manifest: &cmod_core::manifest::Manifest,
    root: &std::path::Path,
    steps: &[(usize, ToolStep)],
    host: &super::host::HostBuilds,
) -> Result<std::collections::BTreeMap<String, std::path::PathBuf>, CmodError> {
    let mut names = std::collections::BTreeSet::new();
    for (_, step) in steps {
        for arg in &step.args {
            let _ = cmod_core::manifest::expand_placeholders(arg, |name| {
                if let Some(dep) = name.strip_prefix("dep:") {
                    names.insert(dep.to_string());
                }
                Ok(String::new())
            });
        }
        for input in &step.inputs {
            if let Some((dep, _)) = input.strip_prefix("{dep:").and_then(|r| r.split_once('}')) {
                names.insert(dep.to_string());
            }
        }
    }
    let mut roots = std::collections::BTreeMap::new();
    for dep in names {
        let declared = manifest
            .dependencies
            .get(&dep)
            .or_else(|| manifest.build_dependencies.get(&dep));
        let dir = match declared.and_then(|d| d.path()) {
            Some(path) => Some(root.join(path)),
            None => host.checkout_of(&dep),
        };
        match dir {
            Some(dir) if dir.is_dir() => {
                roots.insert(dep, dir);
            }
            _ => {
                return Err(CmodError::BuildFailed {
                    reason: format!(
                        "{}: a [[generate]] step reads `{{dep:{}}}`, which is not on disk; \
                         run `cmod build` to fetch it",
                        manifest.package.name, dep
                    ),
                })
            }
        }
    }
    Ok(roots)
}

/// Under `--verbose`, name the `.S`, `.s` and `.asm` files of the package
/// in `root` that no `assembly` pattern lists: cmod does not build them
/// (ADR 0005).
fn note_unlisted_assembly(
    root: &std::path::Path,
    manifest: &cmod_core::manifest::Manifest,
    shell: &Shell,
) -> Result<(), CmodError> {
    if shell.verbosity() != Verbosity::Verbose {
        return Ok(());
    }
    for file in super::common::unlisted_assembly(root, manifest)? {
        shell.note(format!(
            "{}: not built, as no `assembly` pattern of {} lists it",
            display_relative(&file),
            manifest.package.name
        ));
    }
    Ok(())
}

/// Under `--verbose`, name the flags ml64 is not given when MSVC assembles
/// `.asm` units: every package flag but include directories and defines is
/// a cl option (ADR 0005).
fn note_masm_flags(
    backend_cfg: &BackendConfig,
    compiler: &Compiler,
    assembly: &[std::path::PathBuf],
    shell: &Shell,
) {
    if *compiler != Compiler::Msvc || assembly.is_empty() {
        return;
    }
    let (_, _, left_out) = cmod_build::compiler::masm_flags(&backend_cfg.extra_flags);
    if !left_out.is_empty() {
        shell.verbose(
            "Assembly",
            format!("ml64 is not given these cl flags: {}", left_out.join(" ")),
        );
    }
}

/// `path` relative to the current directory when inside it, for output.
pub fn display_relative(path: &std::path::Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    path.strip_prefix(&cwd)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Create a remote cache instance from a URL, if provided, honoring the
/// manifest's `[cache]` auth/timeout/retry settings.
fn make_remote_cache(
    config: &Config,
    url: &Option<String>,
    shell: &Shell,
) -> Option<Box<dyn cmod_cache::RemoteCache>> {
    let url = url.as_ref()?;
    shell.verbose("Remote cache", url);
    Some(Box::new(super::common::remote_cache_client(
        config,
        url,
        RemoteCacheMode::ReadWrite,
    )))
}

/// Build a single module project. `pkg` is its context and folded
/// `[build]`; its dependencies are evaluated in the same context with their
/// own features.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_module(
    config: &Config,
    pkg: &super::common::PackageCfg,
    shell: &Shell,
    jobs: usize,
    force: bool,
    remote_url: &Option<String>,
    timings: bool,
    activated_features: &[String],
    no_cache: bool,
    distributed: bool,
    workers: &[String],
    lockfile: Option<&Lockfile>,
    dry_run: &Option<Arc<DryRunReport>>,
) -> Result<(), CmodError> {
    // Build path dependencies first and collect their artifacts
    let (mut dep_artifacts, _) = build_path_dependencies(
        config, pkg, shell, jobs, force, remote_url, no_cache, dry_run,
    )?;

    // Build vendored/resolved git dependencies and collect their artifacts.
    // For a host tool (ADR 0006), `lockfile` holds the git packages it
    // links, and only those: they are built for the host with it, each in
    // its own host directory, from the checkouts the build found before it
    // started.
    if let Some(lockfile) = lockfile {
        let ven_artifacts = if config.host.is_some() {
            let host = pkg.host.clone();
            build_vendored_dependencies(
                config,
                pkg,
                super::common::topo_sort_packages(&lockfile.packages),
                |dep: &LockedPackage| Ok(host.checkout_of(&dep.name)),
                shell,
                jobs,
                force,
                remote_url,
                no_cache,
                dry_run,
                None,
            )?
        } else {
            build_vendored_dependencies(
                config,
                pkg,
                pkg.packages.packages(lockfile),
                dep_checkout(config, shell, dry_run.is_some()),
                shell,
                jobs,
                force,
                remote_url,
                no_cache,
                dry_run,
                None,
            )?
        };
        dep_artifacts.merge(&ven_artifacts);
    }

    // Generated headers, before anything scans the sources (the root or a
    // path dependency: git dependencies are built elsewhere): the tools its
    // steps run are built for the host first (ADR 0006).
    let target_triple = build_triple(config);
    generate_package_headers(
        &config.manifest,
        &config.root,
        &config.generated_include_dir(),
        &pkg.cfg,
        PackageOrigin::Local,
        shell,
        &Generation {
            host: &pkg.host,
            opts: super::host::HostBuildOptions {
                jobs,
                force,
                remote_url,
                no_cache,
                dry_run,
            },
            build_tools: true,
            target: &target_triple,
            profile: config.profile,
        },
    )?;

    // Discover source files
    let src_dirs = pkg.build.source_dirs(&config.root);
    let sources = runner::discover_build_sources(&config.root, &pkg.build)?;
    let sources = runner::filter_included_sources(&sources);
    // Assembly is listed, not discovered (ADR 0005).
    let assembly = super::common::package_assembly(
        &config.root,
        &config.manifest,
        &pkg.build,
        &manifest_compiler(config),
    )?;

    if sources.is_empty() && assembly.is_empty() {
        // A header-only library: its dependencies are built and its headers
        // generated, and there is nothing to compile or archive, as when it
        // is built as a path dependency.
        if is_header_only_library(config, &pkg.build) {
            shell.status(
                "Finished",
                format!(
                    "{} (header-only: nothing to compile)",
                    config.manifest.package.name
                ),
            );
            return Ok(());
        }
        let dirs: Vec<_> = src_dirs.iter().map(|d| d.display().to_string()).collect();
        return Err(CmodError::BuildFailed {
            reason: format!("no source files found in {}", dirs.join(", ")),
        });
    }

    shell.verbose("Found", format!("{} source files", sources.len()));
    for s in &sources {
        shell.verbose("Source", format!("{}", s.display()));
    }
    for s in &assembly {
        shell.verbose("Assembly", format!("{}", s.display()));
    }
    note_unlisted_assembly(&config.root, &config.manifest, shell)?;

    // Set up the compiler backend (with feature flags as -D defines)
    let (mut backend_cfg, compiler_kind, target) =
        setup_compiler(config, &pkg.build, activated_features);

    // Add dependency include directories as -I flags
    for inc_dir in &dep_artifacts.include_dirs {
        backend_cfg
            .extra_flags
            .push(format!("-I{}", inc_dir.display()));
    }
    // And the defines and flags they pass on (ADR 0008)
    super::common::add_flags(&mut backend_cfg.extra_flags, &dep_artifacts.compile_flags);
    note_masm_flags(&backend_cfg, &compiler_kind, &assembly, shell);
    let backend = cmod_build::compiler::make_backend(compiler_kind, &backend_cfg)?;
    super::common::check_assembler(&config.root, &config.manifest, backend.as_ref(), &assembly)?;
    let build_dir = config.build_dir();

    // A compiler other than the one `[toolchain] version` asks for still
    // builds, with a warning; `cmod toolchain check` fails on it.
    let wants_version = config
        .manifest
        .toolchain
        .as_ref()
        .is_some_and(|tc| tc.version.is_some());
    if wants_version {
        if let Some(problem) = super::toolchain::unmet_version(config, &backend.version()) {
            shell.warn(problem);
        }
    }

    // Build the module graph, scanning with the compile flags
    let scan = SourceScan::for_backend(backend.as_ref(), &build_dir, dry_run.is_none());
    let graph = build_module_graph(&sources, &config.manifest.package.name, scan.as_ref())?;

    // Validate the module graph (imports, cycles, duplicates)
    graph.validate()?;

    if shell.verbosity() == Verbosity::Verbose {
        let order = graph.topological_order()?;
        shell.verbose("Build order", order.join(" -> "));
    }

    // Set up cache
    let cache = ArtifactCache::new(config.cache_dir());

    let build_type = pkg.build.build_type.unwrap_or_default();

    // The standard library module, when it imports it (ADR 0009): once per
    // build, then linked into the programs, never archived.
    if dry_run.is_none() {
        pkg.std.ensure(
            &config.manifest.package.name,
            graph.external_imports.values().flatten(),
            &backend_cfg,
            &backend.kind(),
            shell,
        )?;
    }
    // Its compiles get std's BMIs when it has the build's standard; a
    // program links std's objects whenever the build compiled them
    let std_now = pkg.std.current();
    super::std_module::fit_to_standard(
        &mut dep_artifacts.pcms,
        std_now.as_ref(),
        &backend_cfg.cxx_standard,
    );
    if let Some(std) = std_now {
        if links_programs(build_type) {
            for obj in std.objs {
                if !dep_artifacts.objs.contains(&obj) {
                    dep_artifacts.objs.push(obj);
                }
            }
        }
    }

    // Its own system libraries and frameworks, then its dependencies'
    // (ADR 0007)
    let mut package_link = super::common::link_libs(&pkg.build);
    package_link.merge(&dep_artifacts.link);

    let mut runner = BuildRunner::new(backend, Some(cache))
        .with_jobs(jobs)
        .with_force(force)
        // An instrumented object holds its source's path, which the
        // cache key leaves out: a copy elsewhere would report this one's
        .with_no_cache(no_cache || config.coverage)
        .with_extra_pcm_paths(dep_artifacts.pcms)
        .with_extra_obj_paths(dep_artifacts.objs)
        .with_link_libs(package_link)
        .with_assembly(assembly)
        .with_shell(Arc::new(Shell::new(shell.verbosity())))
        .with_dry_run(dry_run.clone())
        .with_host(config.host.is_some())
        .with_relink(pkg.relink.clone());

    if let Some(remote) = make_remote_cache(config, remote_url, shell) {
        runner = runner.with_remote_cache(remote);
    }

    // Set up distributed build if requested
    if distributed || !workers.is_empty() {
        let worker_endpoints = if workers.is_empty() {
            // Try to read workers from manifest [build.distributed] if available
            Vec::new()
        } else {
            workers.to_vec()
        };

        if !worker_endpoints.is_empty() {
            // Resolve auth token from environment variable if configured in manifest.
            let auth_token = config
                .manifest
                .build
                .as_ref()
                .and_then(|b| b.distributed.as_ref())
                .and_then(|d| d.auth_token_env.as_deref())
                .and_then(|env_name| std::env::var(env_name).ok());

            let dist_config = cmod_build::distributed::DistributedConfig {
                enabled: true,
                workers: worker_endpoints,
                auth_token,
                ..Default::default()
            };
            let pool = cmod_build::distributed::WorkerPool::new(&dist_config);
            match pool.discover_workers() {
                Ok(count) => {
                    shell.status("Workers", format!("{} remote worker(s) available", count));
                    runner = runner.with_worker_pool(pool);
                }
                Err(e) => {
                    shell.warn(format!("distributed build setup failed: {}", e));
                    shell.note("falling back to local build");
                }
            }
        } else {
            shell.warn("--distributed specified but no worker endpoints provided");
            shell.note("use --workers=http://host:port to specify workers");
        }
    }

    if jobs != 1 {
        shell.verbose("Parallelism", format!("{} jobs", runner.effective_jobs()));
    }

    let (output, stats) = runner.build_with_stats(
        &graph,
        &build_dir,
        &target,
        config.profile,
        build_type,
        Some(&config.manifest.package.name),
    )?;

    if dry_run.is_none() {
        print_build_stats(&stats, shell, timings);
        shell.status("Finished", format!("{}", output.display()));
    }
    Ok(())
}

/// Build path dependencies and collect their PCMs, object files, and include dirs.
///
/// For each dependency with `path = "..."` the build uses (`[dependencies]`
/// and the `[target.*.dependencies]` blocks that match its target), load
/// its config, build it, and return the aggregated artifacts for the parent
/// project: the dependency's own and, after them, those of its own path
/// dependencies, transitively, each once. Each is evaluated in `consumer`'s
/// context with its own features (see [`dependency_package`]).
///
/// A dependency is found in one spelling however it is reached
/// ([`super::common::path_dep_dir`]), and built at most once per build in a
/// configuration (`consumer.path_deps`): a package reached through several
/// dependencies compiles once, into one build state. A package that is a
/// path dependency of itself, through others, is skipped where it recurs.
///
/// Also returns the build directory and configuration key of every package
/// the artifacts come from.
#[allow(clippy::too_many_arguments)]
fn build_path_dependencies(
    config: &Config,
    consumer: &super::common::PackageCfg,
    shell: &Shell,
    jobs: usize,
    force: bool,
    remote_url: &Option<String>,
    no_cache: bool,
    dry_run: &Option<Arc<DryRunReport>>,
) -> Result<
    (
        super::common::DepArtifacts,
        Vec<(std::path::PathBuf, String)>,
    ),
    CmodError,
> {
    let mut artifacts = super::common::DepArtifacts::default();
    let mut outputs: Vec<(std::path::PathBuf, String)> = Vec::new();

    // The consumer's context has the build's triple (`build_triple`), so
    // these are the path dependencies the build's walk followed.
    let deps = config.manifest.dependencies_for(&consumer.cfg);
    for (dep_name, dep) in &deps {
        let dep_path = match dep.path() {
            Some(p) => super::common::path_dep_dir(&config.root, p),
            None => continue,
        };

        if !dep_path.join("cmod.toml").exists() {
            continue;
        }

        // Load the dependency's config and propagate the active profile so
        // release builds of the parent produce release path-dep artifacts.
        let mut dep_config = Config::load_package(&dep_path)?;
        // In a workspace member, the dependency's git packages are the
        // workspace's too: a lockfile of its own, a sibling member's from
        // an earlier cmod, is not read (#271).
        if let Some(root) = &config.workspace_root {
            dep_config.join_workspace(root.clone());
        }
        dep_config.profile = config.profile;
        dep_config.coverage = config.coverage;
        dep_config.locked = config.locked;
        dep_config.offline = config.offline;
        // The root's triple, wherever it came from (`--target` or its
        // `[toolchain] target`): the dependency compiles for it, and picks
        // its own target dependencies with it, as the root's walk does.
        dep_config.target = Some(build_triple(config));
        // A host tool's dependencies are built for the host too, each into
        // its own host directory (ADR 0006): a fetched one's outside its
        // checkout. Each is code the tool runs, so it must have been checked
        // (and, fetched, consented to) before the build.
        dep_config.host = config.host.clone();
        dep_config.host_cxx = config.host_cxx.clone();
        dep_config.host_scan_deps = config.host_scan_deps.clone();
        if config.host.is_some() {
            consumer.host.check_may_run(dep_name, &dep_path, true)?;
            dep_config.host_dir = consumer.host.fetched_host_dir(&dep_path)?;
        }
        use_root_compiler(&mut dep_config, config, dep_name, shell);
        let dep_pkg = dependency_package(&dep_config, config, consumer, dep_name, shell)?;

        // Built already in this configuration: through another dependency,
        // or by an earlier package of the build.
        let key = format!(
            "{:?}",
            (
                &dep_path,
                &dep_config.host_dir,
                &dep_config.target,
                dep_config.profile,
                &dep_pkg.cfg,
                &dep_pkg.build,
            )
        );
        if let Some((built, from)) = consumer.path_deps.get(&key) {
            artifacts.merge(&built);
            outputs.extend(from);
            continue;
        }
        if !consumer.path_deps.enter(&dep_path) {
            shell.verbose(
                "Skipping",
                format!(
                    "path dependency {} ({}): it is a path dependency of itself",
                    dep_name,
                    dep_path.display()
                ),
            );
            continue;
        }

        shell.verbose(
            "Building",
            format!("path dependency: {} ({})", dep_name, dep_path.display()),
        );
        let mut own = super::common::DepArtifacts::default();

        // Collect include directories from the dependency, generated
        // headers' first
        own.include_dirs
            .extend(super::common::exported_include_dirs(
                &dep_config,
                &dep_pkg.build,
            ));
        // What it needs linked into its consumers' links (ADR 0007), even
        // with nothing to compile
        own.link = super::common::link_libs(&dep_pkg.build);
        // And the defines and flags it passes to them (ADR 0008)
        own.compile_flags = super::common::public_flags(&dep_config, &dep_pkg.build);

        // Load the path dep's own lockfile so its git dependencies get built.
        // A host tool links its git packages itself (`build_module`).
        let dep_lockfile = if dep_config.lockfile_path.exists() && config.host.is_none() {
            Some(Lockfile::load(&dep_config.lockfile_path)?)
        } else {
            None
        };

        // Check if the dependency has compilable sources; header-only deps
        // provide only include dirs and should not be passed to build_module().
        let dep_sources =
            runner::discover_build_sources(&dep_config.root, &dep_pkg.build).unwrap_or_default();
        let dep_assembly = super::common::package_assembly(
            &dep_config.root,
            &dep_config.manifest,
            &dep_pkg.build,
            &manifest_compiler(&dep_config),
        )?;

        if !dep_sources.is_empty() || !dep_assembly.is_empty() {
            // Recursively build the dependency (handles nested path deps)
            build_module(
                &dep_config,
                &dep_pkg,
                shell,
                jobs,
                force,
                remote_url,
                false,
                &[],
                no_cache,
                false,
                &[],
                dep_lockfile.as_ref(),
                dry_run,
            )?;
        } else {
            // A header-only package can still generate headers (build_module
            // generates those of the others).
            let dep_triple = build_triple(&dep_config);
            generate_package_headers(
                &dep_config.manifest,
                &dep_config.root,
                &dep_config.generated_include_dir(),
                &dep_pkg.cfg,
                PackageOrigin::Local,
                shell,
                &Generation {
                    host: &dep_pkg.host,
                    opts: super::host::HostBuildOptions {
                        jobs,
                        force,
                        remote_url,
                        no_cache,
                        dry_run,
                    },
                    build_tools: true,
                    target: &dep_triple,
                    profile: dep_config.profile,
                },
            )?;
            shell.verbose(
                "Skipping",
                format!("header-only path dep: {} (no sources)", dep_name),
            );
        }

        // Collect BMI files, named with the extension of the compiler that
        // built them
        let dep_build_dir = dep_config.build_dir();
        let (backend_cfg, compiler_kind, _) = setup_compiler(&dep_config, &dep_pkg.build, &[]);
        let bmi_ext =
            cmod_build::compiler::make_backend(compiler_kind, &backend_cfg)?.bmi_extension();
        own.pcms.extend(super::common::collect_module_bmis(
            &dep_build_dir.join("pcm"),
            &dep_sources,
            bmi_ext,
        ));

        // Prefer .a archives over individual .o files, to avoid duplicate
        // symbols from stale path-encoded objects.
        own.objs
            .extend(super::common::linkable_artifacts(&dep_build_dir));

        // What the dependency's own path dependencies give a package that
        // uses it: their headers, modules and archives. Building it built
        // them, so this finds each built; a package without sources has
        // them built here.
        consumer.path_deps.built_into(&dep_build_dir, &key);
        let (nested, mut from) = build_path_dependencies(
            &dep_config,
            &dep_pkg,
            shell,
            jobs,
            force,
            remote_url,
            no_cache,
            dry_run,
        )?;
        own.merge(&nested);
        from.insert(0, (dep_build_dir.clone(), key.clone()));
        consumer.path_deps.leave(&dep_path);
        consumer.path_deps.insert(key, own.clone(), from.clone());
        artifacts.merge(&own);
        outputs.extend(from);
    }

    if !artifacts.pcms.is_empty() || !artifacts.objs.is_empty() {
        shell.verbose(
            "Path deps",
            format!(
                "{} PCMs, {} objects/libs, {} include dirs",
                artifacts.pcms.len(),
                artifacts.objs.len(),
                artifacts.include_dirs.len()
            ),
        );
    }

    Ok((artifacts, outputs))
}

/// Git packages a build already made, which [`build_vendored_dependencies`]
/// is not given again but whose artifacts the packages it builds use:
/// `cmod test`'s regular dependencies, for its dev-dependencies (#256).
pub(crate) struct Prebuilt {
    /// Their artifacts, as `cmod test` collected them.
    pub artifacts: super::common::DepArtifacts,
    /// Their names in the lockfile.
    pub names: BTreeSet<String>,
}

/// Build vendored/resolved git dependencies and collect their artifacts.
///
/// Iterates over `packages`, in topological order (so transitive deps are
/// built first): for a build for the target, the lockfile packages it uses
/// ([`super::common::BuildPackages::packages`]); for a host tool (ADR
/// 0006), the git packages it links. Each git dependency is located on
/// disk (where the build's walk found it, or else with `find`: in
/// `vendor/` or `build/deps/`), built, and its PCMs, object files and
/// include directories accumulated. Each is evaluated in `consumer`'s
/// context with its own features (see [`dependency_package`]). For a host
/// tool each is built for the host, into its own host directory outside its
/// checkout ([`super::host::HostBuilds::fetched_host_dir`]), and only once
/// the check before the build consented to it.
#[allow(clippy::too_many_arguments)]
fn build_vendored_dependencies(
    config: &Config,
    consumer: &super::common::PackageCfg,
    packages: Vec<&LockedPackage>,
    find: impl Fn(&LockedPackage) -> Result<Option<std::path::PathBuf>, CmodError>,
    shell: &Shell,
    jobs: usize,
    force: bool,
    remote_url: &Option<String>,
    no_cache: bool,
    dry_run: &Option<Arc<DryRunReport>>,
    prebuilt: Option<&Prebuilt>,
) -> Result<super::common::DepArtifacts, CmodError> {
    let mut artifacts = prebuilt.map(|p| p.artifacts.clone()).unwrap_or_default();
    // Each package's public defines and flags with those of the packages it
    // depends on, transitively (ADR 0008). Packages come dependencies first,
    // so a package's dependencies are here before it is.
    let mut public_of: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    // A package already built passes on what all of them do
    if let Some(p) = prebuilt {
        for name in &p.names {
            public_of.insert(name.clone(), p.artifacts.compile_flags.clone());
        }
    }

    // Find (or fetch, with `find`) a dependency on disk. A dry run only
    // looks: a missing or stale checkout is reported, never cloned or
    // removed.
    for pkg in packages {
        // Only handle git-sourced dependencies
        if pkg.source.as_deref() != Some("git") {
            continue;
        }

        // Where the walk found it, so a vendored copy is verified once.
        let found = consumer.packages.checkout(config, pkg, || find(pkg))?;
        let dep_dir = if let Some(report) = dry_run {
            match found {
                Some(d) => d,
                // Path dependencies are built from their own directory, not
                // fetched; the build skips them here too.
                None if !super::common::is_fetched(pkg) => continue,
                None => {
                    report.push(cmod_build::runner::DryRunEntry {
                        node_id: pkg.name.clone(),
                        kind: cmod_core::types::NodeKind::Link,
                        module: None,
                        source: None,
                        outputs: vec![],
                        reason: Some(cmod_build::incremental::RebuildReason::DependencyNotFetched),
                        host: config.host.is_some(),
                    });
                    continue;
                }
            }
        } else {
            match found {
                Some(d) => d,
                None => continue,
            }
        };

        shell.verbose(
            "Building",
            format!("dependency: {} ({})", pkg.name, dep_dir.display()),
        );

        let mut dep_config = Config::load_package(&dep_dir)?;
        dep_config.profile = config.profile;
        // The root's triple, as for path dependencies.
        dep_config.target = Some(build_triple(config));
        // Linked into a host tool (ADR 0006): built for the host, outside
        // its checkout, once checked as part of the tool's host closure.
        if config.host.is_some() {
            consumer.host.check_may_run(&pkg.name, &dep_dir, true)?;
            dep_config.host = config.host.clone();
            dep_config.host_cxx = config.host_cxx.clone();
            dep_config.host_scan_deps = config.host_scan_deps.clone();
            dep_config.host_dir = consumer.host.fetched_host_dir(&dep_dir)?;
        }
        use_root_compiler(&mut dep_config, config, &pkg.name, shell);
        let dep_pkg = dependency_package(&dep_config, config, consumer, &pkg.name, shell)?;

        // Auto-detect include directories for this dependency. Its
        // consumers also get its generated include directory, first; its
        // own compile has that from `setup_compiler`.
        let inc_dirs = super::common::detect_include_dirs(&dep_dir, &dep_pkg.build);
        let own_gen = dep_config
            .manifest
            .has_generate()
            .then(|| dep_config.generated_include_dir());
        artifacts.include_dirs.extend(own_gen.iter().cloned());
        artifacts.include_dirs.extend(inc_dirs.clone());
        // What it needs linked into its consumers' links (ADR 0007), even
        // with nothing to compile
        artifacts
            .link
            .merge(&super::common::link_libs(&dep_pkg.build));
        // And the defines and flags it passes to them (ADR 0008): its own,
        // then those of the packages it uses. Its own compile gets these,
        // not those of other packages that happen to be built before it.
        // The lock's edges are the union of the package's target blocks:
        // only those it declares for this build's target pass theirs on
        // (#233).
        let declared = dep_config.manifest.dependencies_for(&dep_pkg.cfg);
        let mut public = super::common::public_flags(&dep_config, &dep_pkg.build);
        for dep in pkg.deps.iter().filter(|d| declared.contains_key(*d)) {
            if let Some(flags) = public_of.get(dep) {
                super::common::add_flags(&mut public, flags);
            }
        }
        super::common::add_flags(&mut artifacts.compile_flags, &public);
        public_of.insert(pkg.name.clone(), public.clone());

        // Generated headers, before anything scans the sources (a package
        // without sources can still generate headers its consumers use).
        // Its tool steps run only with the root's consent (ADR 0006
        // section 9), which the check before the build gave. In its
        // checkout's build/, no directory may be a link; a host build's
        // outputs are under the root's build/host/ instead.
        let dep_triple = build_triple(&dep_config);
        let origin = if dep_config.host_dir.is_some() {
            PackageOrigin::Local
        } else {
            PackageOrigin::Fetched
        };
        generate_package_headers(
            &dep_config.manifest,
            &dep_config.root,
            &dep_config.generated_include_dir(),
            &dep_pkg.cfg,
            origin,
            shell,
            &Generation {
                host: &dep_pkg.host,
                opts: super::host::HostBuildOptions {
                    jobs,
                    force,
                    remote_url,
                    no_cache,
                    dry_run,
                },
                build_tools: true,
                target: &dep_triple,
                profile: dep_config.profile,
            },
        )?;

        // Discover source files in the dependency
        let sources = runner::discover_build_sources(&dep_config.root, &dep_pkg.build)?;

        // Filter out source files that are #include'd by module interface files
        // to avoid duplicate compilation and link-time symbol conflicts.
        let sources = runner::filter_included_sources(&sources);
        // The assembly its manifest lists, and no other (ADR 0005).
        let assembly = super::common::package_assembly(
            &dep_config.root,
            &dep_config.manifest,
            &dep_pkg.build,
            &manifest_compiler(&dep_config),
        )?;
        note_unlisted_assembly(&dep_config.root, &dep_config.manifest, shell)?;

        if sources.is_empty() && assembly.is_empty() {
            shell.warn(format!(
                "no source files for dependency {}, skipping",
                pkg.name
            ));
            continue;
        }

        shell.verbose(
            "Found",
            format!("{} sources in {}", sources.len(), pkg.name),
        );

        // Set up compiler from the dependency's toolchain config, which now
        // names the root's compiler
        let (mut backend_cfg, compiler_kind, target) =
            setup_compiler(&dep_config, &dep_pkg.build, &[]);

        // Add auto-detected include dirs to the dep's own compiler flags
        for inc_dir in &inc_dirs {
            backend_cfg
                .extra_flags
                .push(format!("-I{}", inc_dir.display()));
        }

        // Also add include dirs from already-processed deps (transitive)
        for inc_dir in &artifacts.include_dirs {
            if !inc_dirs.contains(inc_dir) && own_gen.as_ref() != Some(inc_dir) {
                backend_cfg
                    .extra_flags
                    .push(format!("-I{}", inc_dir.display()));
            }
        }
        // And the defines and flags of the packages it uses, its own
        // included (ADR 0008)
        super::common::add_flags(&mut backend_cfg.extra_flags, &public);
        let backend = cmod_build::compiler::make_backend(compiler_kind, &backend_cfg)?;
        super::common::check_assembler(
            &dep_config.root,
            &dep_config.manifest,
            backend.as_ref(),
            &assembly,
        )?;
        let bmi_ext = backend.bmi_extension();
        let build_dir = dep_config.build_dir();

        // Build the module graph for this dependency
        let scan = SourceScan::for_backend(backend.as_ref(), &build_dir, dry_run.is_none());
        let graph = build_module_graph(&sources, &dep_config.manifest.package.name, scan.as_ref())?;
        graph.validate()?;

        // The build's standard library module, when it imports it (ADR
        // 0009); the packages after it, and the root, get it too.
        if dry_run.is_none() {
            consumer.std.ensure(
                &dep_config.manifest.package.name,
                graph.external_imports.values().flatten(),
                &backend_cfg,
                &backend.kind(),
                shell,
            )?;
        }
        let std_now = consumer.std.current();
        if let Some(std) = &std_now {
            artifacts.pcms.extend(std.bmis.clone());
        }
        // This package's compiles get std's BMIs only with the build's
        // standard, whatever was built before it
        let mut dep_pcms = artifacts.pcms.clone();
        super::std_module::fit_to_standard(
            &mut dep_pcms,
            std_now.as_ref(),
            &backend_cfg.cxx_standard,
        );

        // Set up cache
        let cache = ArtifactCache::new(dep_config.cache_dir());
        let build_type = dep_pkg.build.build_type.unwrap_or_default();

        // Object file names encode the full source path, so a checkout that
        // moved leaves stale .o files behind. The runner prunes outputs the
        // plan does not produce before building (BuildPlan::prune_stale_outputs),
        // so the obj/ listing below only sees this build's objects, and
        // unchanged dependency objects stay up to date.

        // Build with accumulated PCMs from already-built dependencies.
        // Only pass .o files (not .a archives) as extra objects for intermediate
        // dep builds — static lib archives should not be nested inside each other.
        let mut extra_objs: Vec<_> = artifacts
            .objs
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) != Some("a"))
            .cloned()
            .collect();
        // A fetched program or shared library links the std module too
        if let (Some(std), true) = (&std_now, links_programs(build_type)) {
            extra_objs.extend(std.objs.iter().cloned());
        }
        let mut runner = BuildRunner::new(backend, Some(cache))
            .with_jobs(jobs)
            .with_force(force)
            .with_no_cache(no_cache)
            .with_extra_pcm_paths(dep_pcms)
            .with_extra_obj_paths(extra_objs)
            .with_link_libs(artifacts.link.clone())
            .with_assembly(assembly)
            .with_shell(Arc::new(Shell::new(shell.verbosity())))
            .with_dry_run(dry_run.clone())
            .with_host(dep_config.host.is_some());

        if let Some(remote) = make_remote_cache(config, remote_url, shell) {
            runner = runner.with_remote_cache(remote);
        }

        runner.build_with_stats(
            &graph,
            &build_dir,
            &target,
            dep_config.profile,
            build_type,
            Some(&dep_config.manifest.package.name),
        )?;

        // Collect BMI files from the built dependency
        artifacts.pcms.extend(super::common::collect_module_bmis(
            &build_dir.join("pcm"),
            &sources,
            bmi_ext,
        ));

        // Collect linkable artifacts: prefer .a archives over individual .o files
        artifacts
            .objs
            .extend(super::common::linkable_artifacts(&build_dir));

        shell.verbose(
            "Built",
            format!(
                "{} ({} PCMs, {} objects/libs total)",
                pkg.name,
                artifacts.pcms.len(),
                artifacts.objs.len()
            ),
        );
    }

    if !artifacts.pcms.is_empty() || !artifacts.objs.is_empty() {
        shell.verbose(
            "Git deps",
            format!(
                "{} PCMs, {} objects/libs, {} include dirs",
                artifacts.pcms.len(),
                artifacts.objs.len(),
                artifacts.include_dirs.len()
            ),
        );
    }

    Ok(artifacts)
}

/// The system libraries and frameworks a workspace member links (ADR 0007):
/// its own, then those of the members it depends on (`transitive_deps`),
/// whether or not they compile anything, then the git dependencies'.
fn member_link_libs(
    root: &super::common::PackageCfg,
    ws: &WorkspaceManager,
    member: &cmod_workspace::workspace::WorkspaceMember,
    transitive_deps: &[String],
    git: &cmod_build::compiler::LinkLibs,
) -> Result<cmod_build::compiler::LinkLibs, CmodError> {
    let libs_of = |m: &cmod_workspace::workspace::WorkspaceMember| {
        m.manifest
            .effective_build(&root.member_cfg(&m.path, &m.manifest))
            .map(|build| super::common::link_libs(&build))
    };
    let mut link = libs_of(member)?;
    for name in transitive_deps {
        if let Some(dep) = ws.members.iter().find(|m| &m.name == name) {
            link.merge(&libs_of(dep)?);
        }
    }
    link.merge(git);
    Ok(link)
}

/// What a workspace member is built from, as `cmod build` sees it:
/// shared by the build and `cmod compile-commands`.
pub(crate) struct MemberBuild {
    pub sources: Vec<std::path::PathBuf>,
    /// Its assembly sources (ADR 0005).
    pub assembly: Vec<std::path::PathBuf>,
    pub backend_cfg: BackendConfig,
    pub compiler_kind: Compiler,
    pub target: String,
    pub build_dir: std::path::PathBuf,
    pub build_type: cmod_core::types::BuildType,
    /// Workspace members it depends on, directly or not, sorted: the
    /// order reaches its link command.
    pub transitive_deps: Vec<String>,
    /// Include directories it offers the members that depend on it: its
    /// generated include directory when it has `[[generate]]` entries, then
    /// its `include/` and the folded `[build] include_dirs` that exist.
    pub include_dirs: Vec<std::path::PathBuf>,
}

/// The sources and compiler configuration of `member`, or `None` when it
/// has no sources. `root` is the workspace root's context and folded
/// `[build]`; the member's own `[target.*.build]` blocks are evaluated in
/// that context with the member's features
/// ([`super::common::PackageCfg::member_cfg`]: its defaults and what the
/// members depending on it ask for). `git` are the git dependencies'
/// artifacts, whose include directories and public flags (ADR 0008) its
/// compiles get; `upstream_include_dirs` the include
/// directories of the members already set up
/// ([`MemberBuild::include_dirs`]).
///
/// The member's `[[generate]]` headers are generated first, in the same
/// context, even when it has no sources (see [`generate_package_headers`];
/// a dry run only reports them).
#[allow(clippy::too_many_arguments)]
pub(crate) fn member_build(
    config: &Config,
    root: &super::common::PackageCfg,
    ws: &WorkspaceManager,
    member: &cmod_workspace::workspace::WorkspaceMember,
    git: &super::common::DepArtifacts,
    upstream_include_dirs: &std::collections::HashMap<String, Vec<std::path::PathBuf>>,
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<Option<MemberBuild>, CmodError> {
    let member_cfg = root.member_cfg(&member.path, &member.manifest);
    generate_package_headers(
        &member.manifest,
        &member.path,
        &cmod_core::manifest::generated_include_dir(&member.path, config.profile),
        &member_cfg,
        PackageOrigin::Local,
        shell,
        gen,
    )?;
    let build = super::common::package_build(&member.manifest, &member_cfg, shell)?;
    let sources = runner::discover_build_sources(&member.path, &build)?;
    let sources = runner::filter_included_sources(&sources);
    let (mut backend_cfg, compiler_kind, target) = setup_compiler(config, &root.build, &[]);
    let assembly =
        super::common::package_assembly(&member.path, &member.manifest, &build, &compiler_kind)?;
    note_unlisted_assembly(&member.path, &member.manifest, shell)?;
    if sources.is_empty() && assembly.is_empty() {
        return Ok(None);
    }

    // Sorted: the order sets the link command, and with it the link key.
    let mut transitive_deps: Vec<String> = ws
        .transitive_member_deps(&member.name)
        .into_iter()
        .collect();
    transitive_deps.sort();

    // Generated headers first: the member's own, then those of the members
    // it depends on, ahead of every checked-in include directory (the
    // workspace root's, which `setup_compiler` added, included), so a stale
    // copy anywhere on the path cannot shadow one (ADR 0003).
    let member_gen =
        super::common::generated_include(&member.path, &member.manifest, config.profile);
    let upstream_gen = transitive_deps.iter().filter_map(|name| {
        let dep = ws.members.iter().find(|m| &m.name == name)?;
        super::common::generated_include(&dep.path, &dep.manifest, config.profile)
    });
    let mut gen_flags: Vec<String> = Vec::new();
    for gen in member_gen.iter().cloned().chain(upstream_gen) {
        let flag = format!("-I{}", gen.display());
        if !gen_flags.contains(&flag) {
            gen_flags.push(flag);
        }
    }
    backend_cfg.extra_flags.retain(|f| !gen_flags.contains(f));
    backend_cfg.extra_flags.splice(0..0, gen_flags);

    // Member-specific include dirs and extra flags from its [build] section
    for dir in &build.include_dirs {
        let abs = member.path.join(dir);
        backend_cfg.extra_flags.push(format!("-I{}", abs.display()));
    }
    backend_cfg.extra_flags.extend(build.extra_flags.clone());
    if wants_pic(&build) && pic_capable(config) {
        add_pic_flag(&mut backend_cfg.extra_flags);
    }

    // Auto-detect include/ directory for this member
    let member_include = member.path.join("include");
    if member_include.is_dir() {
        let flag = format!("-I{}", member_include.display());
        if !backend_cfg.extra_flags.contains(&flag) {
            backend_cfg.extra_flags.push(flag);
        }
    }

    for inc_dir in &git.include_dirs {
        backend_cfg
            .extra_flags
            .push(format!("-I{}", inc_dir.display()));
    }

    for dep_name in &transitive_deps {
        for inc_dir in upstream_include_dirs.get(dep_name).into_iter().flatten() {
            let flag = format!("-I{}", inc_dir.display());
            if !backend_cfg.extra_flags.contains(&flag) {
                backend_cfg.extra_flags.push(flag);
            }
        }
    }

    // Public defines and flags (ADR 0008): its own, then those of the
    // members it depends on, then the git dependencies'.
    let mut public = build.public_compile_flags(&compiler_kind);
    for dep_name in &transitive_deps {
        if let Some(dep) = ws.members.iter().find(|m| &m.name == dep_name) {
            let dep_build = dep
                .manifest
                .effective_build(&root.member_cfg(&dep.path, &dep.manifest))?;
            super::common::add_flags(&mut public, &dep_build.public_compile_flags(&compiler_kind));
        }
    }
    super::common::add_flags(&mut public, &git.compile_flags);
    super::common::add_flags(&mut backend_cfg.extra_flags, &public);

    let mut include_dirs: Vec<std::path::PathBuf> = member_gen.into_iter().collect();
    if member_include.is_dir() {
        include_dirs.push(member_include);
    }
    for dir in &build.include_dirs {
        let abs = member.path.join(dir);
        if abs.is_dir() && !include_dirs.contains(&abs) {
            include_dirs.push(abs);
        }
    }

    Ok(Some(MemberBuild {
        sources,
        assembly,
        backend_cfg,
        compiler_kind,
        target,
        build_dir: config.build_dir().join(&member.name),
        build_type: build.build_type.unwrap_or_default(),
        transitive_deps,
        include_dirs,
    }))
}

/// Build all members of a workspace. `cfg` is the build's context: the
/// root's and the git dependencies' blocks are evaluated in it, and each
/// member's in it with the member's own features.
#[allow(clippy::too_many_arguments)]
fn build_workspace(
    config: &Config,
    cfg: &CfgContext,
    shell: &Shell,
    jobs: usize,
    force: bool,
    remote_url: &Option<String>,
    timings: bool,
    no_cache: bool,
    dry_run: &Option<Arc<DryRunReport>>,
) -> Result<(), CmodError> {
    let ws = WorkspaceManager::load(&config.root)?;
    // The root's notes were printed when it was loaded.
    for member in ws.members.iter().filter(|m| m.path != config.root) {
        let path = member.path.join("cmod.toml");
        super::common::warn_cfg(shell, &member.manifest, &path);
        super::common::warn_optimization_override(shell, &member.manifest, &path, config.profile);
    }

    shell.status(
        if dry_run.is_some() {
            "Checking"
        } else {
            "Building"
        },
        format!(
            "workspace ({} members, {})",
            ws.members.len(),
            match config.profile {
                Profile::Debug => "debug",
                Profile::Release => "release",
            }
        ),
    );
    // Ensure dependencies are resolved
    let lockfile = resolved_lockfile(config, shell, dry_run.is_some())?;

    // The root in the build's context, the packages the members and the
    // root use (one walk, which fetches those and only those) and the
    // features of every member and dependency.
    let root = super::common::PackageCfg::root(
        config,
        cfg.clone(),
        Some(&lockfile),
        dep_checkout(config, shell, dry_run.is_some()),
        shell,
        super::common::MissingConsent::Fail,
    )?;

    // Build external git dependencies first: every package a member uses,
    // once. Each member then gets the artifacts of those its own walk
    // reaches, as a build inside it would (#278).
    if !lockfile.packages.is_empty() {
        build_vendored_dependencies(
            config,
            &root,
            root.packages.packages(&lockfile),
            dep_checkout(config, shell, dry_run.is_some()),
            shell,
            jobs,
            force,
            remote_url,
            no_cache,
            dry_run,
            None,
        )?;
    }
    let (root_backend_cfg, root_compiler, _) = setup_compiler(config, &root.build, &[]);
    let bmi_ext = cmod_build::compiler::make_backend(root_compiler, &root_backend_cfg)?
        .bmi_extension()
        .to_string();

    // Build members in topological order so dependencies are built first
    let ordered_members = ws.build_order()?;

    // How members and the root generate headers: the tools their steps
    // run are built for the host first (ADR 0006).
    let triple = build_triple(config);
    let gen = Generation {
        host: &root.host,
        opts: super::host::HostBuildOptions {
            jobs,
            force,
            remote_url,
            no_cache,
            dry_run,
        },
        build_tools: true,
        target: &triple,
        profile: config.profile,
    };

    // The root's `[build]` reaches every member (`setup_compiler`), and so
    // does its generated include directory: generate the root's headers
    // here unless it is a member, which generates its own.
    if !ws.members.iter().any(|m| m.path == config.root) {
        generate_package_headers(
            &config.manifest,
            &config.root,
            &config.generated_include_dir(),
            &root.cfg,
            PackageOrigin::Local,
            shell,
            &gen,
        )?;
    }

    // Per-member PCM and object paths, keyed by member name.
    // This allows each member to receive only the artifacts from its
    // transitive dependency chain, not from unrelated members.
    let mut member_pcm_paths: std::collections::HashMap<
        String,
        std::collections::HashMap<String, std::path::PathBuf>,
    > = std::collections::HashMap::new();
    let mut member_obj_paths: std::collections::HashMap<String, Vec<std::path::PathBuf>> =
        std::collections::HashMap::new();
    let mut member_include_dirs: std::collections::HashMap<String, Vec<std::path::PathBuf>> =
        std::collections::HashMap::new();
    let mut failed = Vec::new();

    for member in &ordered_members {
        shell.status(
            if dry_run.is_some() {
                "Checking"
            } else {
                "Compiling"
            },
            &member.name,
        );

        // The git packages this member uses (#278), as built above
        let member_pkg = root.for_member(&member.path, &member.manifest, Some(&lockfile), false)?;
        let git_dep_artifacts =
            super::common::collect_dep_artifacts(config, &member_pkg, &lockfile, &bmi_ext)?;

        let Some(MemberBuild {
            sources,
            assembly,
            backend_cfg,
            compiler_kind,
            target,
            build_dir,
            build_type,
            transitive_deps,
            include_dirs,
        }) = member_build(
            config,
            &root,
            &ws,
            member,
            &git_dep_artifacts,
            &member_include_dirs,
            shell,
            &gen,
        )?
        else {
            shell.verbose("Skipping", format!("{} (no source files)", member.name));
            continue;
        };

        let cache = ArtifactCache::new(config.cache_dir());

        // Start with git dep artifacts, then layer workspace member deps on top
        let mut extra_pcms: std::collections::HashMap<String, std::path::PathBuf> =
            git_dep_artifacts.pcms.clone();
        let mut extra_objs: Vec<std::path::PathBuf> = git_dep_artifacts.objs.clone();
        for dep_name in &transitive_deps {
            if let Some(dep_pcms) = member_pcm_paths.get(dep_name) {
                extra_pcms.extend(dep_pcms.clone());
            }
            if let Some(dep_objs) = member_obj_paths.get(dep_name) {
                extra_objs.extend(dep_objs.clone());
            }
        }

        if !transitive_deps.is_empty() {
            let dep_list: Vec<&String> = transitive_deps.iter().collect();
            shell.verbose(
                "Upstream",
                format!(
                    "{} ({} PCMs, {} objects)",
                    dep_list
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    extra_pcms.len(),
                    extra_objs.len(),
                ),
            );
        }

        let backend = cmod_build::compiler::make_backend(compiler_kind, &backend_cfg)?;
        super::common::check_assembler(
            &member.path,
            &member.manifest,
            backend.as_ref(),
            &assembly,
        )?;
        let bmi_ext = backend.bmi_extension();
        let scan = SourceScan::for_backend(backend.as_ref(), &build_dir, dry_run.is_none());
        let graph = build_module_graph(&sources, &member.name, scan.as_ref())?;
        graph.validate()?;
        // The build's standard library module (ADR 0009), and its objects
        // in the members that link
        if dry_run.is_none() {
            root.std.ensure(
                &member.name,
                graph.external_imports.values().flatten(),
                &backend_cfg,
                &backend.kind(),
                shell,
            )?;
        }
        let std_now = root.std.current();
        super::std_module::fit_to_standard(
            &mut extra_pcms,
            std_now.as_ref(),
            &backend_cfg.cxx_standard,
        );
        if let (Some(std), true) = (std_now, links_programs(build_type)) {
            extra_objs.extend(std.objs);
        }
        let mut runner_instance = BuildRunner::new(backend, Some(cache))
            .with_jobs(jobs)
            .with_force(force)
            // An instrumented object holds its source's path, which the
            // cache key leaves out: a copy elsewhere would report this one's
            .with_no_cache(no_cache || config.coverage)
            .with_extra_pcm_paths(extra_pcms)
            .with_extra_obj_paths(extra_objs)
            .with_assembly(assembly)
            .with_shell(Arc::new(Shell::new(shell.verbosity())))
            .with_dry_run(dry_run.clone());
        if let Some(remote) = make_remote_cache(config, remote_url, shell) {
            runner_instance = runner_instance.with_remote_cache(remote);
        }
        runner_instance = runner_instance.with_link_libs(member_link_libs(
            &root,
            &ws,
            member,
            &transitive_deps,
            &git_dep_artifacts.link,
        )?);
        match runner_instance.build_with_stats(
            &graph,
            &build_dir,
            &target,
            config.profile,
            build_type,
            Some(&member.name),
        ) {
            Ok((output, stats)) => {
                if dry_run.is_none() {
                    print_build_stats(&stats, shell, timings);
                    shell.verbose("Built", format!("{}", output.display()));
                }

                // Collect BMI files from this member for downstream members
                let this_pcms =
                    super::common::collect_module_bmis(&build_dir.join("pcm"), &sources, bmi_ext);
                member_pcm_paths.insert(member.name.clone(), this_pcms);

                // Collect object files from this member for downstream linking
                let this_objs = super::common::files_with_extension(&build_dir.join("obj"), "o");
                member_obj_paths.insert(member.name.clone(), this_objs);

                // Store include dirs from this member for downstream members
                member_include_dirs.insert(member.name.clone(), include_dirs);
            }
            Err(e) => {
                shell.error(format!("{}: {}", member.name, e));
                failed.push(member.name.clone());
            }
        }
    }

    if !failed.is_empty() {
        return Err(CmodError::BuildFailed {
            reason: format!("workspace build failed for members: {}", failed.join(", ")),
        });
    }

    if dry_run.is_none() {
        shell.status("Finished", "workspace build complete");
    }
    Ok(())
}

/// Build a ModuleGraph from discovered source files.
///
/// Imports come from `scan` when given, otherwise from the source text.
pub(crate) fn build_module_graph(
    sources: &[std::path::PathBuf],
    package_name: &str,
    scan: Option<&SourceScan>,
) -> Result<ModuleGraph, CmodError> {
    let mut graph = ModuleGraph::new();

    let all_imports = scan_imports(sources, scan)?;

    for (source, imports) in sources.iter().zip(all_imports) {
        let kind = runner::classify_source(source)?;
        let module_name = runner::extract_module_name(source)?.unwrap_or_else(|| {
            source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string()
        });

        // Extract partition ownership for partition units
        let partition_of = runner::extract_partition_owner(source)?;

        // Resolve relative partition imports (`:foo`) to fully-qualified names
        // (e.g., `module_name:foo`). This is needed because `export import :vec2;`
        // inside module `local.geometry` should resolve to `local.geometry:vec2`.
        // A scanner lists an implementation unit's own module (`module m;`
        // requires `m`). The graph already orders implementation units
        // after their interface, so that is not an edge. Only there: a
        // non-module TU is named after its file, and `math.cpp` importing
        // `math` is a real edge.
        let is_impl_unit = kind == cmod_core::types::ModuleUnitKind::ImplementationUnit;
        let imports = imports
            .into_iter()
            .map(|imp| {
                if let Some(part) = imp.strip_prefix(':') {
                    format!("{}:{}", module_name, part)
                } else {
                    imp
                }
            })
            .filter(|imp| !(is_impl_unit && *imp == module_name))
            .collect();

        // Use source path as unique node ID to support multi-TU modules
        let node_id = source.display().to_string();

        graph.add_node(ModuleNode {
            id: node_id,
            name: module_name,
            kind,
            source: source.clone(),
            package: package_name.to_string(),
            imports,
            partition_of,
        });
    }

    // Filter imports to only include modules that exist in the graph.
    // Use logical module names (not node IDs) for the filter. The others
    // come from dependencies: kept aside so their BMIs count as inputs.
    let known_modules = graph.module_names();
    for node in graph.nodes.values_mut() {
        let (internal, external): (Vec<String>, Vec<String>) = std::mem::take(&mut node.imports)
            .into_iter()
            .partition(|imp| known_modules.contains(imp));
        node.imports = internal;
        if !external.is_empty() {
            graph.external_imports.insert(node.id.clone(), external);
        }
    }

    Ok(graph)
}

/// How `build_module_graph` scans a package: the backend's P1689 scanner
/// (`clang-scan-deps`, or `g++ -fdeps-*` from GCC 14), run with the command
/// line the package compiles with, so include paths and macros decide which
/// `import`s count. Each source's result is kept with the headers the scan
/// read, and reused while the source, the command and those headers are
/// unchanged.
pub(crate) struct SourceScan<'a> {
    backend: &'a dyn cmod_build::compiler::CompilerBackend,
    /// The compiler's version: an in-place upgrade can change predefined
    /// macros, and with them which imports count.
    compiler_version: String,
    /// Where results are kept between builds.
    state_path: std::path::PathBuf,
    /// Save results: false for dry runs, which write nothing.
    persist: bool,
}

/// Results of `SourceScan`, in the build directory.
const SCAN_STATE_FILE: &str = ".cmod-scan-state.json";

impl<'a> SourceScan<'a> {
    /// The scan for packages built by `backend`, or `None` (source-text
    /// extraction) when the backend has no scanner or it cannot be run.
    pub(crate) fn for_backend(
        backend: &'a dyn cmod_build::compiler::CompilerBackend,
        build_dir: &std::path::Path,
        persist: bool,
    ) -> Option<Self> {
        let probe = backend.scan_command(
            std::path::Path::new("probe.cpp"),
            std::path::Path::new("probe.d"),
            false,
        )?;
        let runs = std::process::Command::new(probe.command.get_program())
            .args(backend.scan_probe_args())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        runs.then(|| SourceScan {
            backend,
            compiler_version: backend.version(),
            state_path: build_dir.join(SCAN_STATE_FILE),
            persist,
        })
    }

    /// What a scan of `source` depends on, apart from headers: the command
    /// line, the compiler's version and the source's content. `None` when
    /// the source cannot be read.
    fn key(&self, source: &std::path::Path, as_module: bool) -> Option<String> {
        // Scans write to a fresh directory each time: name a fixed depfile,
        // so the command line is the same from one build to the next.
        let scan = self
            .backend
            .scan_command(source, std::path::Path::new("scan.d"), as_module)?;
        Some(scan_key(
            &scan.command,
            &self.compiler_version,
            &cmod_cache::key::hash_file(source).ok()?,
        ))
    }

    /// Scan `source`, writing its depfile to `depfile`. Returns the imports
    /// and the headers the scan read (`None` when unknown).
    fn scan(
        &self,
        source: &std::path::Path,
        depfile: &std::path::Path,
        as_module: bool,
    ) -> Result<(Vec<String>, Option<Vec<HeaderState>>), CmodError> {
        let Some(mut scan) = self.backend.scan_command(source, depfile, as_module) else {
            return Err(CmodError::ModuleScanFailed {
                reason: "no scanner for this compiler".to_string(),
            });
        };
        let scanner = scan.command.get_program().to_string_lossy().into_owned();
        let started = epoch_millis();
        let output = scan
            .command
            .output()
            .map_err(|e| CmodError::ModuleScanFailed {
                reason: format!("failed to run {}: {}", scanner, e),
            })?;
        if !output.status.success() {
            return Err(CmodError::ModuleScanFailed {
                reason: format!(
                    "{} failed for {}: {}",
                    scanner,
                    source.display(),
                    String::from_utf8_lossy(&output.stderr)
                ),
            });
        }
        let p1689 = match &scan.p1689_file {
            Some(path) => std::fs::read_to_string(path)?,
            None => String::from_utf8_lossy(&output.stdout).into_owned(),
        };
        let imports = cmod_build::compiler::parse_p1689_imports(&p1689)?;
        // A header that changed after the scan started may not be what the
        // scanner read: leave the headers unknown, so it scans again.
        let headers = std::fs::read_to_string(depfile).ok().and_then(|content| {
            let cwd = std::env::current_dir().ok()?;
            // Make syntax, or MSVC's `/sourceDependencies` JSON
            let entries = cmod_build::depfile::parse_msvc_source_dependencies(&content)
                .unwrap_or_else(|| cmod_build::depfile::parse_make_depfile(&content));
            cmod_build::depfile::header_list(source, entries, &cwd)
                .iter()
                .map(|path| {
                    HeaderState::observe(path).filter(|h| h.mtime.is_some_and(|m| m < started))
                })
                .collect()
        });
        Ok((imports, headers))
    }
}

/// The key of a scan result ([`SourceScan`]): the scan's command line, the
/// compiler's version and the content hash of the source.
fn scan_key(command: &std::process::Command, compiler_version: &str, source_hash: &str) -> String {
    let mut inputs = command.get_program().to_string_lossy().into_owned();
    for arg in command.get_args() {
        inputs.push('\0');
        inputs.push_str(&arg.to_string_lossy());
    }
    inputs.push('\0');
    inputs.push_str(compiler_version);
    inputs.push('\0');
    inputs.push_str(source_hash);
    cmod_cache::key::hash_bytes(inputs.as_bytes())
}

fn epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The modules each source imports, in `sources` order.
///
/// With a [`SourceScan`], each source is scanned by the compiler's scanner
/// (in parallel: a large package scanned one source at a time dominated no-op
/// builds), unless its last result is still fresh. A source the scanner
/// fails on falls back to source-text extraction, as does every source
/// without a scan.
fn scan_imports(
    sources: &[std::path::PathBuf],
    scan: Option<&SourceScan>,
) -> Result<Vec<Vec<String>>, CmodError> {
    let Some(scan) = scan else {
        return sources
            .iter()
            .map(|source| extract_imports_from_source(source))
            .collect();
    };

    let mut state = cmod_build::incremental::CommandState::load(&scan.state_path);
    // Interfaces and partitions not named `.cppm`: Clang compiles them with
    // `-x c++-module`, so they are scanned that way.
    let as_module: Vec<bool> = sources
        .iter()
        .map(|s| {
            s.extension().and_then(|e| e.to_str()) != Some("cppm")
                && matches!(
                    runner::classify_source(s),
                    Ok(cmod_core::types::ModuleUnitKind::InterfaceUnit
                        | cmod_core::types::ModuleUnitKind::PartitionUnit)
                )
        })
        .collect();
    let keys: Vec<Option<String>> = sources
        .iter()
        .zip(&as_module)
        .map(|(s, &m)| scan.key(s, m))
        .collect();
    let mut results: Vec<Option<Vec<String>>> = sources
        .iter()
        .zip(&keys)
        .map(|(source, key)| {
            let key = key.as_ref()?;
            state.fresh(source, key).map(|record| record.data.clone())
        })
        .collect();

    let pending: Vec<usize> = (0..sources.len())
        .filter(|&i| results[i].is_none())
        .collect();
    let depfiles = tempfile::TempDir::new()?;
    type Scanned = Option<(Vec<String>, Option<Vec<HeaderState>>)>;
    let scanned: Vec<std::sync::Mutex<Scanned>> =
        sources.iter().map(|_| Default::default()).collect();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, pending.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(&i) =
                    pending.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let depfile = depfiles.path().join(format!("{}.d", i));
                    let result = scan.scan(&sources[i], &depfile, as_module[i]).ok();
                    *scanned[i].lock().unwrap_or_else(|e| e.into_inner()) = result;
                }
            });
        }
    });

    for (i, cell) in scanned.into_iter().enumerate() {
        if results[i].is_some() {
            continue;
        }
        let imports = match cell.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some((imports, headers)) => {
                if let Some(key) = keys[i].clone() {
                    state.record(&sources[i], key, headers, imports.clone());
                }
                imports
            }
            None => {
                state.record(&sources[i], String::new(), None, Vec::new());
                extract_imports_from_source(&sources[i])?
            }
        };
        results[i] = Some(imports);
    }
    // Forget sources that are gone.
    let current: std::collections::HashSet<String> =
        sources.iter().map(|s| s.display().to_string()).collect();
    state.outputs.retain(|path, _| current.contains(path));
    if scan.persist {
        let _ = state.save(&scan.state_path);
    }
    Ok(results.into_iter().map(Option::unwrap_or_default).collect())
}

/// The compiler a manifest asks for: `[toolchain] compiler`, or clang.
pub(crate) fn manifest_compiler(config: &Config) -> Compiler {
    config
        .manifest
        .toolchain
        .as_ref()
        .and_then(|tc| tc.compiler.clone())
        .unwrap_or(Compiler::Clang)
}

/// The flags `cmod test --coverage` instruments code with, or why it cannot.
pub(crate) fn coverage_flags(compiler: &Compiler) -> Result<Vec<String>, CmodError> {
    cmod_build::compiler::coverage_flags(compiler).ok_or_else(|| CmodError::TestFailed {
        reason: format!(
            "--coverage is not supported with compiler = \"{compiler}\"; \
             it needs compiler = \"clang\" (llvm-profdata and llvm-cov)"
        ),
    })
}

/// Make a dependency build with the root package's compiler.
///
/// BMIs only work with the compiler that wrote them, so one compiler builds
/// the whole graph. The dependency's own `compiler` is only reported. See
/// `docs/adr/0002-build-dependencies-with-the-root-compiler.md`.
fn use_root_compiler(dep_config: &mut Config, root: &Config, dep_name: &str, shell: &Shell) {
    use_compiler(dep_config, &manifest_compiler(root), dep_name, shell);
}

/// Make the package of `dep_config` build with `root_compiler`, the root
/// package's (see [`use_root_compiler`]); a host tool's build uses it too
/// (ADR 0006).
pub(crate) fn use_compiler(
    dep_config: &mut Config,
    root_compiler: &Compiler,
    dep_name: &str,
    shell: &Shell,
) {
    let root_compiler = root_compiler.clone();
    match dep_config.manifest.toolchain.as_mut() {
        Some(tc) => {
            if let Some(declared) = tc.compiler.as_ref().filter(|c| **c != root_compiler) {
                shell.verbose(
                    "Compiler",
                    format!(
                        "{} declares {}, building it with {} like the root package",
                        dep_name, declared, root_compiler
                    ),
                );
            }
            tc.compiler = Some(root_compiler);
        }
        None => {
            dep_config.manifest.toolchain = Some(cmod_core::manifest::Toolchain {
                compiler: Some(root_compiler),
                version: None,
                cxx_standard: None,
                stdlib: None,
                target: None,
                sysroot: None,
            });
        }
    }
}

/// The context a build's `[target.*]` blocks are evaluated in (ADR 0003):
/// the build's target triple, its profile, the root package's compiler
/// (which builds every dependency, ADR 0002) and the root's active
/// features (`features` and, unless `no_default_features`, `default`).
///
/// Made once per build, where the build resolves its compiler, and passed
/// down; dependencies and members get it with their own features.
pub(crate) fn build_cfg_context(
    config: &Config,
    features: &[String],
    no_default_features: bool,
) -> CfgContext {
    CfgContext::new(
        &build_triple(config),
        config.profile,
        manifest_compiler(config),
        config
            .manifest
            .activated_features(features, !no_default_features),
    )
}

/// Build the `[dev-dependencies]` of the package of `config` (#256) and
/// give back what its tests compile and link with: theirs, and those of
/// the packages they use. `cmod build` leaves them out
/// ([`super::common::BuildPackages`]); `cmod test` builds them here, after
/// the package, with the walk the build makes but from a manifest that
/// declares them too, so their features, checkouts and build tools are
/// found as for any dependency. Only what that walk reaches is built (in a
/// workspace, not another member's), and not the git packages the build
/// already made (`prebuilt`), which are neither compiled again nor given
/// the dev-dependencies' include directories. Nothing for a package
/// without dev-dependencies.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_dev_dependencies(
    config: &Config,
    prebuilt: &Prebuilt,
    features: &[String],
    no_default_features: bool,
    locked: bool,
    offline: bool,
    no_cache: bool,
    shell: &Shell,
) -> Result<super::common::DepArtifacts, CmodError> {
    if config.manifest.dev_dependencies.is_empty() {
        return Ok(super::common::DepArtifacts::default());
    }
    let mut dev = Config::load_package(&config.root)?;
    if let Some(root) = &config.workspace_root {
        dev.join_workspace(root.clone());
    }
    dev.profile = config.profile;
    dev.coverage = config.coverage;
    dev.target = config.target.clone();
    dev.verbosity = config.verbosity;
    dev.locked = locked;
    dev.offline = offline;
    dev.no_cache = no_cache;
    dev.enabled_features = features.to_vec();
    dev.no_default_features = no_default_features;
    let features_of = |dep: &cmod_core::manifest::Dependency| match dep {
        cmod_core::manifest::Dependency::Detailed(d) => d.features.clone(),
        _ => Vec::new(),
    };
    for (name, dep) in &config.manifest.dev_dependencies {
        match dev.manifest.dependencies.get(name) {
            // One package per name: built as `[dependencies]` declares it
            Some(regular)
                if features_of(dep)
                    .iter()
                    .any(|f| !features_of(regular).contains(f)) =>
            {
                shell.warn(format!(
                    "the features [dev-dependencies] asks of '{name}' are not used: it is built \
                 as [dependencies] declares it"
                ))
            }
            Some(_) => {}
            None => {
                dev.manifest.dependencies.insert(name.clone(), dep.clone());
            }
        }
    }
    let lockfile = Lockfile::load_existing(&dev.lockfile_path)?;
    let cfg = build_cfg_context(&dev, features, no_default_features);
    let pkg = super::common::PackageCfg::root(
        &dev,
        cfg,
        lockfile.as_ref(),
        dep_checkout(&dev, shell, false),
        shell,
        super::common::MissingConsent::Fail,
    )?;
    let (mut artifacts, _) =
        build_path_dependencies(&dev, &pkg, shell, 0, false, &None, no_cache, &None)?;
    if let Some(lockfile) = &lockfile {
        let dev_only: Vec<&LockedPackage> = pkg
            .packages
            .packages(lockfile)
            .into_iter()
            .filter(|p| !prebuilt.names.contains(&p.name))
            .collect();
        let fetched = build_vendored_dependencies(
            &dev,
            &pkg,
            dev_only,
            dep_checkout(&dev, shell, false),
            shell,
            0,
            false,
            &None,
            no_cache,
            &None,
            Some(prebuilt),
        )?;
        artifacts.merge(&fetched);
    }
    Ok(artifacts)
}

/// The root package of a build that is not run (`cmod test` after its
/// build, `compile-commands`, `explain`): [`build_cfg_context`], the
/// root's `[build]` folded in it, the packages its target uses and the
/// features of each (see [`super::common::PackageCfg::root`]), from
/// `cmod.lock` when there is one. Nothing is fetched: the walk reads git
/// dependencies where they already are on disk, and only at the commits
/// the lock pins ([`super::common::locked_checkout_on_disk`]): a checkout
/// moved to another commit (as a refused `cmod update` may leave it) is
/// not read, with a warning, so no step of an unlocked commit runs.
pub(crate) fn root_package(
    config: &Config,
    features: &[String],
    no_default_features: bool,
    shell: &Shell,
) -> Result<super::common::PackageCfg, CmodError> {
    let cfg = build_cfg_context(config, features, no_default_features);
    let lockfile = Lockfile::load_existing(&config.lockfile_path)?;
    let vendor_dir = config.vendor_dir();
    let deps_dir = config.deps_dir();
    super::common::PackageCfg::root(
        config,
        cfg,
        lockfile.as_ref(),
        |pkg| {
            let found = super::common::locked_checkout_on_disk(pkg, &vendor_dir, &deps_dir);
            if found.is_none() {
                let on_disk = super::common::find_dep_on_disk(&vendor_dir, &deps_dir, &pkg.name);
                if let Err(e) = super::common::check_vendored(pkg, &vendor_dir, &deps_dir) {
                    shell.warn(format!("{}; it is not read", e));
                } else if let Some(dir) = on_disk.filter(|d| d.join("cmod.toml").exists()) {
                    shell.warn(format!(
                        "{} in {} is not the commit cmod.lock locks, and is not read; run \
                         `cmod build` to check out the locked commit",
                        pkg.name,
                        dir.display()
                    ));
                }
            }
            Ok(found)
        },
        shell,
        // These commands run no step without consent: `compile-commands`
        // skips one, with a warning.
        super::common::MissingConsent::Warn,
    )
}

/// How a build of `config` finds a locked git dependency's directory:
/// fetched when it is not on disk at the locked commit (a vendored copy is
/// verified), unless `dry_run`, which only looks and never clones or
/// removes anything. `--offline` fails instead of fetching. The build's walk
/// ([`super::common::BuildPackages`]) asks it only about the packages the
/// build's target uses.
fn dep_checkout<'a>(
    config: &'a Config,
    shell: &'a Shell,
    dry_run: bool,
) -> impl Fn(&LockedPackage) -> Result<Option<std::path::PathBuf>, CmodError> + 'a {
    let vendor_dir = config.vendor_dir();
    let deps_dir = config.deps_dir();
    move |pkg| {
        if dry_run {
            // A vendored copy the build would refuse is not "not fetched".
            super::common::check_vendored(pkg, &vendor_dir, &deps_dir)?;
            Ok(super::common::locked_checkout_on_disk(
                pkg,
                &vendor_dir,
                &deps_dir,
            ))
        } else {
            super::common::ensure_dep_on_disk(pkg, &vendor_dir, &deps_dir, config.offline, shell)
        }
    }
}

/// A dependency of `consumer` (whose config is `consumer_config`) as this
/// build sees it: its blocks are evaluated with the consumer's triple,
/// profile and compiler and its own features (see
/// [`super::common::dependency_cfg_context`]), and when the consumer
/// compiles position-independent code, so does the dependency: it is
/// linked into it.
fn dependency_package(
    dep_config: &Config,
    consumer_config: &Config,
    consumer: &super::common::PackageCfg,
    dep_name: &str,
    shell: &Shell,
) -> Result<super::common::PackageCfg, CmodError> {
    let cfg = super::common::dependency_cfg_context(
        &consumer.cfg,
        &consumer.features,
        &consumer_config.manifest,
        dep_name,
        &dep_config.root,
        &dep_config.manifest,
    );
    let mut build = super::common::package_build(&dep_config.manifest, &cfg, shell)?;
    if wants_pic(&consumer.build) && pic_capable(consumer_config) && !wants_pic(&build) {
        build.extra_flags.push(PIC_FLAG.to_string());
    }
    Ok(super::common::PackageCfg {
        cfg,
        build,
        packages: consumer.packages.clone(),
        features: consumer.features.clone(),
        host: consumer.host.clone(),
        path_deps: consumer.path_deps.clone(),
        std: consumer.std.clone(),
        relink: None,
    })
}

/// Whether a package without sources is a header-only library: a library
/// that exports headers (`include_dirs`) or generates them
/// (`[[generate]]`). Any other package without sources is a mistake.
fn is_header_only_library(config: &Config, build: &Build) -> bool {
    build.build_type.unwrap_or_default() != cmod_core::types::BuildType::Binary
        && (!build.include_dirs.is_empty() || config.manifest.has_generate())
}

/// How Clang and GCC compile position-independent code.
const PIC_FLAG: &str = "-fPIC";

/// Whether a package with this (folded) `[build]` section compiles to
/// position-independent code: a shared library does (as CMake's default),
/// and so does one whose `extra_flags` ask for it, as
/// `dependency_package` makes them for the dependencies of a shared
/// library.
fn wants_pic(build: &Build) -> bool {
    build.build_type == Some(cmod_core::types::BuildType::SharedLib)
        || build
            .extra_flags
            .iter()
            .any(|f| f == "-fPIC" || f == "-fpic")
}

/// Whether `config`'s compiler takes `-fPIC`: MSVC and Windows targets
/// have no such flag.
fn pic_capable(config: &Config) -> bool {
    let target = build_triple(config);
    manifest_compiler(config) != Compiler::Msvc && !target.contains("windows")
}

/// Add `-fPIC` to `flags` unless they have it.
fn add_pic_flag(flags: &mut Vec<String>) {
    if !flags.iter().any(|f| f == "-fPIC" || f == "-fpic") {
        flags.push(PIC_FLAG.to_string());
    }
}

/// Whether a package of `build_type` links a program or a shared library,
/// which gets the standard library module's objects (ADR 0009); a static
/// library never archives them.
fn links_programs(build_type: cmod_core::types::BuildType) -> bool {
    matches!(
        build_type,
        cmod_core::types::BuildType::Binary | cmod_core::types::BuildType::SharedLib
    )
}

/// Set up the compiler backend from config. `build` is the package's
/// `[build]` folded for the build (`Manifest::effective_build`): its
/// `include_dirs` and `extra_flags` include the matching blocks'.
pub(crate) fn setup_compiler(
    config: &Config,
    build: &Build,
    activated_features: &[String],
) -> (BackendConfig, Compiler, String) {
    let cxx_standard = config
        .manifest
        .toolchain
        .as_ref()
        .and_then(|tc| tc.cxx_standard.clone())
        .unwrap_or_else(|| "20".to_string());

    let compiler_kind = manifest_compiler(config);

    let mut backend_cfg = BackendConfig {
        cxx_standard,
        profile: config.profile,
        // A host build's driver (`HOST_CXX`, ADR 0006); `None` otherwise.
        compiler_path: config.host_cxx.clone(),
        // And its scanner (`HOST_SCAN_DEPS`); `None` otherwise.
        scan_deps_path: config.host_scan_deps.clone(),
        ..Default::default()
    };

    if let Some(ref tc) = config.manifest.toolchain {
        backend_cfg.stdlib = tc.stdlib.clone();
        backend_cfg.sysroot = tc.sysroot.clone();
    }

    // Apply build section settings from manifest
    if build.lto == Some(true) {
        backend_cfg.lto = true;
    }
    if let Some(opt) = build.optimization {
        backend_cfg.optimization = Some(opt);
    }

    let target = build_triple(config);

    backend_cfg.target = Some(target.clone());

    // Add feature flags as compiler defines
    for feature in activated_features {
        let flag = format!(
            "-DCMOD_FEATURE_{}=1",
            feature.to_uppercase().replace('-', "_")
        );
        backend_cfg.extra_flags.push(flag);
    }

    // `cmod test --coverage`: `run` refused a compiler without them
    if config.coverage {
        let flags = cmod_build::compiler::coverage_flags(&compiler_kind);
        backend_cfg.extra_flags.extend(flags.unwrap_or_default());
    }

    // Generated headers first, so a stale checked-in copy under an include
    // directory cannot shadow them (ADR 0003)
    if config.manifest.has_generate() {
        let gen = config.generated_include_dir();
        backend_cfg.extra_flags.push(format!("-I{}", gen.display()));
    }

    // Add include directories and flags from the folded [build] section
    for dir in &build.include_dirs {
        let abs = config.root.join(dir);
        backend_cfg.extra_flags.push(format!("-I{}", abs.display()));
    }
    backend_cfg.extra_flags.extend(build.extra_flags.clone());
    // Its public defines and flags apply to its own compiles too (ADR 0008)
    super::common::add_flags(
        &mut backend_cfg.extra_flags,
        &build.public_compile_flags(&compiler_kind),
    );

    // Auto-detect include/ directory (convention)
    let include_dir = config.root.join("include");
    if include_dir.is_dir() {
        let flag = format!("-I{}", include_dir.display());
        if !backend_cfg.extra_flags.contains(&flag) {
            backend_cfg.extra_flags.push(flag);
        }
    }

    if wants_pic(build) && pic_capable(config) {
        add_pic_flag(&mut backend_cfg.extra_flags);
    }

    (backend_cfg, compiler_kind, target)
}

/// Resolve which features are activated for the build.
///
/// Returns a list of feature names that should be passed as `-DCMOD_FEATURE_*` flags.
pub(crate) fn resolve_build_features(
    manifest: &cmod_core::manifest::Manifest,
    features: &[String],
    no_default_features: bool,
) -> Vec<String> {
    let mut activated = Vec::new();

    // Add default features unless disabled
    if !no_default_features {
        if let Some(defaults) = manifest.features.get("default") {
            for f in defaults {
                // Skip dep: prefixed entries (they activate deps, not flags)
                if !f.starts_with("dep:") && !activated.contains(f) {
                    activated.push(f.clone());
                }
            }
        }
    }

    // Add explicitly requested features
    for f in features {
        if !f.starts_with("dep:") && !activated.contains(f) {
            activated.push(f.clone());
        }
    }

    activated
}

/// Ensure dependencies are resolved; if lockfile exists, load it.
///
/// If a `vendor/` directory exists and the build is in offline mode (or
/// `vendor/config.toml` is present), the resolver uses vendored sources.
/// The lockfile a build uses. A dry run never resolves (which can clone and
/// would write `cmod.lock`): without a lockfile it proceeds with an empty
/// one, so path dependencies are still examined and git dependencies show up
/// as changed inputs of their importers.
fn resolved_lockfile(config: &Config, shell: &Shell, dry_run: bool) -> Result<Lockfile, CmodError> {
    if dry_run && !config.lockfile_path.exists() {
        return Ok(Lockfile::new());
    }
    ensure_resolved(config, shell, dry_run)
}

/// The build's lockfile, resolved when there is none or when it lacks what
/// `cmod.toml` declares; a `dry_run` never writes it.
fn ensure_resolved(config: &Config, shell: &Shell, dry_run: bool) -> Result<Lockfile, CmodError> {
    // Check for vendored dependencies
    let vendor_dir = config.vendor_dir();
    let vendor_config = vendor_dir.join("config.toml");
    let is_vendored = vendor_dir.exists() && vendor_config.exists();

    if is_vendored && config.offline {
        shell.status("Using", "vendored dependencies (offline mode)");
    }

    if config.lockfile_path.exists() {
        let lockfile = Lockfile::load(&config.lockfile_path)?;
        // Two packages with one checkout would be built from one
        // repository: an earlier cmod could lock such names.
        lockfile.check_checkout_dirs()?;
        // The lockfile must cover the whole graph, as `cmod --locked
        // resolve` checks it with the build's features, or the build fails
        // at link time. Nothing is fetched to check it.
        let manifest = super::resolve::resolution_manifest(config)?;
        let covered = Resolver::new(config.deps_dir()).resolve_with_features(
            &manifest,
            Some(&lockfile),
            true,
            config.offline,
            &config.enabled_features,
            config.no_default_features,
        );
        match covered {
            Ok(_) => Ok(lockfile),
            // `cmod.toml` declares what the lockfile lacks: a dependency
            // added by hand, or in a workspace member. Resolve again, as
            // `cmod resolve` would, keeping what the lockfile pins.
            // Offline, resolving could not fetch, and a dry run writes
            // nothing: say so, and build with the lockfile as it is
            Err(CmodError::LockfileOutdated) if !config.locked && (config.offline || dry_run) => {
                shell.warn("cmod.lock lacks what cmod.toml declares; run `cmod resolve`");
                Ok(lockfile)
            }
            Err(CmodError::LockfileOutdated) if !config.locked => {
                shell.status("Resolving", "dependencies cmod.lock lacks");
                if config.workspace_root.is_some() {
                    return resolve_workspace(config, shell);
                }
                let deps_dir = if is_vendored {
                    vendor_dir
                } else {
                    config.deps_dir()
                };
                super::resolve::relock(config, &manifest, &lockfile, deps_dir, shell)
            }
            Err(e) if config.locked => Err(e),
            // Anything else stops only a `--locked` build, as before.
            Err(_) => Ok(lockfile),
        }
    } else if config.workspace_root.is_some() {
        resolve_workspace(config, shell)
    } else {
        // A workspace's lockfile covers its members' dependencies too, as
        // `cmod resolve` resolves them: the root may declare none.
        let manifest = super::resolve::resolution_manifest(config)?;
        auto_resolve(config, &manifest, is_vendored.then_some(vendor_dir), shell)
    }
}

/// [`ensure_resolved`] for a workspace member that needs resolving: its
/// lockfile is the workspace's, which covers every member, so resolve the
/// workspace from its root, as `cmod resolve` run there would (#271), with
/// the optional dependencies the member's features turn on (the root's own
/// features do not reach a member's). Keeps what the lockfile pins. A dry
/// run never gets here: it builds with the lockfile as it is.
fn resolve_workspace(config: &Config, shell: &Shell) -> Result<Lockfile, CmodError> {
    let root = config.workspace_root.as_deref().unwrap_or(&config.root);
    let mut ws = Config::load_package(root)?;
    ws.locked = config.locked;
    ws.offline = config.offline;
    ws.verbosity = config.verbosity;
    // The resolver finds the root's path dependencies from the directory
    // it runs in.
    let _in_root = super::common::InDir::enter(&ws.root)?;
    shell.verbose(
        "Workspace",
        format!("{} (its cmod.lock)", ws.root.display()),
    );
    let mut manifest = super::resolve::resolution_manifest(&ws)?;
    super::resolve::activate_optional(
        &mut manifest,
        &config.manifest,
        &config.enabled_features,
        config.no_default_features,
    )?;
    let vendor_dir = ws.vendor_dir();
    let is_vendored = vendor_dir.join("config.toml").exists();
    if ws.lockfile_path.exists() {
        let lockfile = Lockfile::load(&ws.lockfile_path)?;
        let deps_dir = if is_vendored {
            vendor_dir
        } else {
            ws.deps_dir()
        };
        super::resolve::relock(&ws, &manifest, &lockfile, deps_dir, shell)
    } else {
        auto_resolve(&ws, &manifest, is_vendored.then_some(vendor_dir), shell)
    }
}

/// [`ensure_resolved`] without a lockfile: resolve `manifest` (the
/// package's, or the workspace's from [`super::resolve::resolution_manifest`])
/// and write the lockfile, unless it has nothing to resolve. Into `vendor`
/// when the dependencies are vendored.
fn auto_resolve(
    config: &Config,
    manifest: &cmod_core::manifest::Manifest,
    vendor: Option<std::path::PathBuf>,
    shell: &Shell,
) -> Result<Lockfile, CmodError> {
    let nothing_to_lock = manifest.target.is_empty()
        && manifest.build_dependencies.is_empty()
        && if config.manifest.is_workspace() {
            // Members that depend only on each other by path pin nothing:
            // a workspace of them builds without a lockfile, `--locked` too
            manifest.dependencies.values().all(|d| d.is_path())
        } else {
            manifest.dependencies.is_empty()
        };
    if nothing_to_lock && (config.locked || manifest.dependencies.is_empty()) {
        Ok(Lockfile::new())
    } else if config.locked {
        Err(CmodError::LockfileNotFound)
    } else {
        // Auto-resolve. The lockfile covers every target; the build picks
        // the packages its own target needs (see `BuildPackages::packages`).
        shell.status("Resolving", "dependencies...");
        // Use vendor dir as deps dir if vendored deps exist
        let deps_dir = vendor.unwrap_or_else(|| config.deps_dir());
        let mut resolver = Resolver::new(deps_dir);
        let mut lockfile =
            resolver.resolve_with_features(manifest, None, false, config.offline, &[], false)?;
        lockfile.save(&config.lockfile_path)?;
        Ok(lockfile)
    }
}

/// Simple import extraction by scanning source content for `import` statements.
///
/// Handles:
/// - `import module_name;`
/// - `export import module_name;` (re-exports)
/// - `import :partition;` (partition imports, qualified with parent module)
fn extract_imports_from_source(path: &std::path::Path) -> Result<Vec<String>, CmodError> {
    let content = std::fs::read_to_string(path)?;
    let mut imports = Vec::new();

    // Determine the parent module name for qualifying partition imports.
    // If this file declares `export module foo.bar;` or `export module foo.bar:part;`,
    // the parent module is `foo.bar`.
    let parent_module = content.lines().find_map(|line| {
        let trimmed = line.trim();
        if trimmed.starts_with("export module") || trimmed.starts_with("module") {
            let decl = trimmed
                .trim_start_matches("export")
                .trim()
                .trim_start_matches("module")
                .trim()
                .trim_end_matches(';')
                .trim();
            // For `foo.bar:partition`, parent is `foo.bar`
            // For `foo.bar`, parent is `foo.bar`
            // `module;` opens the global module fragment: no name yet
            (!decl.is_empty()).then(|| decl.split(':').next().unwrap_or(decl).to_string())
        } else {
            None
        }
    });

    // The import declarations, read as runner::extract_imports_from_content
    // reads them: a comment after the `;` is not part of the name.
    for module_name in runner::extract_imports_from_content(&content) {
        // Skip header unit imports (e.g., import <iostream>;)
        if module_name.starts_with('<') || module_name.starts_with('"') {
            continue;
        }

        // Qualify partition imports: `:vec3` → `parent_module:vec3`
        if module_name.starts_with(':') {
            if let Some(ref parent) = parent_module {
                imports.push(format!("{}{}", parent, module_name));
            } else {
                imports.push(module_name);
            }
        } else {
            imports.push(module_name);
        }
    }

    Ok(imports)
}

/// The target triple a build of `config` compiles for: `--target`, then
/// `[toolchain] target`, then the host's.
pub(crate) fn build_triple(config: &Config) -> String {
    config
        .target
        .clone()
        .or_else(|| config.manifest.toolchain.as_ref()?.target.clone())
        .unwrap_or_else(default_target)
}

/// Detect the default target triple for the current platform.
fn default_target() -> String {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;

    match (arch, os) {
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu".to_string(),
        ("x86_64", "macos") => "x86_64-apple-darwin".to_string(),
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu".to_string(),
        ("aarch64", "macos") => "arm64-apple-darwin".to_string(),
        ("x86_64", "windows") => "x86_64-pc-windows-msvc".to_string(),
        _ => format!("{}-unknown-{}", arch, os),
    }
}

/// Display build statistics to the user.
fn print_build_stats(stats: &BuildStats, shell: &Shell, timings: bool) {
    let total_nodes =
        stats.cache_hits + stats.cache_misses + stats.incremental_skipped + stats.assembled;

    if total_nodes == 0 {
        return;
    }

    // Always show a summary line
    let mut parts = Vec::new();
    if stats.cache_misses > 0 {
        parts.push(format!("{} compiled", stats.cache_misses));
    }
    if stats.assembled > 0 {
        parts.push(format!("{} assembled", stats.assembled));
    }
    if stats.cache_hits > 0 {
        parts.push(format!("{} cached", stats.cache_hits));
    }
    if stats.incremental_skipped > 0 {
        parts.push(format!("{} up-to-date", stats.incremental_skipped));
    }

    shell.status(
        "Summary",
        format!(
            "{} modules ({}), {:.1}s",
            total_nodes,
            parts.join(", "),
            stats.wall_time_ms as f64 / 1000.0,
        ),
    );

    if stats.total_compile_time_ms > 0 && stats.wall_time_ms > 0 {
        let speedup = stats.total_compile_time_ms as f64 / stats.wall_time_ms as f64;
        if speedup > 1.05 {
            shell.verbose(
                "Parallel",
                format!(
                    "{:.1}x speedup ({:.1}s compile in {:.1}s wall)",
                    speedup,
                    stats.total_compile_time_ms as f64 / 1000.0,
                    stats.wall_time_ms as f64 / 1000.0,
                ),
            );
        }
    }

    // Per-node timings
    if timings && !stats.node_timings.is_empty() {
        shell.status("Timings", "per-module breakdown:");
        let mut sorted: Vec<_> = stats.node_timings.iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(a.1)); // slowest first
        for (node_id, ms) in sorted {
            shell.status("", format!("{:>6}ms  {}", ms, node_id));
        }
    }
}

/// Execute a build lifecycle hook if configured.
///
/// Hooks run in the project root directory. A non-zero exit code fails the build.
/// Hook strings beginning with `plugin:` dispatch to the named plugin instead of
/// running as a shell command (e.g., `pre-build = "plugin:my-analyzer"`).
pub fn run_hook(
    config: &Config,
    hook_name: &str,
    command: Option<&str>,
    shell: &Shell,
) -> Result<(), CmodError> {
    let cmd = match command {
        Some(c) => c,
        None => return Ok(()),
    };

    // Dispatch to plugin runner if the hook uses the `plugin:` prefix
    if let Some(plugin_name) = cmd.strip_prefix("plugin:") {
        shell.status(
            "Running",
            format!("{} hook via plugin: {}", hook_name, plugin_name),
        );
        return super::plugin::run_plugin(plugin_name.trim(), &[], shell);
    }

    shell.status("Running", format!("{} hook: {}", hook_name, cmd));

    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(&config.root)
        .status()
        .map_err(|e| CmodError::BuildFailed {
            reason: format!("{} hook failed to execute: {}", hook_name, e),
        })?;

    if !status.success() {
        return Err(CmodError::BuildFailed {
            reason: format!(
                "{} hook failed with exit code {}",
                hook_name,
                status.code().unwrap_or(-1)
            ),
        });
    }

    Ok(())
}

/// Enforce the `[security] signature_policy` from the manifest.
///
/// - `"require"`: fail if any git dependency lacks a content hash (proxy for signature)
/// - `"warn"`: emit warnings for unsigned/unhashed deps
/// - `"none"` / absent: no enforcement
pub(crate) fn enforce_signature_policy(
    config: &Config,
    lockfile: &Lockfile,
    shell: &Shell,
) -> Result<(), CmodError> {
    let policy = config
        .manifest
        .security
        .as_ref()
        .and_then(|s| s.signature_policy.as_deref())
        .unwrap_or("none");

    match policy {
        "require" => {
            let mut unsigned = Vec::new();
            for pkg in &lockfile.packages {
                if pkg.source.as_deref() == Some("git") && pkg.hash.is_none() {
                    unsigned.push(pkg.name.clone());
                }
            }
            if !unsigned.is_empty() {
                return Err(CmodError::SecurityViolation {
                    reason: format!(
                        "signature_policy = \"require\" but {} package(s) have no content hash: {}. \
                         Re-run `cmod resolve` to compute hashes.",
                        unsigned.len(),
                        unsigned.join(", ")
                    ),
                });
            }
            shell.verbose(
                "Security",
                format!(
                    "all {} packages have content hashes",
                    lockfile.packages.len()
                ),
            );
        }
        "warn" => {
            for pkg in &lockfile.packages {
                if pkg.source.as_deref() == Some("git") && pkg.hash.is_none() {
                    shell.warn(format!(
                        "package '{}' has no content hash (signature_policy = \"warn\")",
                        pkg.name
                    ));
                }
            }
        }
        _ => {} // "none" or unset — no enforcement
    }
    Ok(())
}

/// The root package's `[[generate]]` tool steps, as `cmod plan` lists
/// them: per step, its tool (key, package directory and the executable its
/// host build links), arguments, inputs and depfile as the manifest writes
/// them, the outputs where they are installed, and the staging directory.
fn plan_tool_steps(
    config: &Config,
    root: &super::common::PackageCfg,
) -> Result<Vec<serde_json::Value>, CmodError> {
    let gen_dir = config.generated_include_dir();
    let manifest = config.manifest.with_effective_generate(&root.cfg)?;
    let mut steps = Vec::new();
    for (index, step) in manifest.tool_steps() {
        let tool = root.host.tool_path(&manifest, &config.root, &step.tool)?;
        steps.push(serde_json::json!({
            "package": config.manifest.package.name,
            "step": step.label(index),
            "tool": step.tool,
            "tool_package": tool.0,
            "tool_path": tool.1,
            "args": step.args,
            "inputs": step.inputs,
            "outputs": step
                .outputs
                .iter()
                .map(|o| gen_dir.join(o))
                .collect::<Vec<_>>(),
            "depfile": step.depfile,
            "staging": cmod_build::generate::step_staging_dir(&gen_dir, index),
        }));
    }
    Ok(steps)
}

/// Output the build plan as JSON without executing a build.
pub fn plan(
    shell: &Shell,
    target_override: Option<String>,
    features: &[String],
    no_default_features: bool,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;
    if target_override.is_some() {
        config.target = target_override;
    }
    let lockfile = if config.lockfile_path.exists() {
        Some(Lockfile::load(&config.lockfile_path)?)
    } else {
        None
    };
    // The blocks are evaluated as `cmod build` evaluates them (debug, and
    // `--features`), over the packages it picks: the walk fetches those the
    // target uses, as the build does, and no other.
    let root = super::common::PackageCfg::root(
        &config,
        build_cfg_context(&config, features, no_default_features),
        lockfile.as_ref(),
        dep_checkout(&config, shell, false),
        shell,
        super::common::MissingConsent::Fail,
    )?;

    let src_dirs = root.build.source_dirs(&config.root);
    let sources = runner::discover_build_sources(&config.root, &root.build)?;
    let assembly = super::common::package_assembly(
        &config.root,
        &config.manifest,
        &root.build,
        &manifest_compiler(&config),
    )?;

    if sources.is_empty() && assembly.is_empty() {
        let dirs: Vec<_> = src_dirs.iter().map(|d| d.display().to_string()).collect();
        return Err(CmodError::BuildFailed {
            reason: format!("no source files found in {}", dirs.join(", ")),
        });
    }

    let target = build_triple(&config);

    let build_dir = config.build_dir();
    // Resolve the configured backend so plan output reflects its BMI naming
    // (and gcc/msvc fail fast, consistent with `cmod build`).
    let (plan_backend_cfg, plan_compiler_kind, _) = setup_compiler(&config, &root.build, &[]);
    let plan_backend = cmod_build::compiler::make_backend(plan_compiler_kind, &plan_backend_cfg)?;
    let build_type = root.build.build_type.unwrap_or_default();

    // Collect dependency build plan nodes
    let mut all_plan_nodes = Vec::new();

    if let Some(ref lockfile) = lockfile {
        let find = dep_checkout(&config, shell, false);
        // The packages this target uses, as `cmod build` picks them.
        for pkg in root.packages.packages(lockfile) {
            if pkg.source.as_deref() != Some("git") {
                continue;
            }

            let dep_dir = match root.packages.checkout(&config, pkg, || find(pkg))? {
                Some(d) => d,
                None => continue,
            };

            let mut dep_config = Config::load_package(&dep_dir)?;
            dep_config.profile = config.profile;
            let dep_cfg = super::common::dependency_cfg_context(
                &root.cfg,
                &root.features,
                &config.manifest,
                &pkg.name,
                &dep_dir,
                &dep_config.manifest,
            );
            let dep_build = super::common::package_build(&dep_config.manifest, &dep_cfg, shell)?;

            let dep_sources =
                runner::discover_build_sources(&dep_config.root, &dep_build).unwrap_or_default();
            // Built with the root's compiler (ADR 0002).
            let dep_assembly = super::common::package_assembly(
                &dep_config.root,
                &dep_config.manifest,
                &dep_build,
                &manifest_compiler(&config),
            )?;

            if dep_sources.is_empty() && dep_assembly.is_empty() {
                continue;
            }

            if let Ok(dep_graph) =
                build_module_graph(&dep_sources, &dep_config.manifest.package.name, None)
            {
                let dep_build_dir = dep_config.build_dir();
                let dep_build_type = dep_build.build_type.unwrap_or_default();

                if let Ok(dep_plan) = cmod_build::plan::BuildPlan::from_graph_with_assembly(
                    &dep_graph,
                    &dep_build_dir,
                    &target,
                    config.profile,
                    dep_build_type,
                    Some(&dep_config.manifest.package.name),
                    plan_backend.bmi_extension(),
                    &dep_assembly,
                ) {
                    all_plan_nodes.extend(dep_plan.nodes);
                }
            }
        }
    }

    // Add the main project's plan nodes
    let graph = build_module_graph(&sources, &config.manifest.package.name, None)?;
    let plan = cmod_build::plan::BuildPlan::from_graph_with_assembly(
        &graph,
        &build_dir,
        &target,
        config.profile,
        build_type,
        Some(&config.manifest.package.name),
        plan_backend.bmi_extension(),
        &assembly,
    )?;
    all_plan_nodes.extend(plan.nodes);

    // The root's tool steps (ADR 0006): with any, the plan is an object
    // with the nodes and a `generate` array; without, the array of nodes
    // it always was.
    let generate = plan_tool_steps(&config, &root)?;
    let json = if generate.is_empty() {
        serde_json::to_string_pretty(&all_plan_nodes)
    } else {
        serde_json::to_string_pretty(&serde_json::json!({
            "nodes": all_plan_nodes,
            "generate": generate,
        }))
    }
    .map_err(|e| CmodError::BuildFailed {
        reason: format!("failed to serialize build plan: {}", e),
    })?;

    println!("{}", json);

    shell.verbose("Plan", format!("{} nodes", all_plan_nodes.len()));

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    /// ADR 0005, acceptance 7: the scan keys of a C unit and a C++ unit, in
    /// a package with feature defines, include directories and user flags,
    /// are pinned to the values cmod computed before assembly support (main
    /// at 84b6092). The paths are relative literals and the compiler does
    /// not exist, so the key is the same on every host.
    #[test]
    fn test_scan_keys_are_pinned() {
        let config = BackendConfig {
            cxx_standard: "20".to_string(),
            profile: Profile::Debug,
            target: Some("x86_64-unknown-linux-gnu".to_string()),
            extra_flags: [
                "-DCMOD_FEATURE_FAST=1",
                "-Ibuild/debug/gen/include",
                "-Iinclude",
                "-Ithird_party/include",
                "-DUSER_DEFINE=2",
                "-Wall",
            ]
            .map(String::from)
            .to_vec(),
            ..Default::default()
        };
        let mut backend = cmod_build::compiler::ClangBackend::from_config(&config);
        backend.clang_path = std::path::PathBuf::from("/nonexistent/clang++");
        backend.scan_deps_path = std::path::PathBuf::from("/nonexistent/clang-scan-deps");
        let key = |source: &str, content: &str| {
            let scan = cmod_build::compiler::CompilerBackend::scan_command(
                &backend,
                std::path::Path::new(source),
                std::path::Path::new("scan.d"),
                false,
            )
            .unwrap();
            scan_key(
                &scan.command,
                "",
                &cmod_cache::key::hash_bytes(content.as_bytes()),
            )
        };
        assert_eq!(
            key("src/unit.c", "int c_unit(void) { return 1; }\n"),
            "109b2f85297b73b4ce188a3b51c9a1b5f93892a41d773590502c09a20e131ed5"
        );
        assert_eq!(
            key("src/unit.cpp", "int cxx_unit() { return 2; }\n"),
            "14ef45b3add7d71db46f753a3095fee8edfc95ea1e79331aeed0af48821f93f1"
        );
    }

    /// An import followed by a comment is read; it was skipped, as the
    /// line did not end with `;`, so MSVC builds of sebsjames/maths lost
    /// `export import sm.grid; // for gridfeatures`.
    #[test]
    fn test_extract_imports_from_source_with_trailing_comment() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("cartgrid.cppm");
        std::fs::write(
            &file,
            "module;\n#include <vector>\nexport module sm.cartgrid;\n\
             export import sm.grid; // for gridfeatures\nimport :part; /* p */\n",
        )
        .unwrap();
        assert_eq!(
            extract_imports_from_source(&file).unwrap(),
            ["sm.grid", "sm.cartgrid:part"]
        );
    }

    #[test]
    fn test_extract_imports_module() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("test.cppm");
        std::fs::write(&file, "export module mymod;\nimport base;\nimport utils;\n").unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        assert_eq!(imports, vec!["base", "utils"]);
    }

    #[test]
    fn test_extract_imports_skips_header_units() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("test.cpp");
        std::fs::write(
            &file,
            "import <iostream>;\nimport \"local.h\";\nimport mymod;\n",
        )
        .unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        // Should only include mymod, not <iostream> or "local.h"
        assert_eq!(imports, vec!["mymod"]);
    }

    #[test]
    fn test_extract_imports_empty() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("test.cpp");
        std::fs::write(&file, "int main() { return 0; }\n").unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        assert!(imports.is_empty());
    }

    #[test]
    fn test_extract_imports_with_whitespace() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("test.cppm");
        std::fs::write(&file, "  import   base  ;\n\timport utils;\n").unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        assert_eq!(imports, vec!["base", "utils"]);
    }

    #[test]
    fn test_extract_imports_partition() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("mat4.cppm");
        std::fs::write(
            &file,
            "export module mylib:mat4;\nimport :vec3;\nimport :utils;\n",
        )
        .unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        // Partition imports should be qualified with the parent module
        assert_eq!(imports, vec!["mylib:vec3", "mylib:utils"]);
    }

    #[test]
    fn test_extract_imports_export_import() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("lib.cppm");
        std::fs::write(
            &file,
            "export module mylib;\nexport import :vec3;\nexport import :mat4;\nimport base;\n",
        )
        .unwrap();

        let imports = extract_imports_from_source(&file).unwrap();
        assert_eq!(imports, vec!["mylib:vec3", "mylib:mat4", "base"]);
    }

    #[test]
    fn test_default_target_is_not_empty() {
        let target = default_target();
        assert!(!target.is_empty());
        // Should contain arch and os info
        assert!(target.contains('-'));
    }

    #[test]
    fn test_build_module_graph_single_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("lib.cppm");
        std::fs::write(&file, "export module mymod;\n\nvoid hello() {}\n").unwrap();

        let sources = vec![file];
        let graph = build_module_graph(&sources, "test_pkg", None).unwrap();

        assert_eq!(graph.nodes.len(), 1);
        // Nodes are keyed by source path, find by module name
        let node = graph.nodes.values().find(|n| n.name == "mymod").unwrap();
        assert_eq!(node.package, "test_pkg");
    }

    #[test]
    fn test_build_module_graph_filters_external_imports() {
        let tmp = TempDir::new().unwrap();

        let base = tmp.path().join("base.cppm");
        std::fs::write(&base, "export module base;\n").unwrap();

        let app = tmp.path().join("app.cppm");
        std::fs::write(
            &app,
            "export module app;\nimport base;\nimport external_lib;\n",
        )
        .unwrap();

        let sources = vec![base, app];
        let graph = build_module_graph(&sources, "test", None).unwrap();

        // app should only import base (external_lib filtered out)
        let app_node = graph.nodes.values().find(|n| n.name == "app").unwrap();
        assert_eq!(app_node.imports, vec!["base"]);
    }

    #[test]
    fn test_build_module_graph_legacy_source() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("main.cpp");
        std::fs::write(&file, "#include <stdio.h>\nint main() {}\n").unwrap();

        let sources = vec![file];
        let graph = build_module_graph(&sources, "test", None).unwrap();

        // Legacy files use filename as module name, nodes keyed by source path
        assert_eq!(graph.nodes.len(), 1);
        let node = graph.nodes.values().find(|n| n.name == "main").unwrap();
        assert_eq!(node.name, "main");
    }

    #[test]
    fn test_parse_p1689_imports() {
        let json = r#"{
            "version": 1,
            "rules": [{
                "primary-output": "test.o",
                "provides": [{"logical-name": "mymod", "is-interface": true}],
                "requires": [
                    {"logical-name": "base"},
                    {"logical-name": "utils"}
                ]
            }]
        }"#;

        let imports = cmod_build::compiler::parse_p1689_imports(json).unwrap();
        assert_eq!(imports, vec!["base", "utils"]);
    }

    #[test]
    fn test_parse_p1689_no_requires() {
        let json = r#"{
            "version": 1,
            "rules": [{
                "primary-output": "test.o",
                "provides": [{"logical-name": "mymod"}]
            }]
        }"#;

        let imports = cmod_build::compiler::parse_p1689_imports(json).unwrap();
        assert!(imports.is_empty());
    }

    #[test]
    fn test_parse_p1689_empty_rules() {
        let json = r#"{"version": 1, "rules": []}"#;
        let imports = cmod_build::compiler::parse_p1689_imports(json).unwrap();
        assert!(imports.is_empty());
    }

    #[test]
    fn test_parse_p1689_invalid_json() {
        let result = cmod_build::compiler::parse_p1689_imports("not json");
        assert!(result.is_err());
    }

    #[test]
    fn test_print_build_stats_no_panic() {
        // Verify stats printing doesn't panic for various states
        let shell_normal = Shell::new(Verbosity::Normal);
        let shell_verbose = Shell::new(Verbosity::Verbose);
        let empty = BuildStats::default();
        print_build_stats(&empty, &shell_normal, false);
        print_build_stats(&empty, &shell_verbose, false);

        let stats = BuildStats {
            cache_hits: 3,
            cache_misses: 2,
            skipped: 1,
            incremental_skipped: 5,
            assembled: 0,
            wall_time_ms: 1500,
            total_compile_time_ms: 4000,
            node_timings: BTreeMap::new(),
        };
        print_build_stats(&stats, &shell_normal, false);
        print_build_stats(&stats, &shell_verbose, false);
    }

    #[test]
    fn test_print_build_stats_with_timings() {
        let shell_normal = Shell::new(Verbosity::Normal);
        let shell_verbose = Shell::new(Verbosity::Verbose);
        let mut node_timings = BTreeMap::new();
        node_timings.insert("interface:base".to_string(), 120);
        node_timings.insert("impl:app".to_string(), 340);
        node_timings.insert("object:main".to_string(), 80);

        let stats = BuildStats {
            cache_hits: 0,
            cache_misses: 3,
            skipped: 0,
            incremental_skipped: 0,
            assembled: 0,
            wall_time_ms: 500,
            total_compile_time_ms: 540,
            node_timings,
        };

        // Should not panic with timings enabled
        print_build_stats(&stats, &shell_normal, true);
        print_build_stats(&stats, &shell_verbose, true);
    }

    #[test]
    fn test_run_hook_none_is_noop() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("cmod.toml"),
            "[package]\nname = \"test\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let shell = Shell::new(cmod_core::shell::Verbosity::Quiet);
        // None command should be a no-op
        assert!(run_hook(&config, "pre-build", None, &shell).is_ok());
    }

    #[test]
    fn test_run_hook_plugin_prefix_detection() {
        // Verify that "plugin:" prefix is detected
        let cmd = "plugin:my-analyzer";
        assert!(cmd.strip_prefix("plugin:").is_some());
        assert_eq!(cmd.strip_prefix("plugin:").unwrap(), "my-analyzer");

        // Regular commands should not have the prefix
        let regular = "echo hello";
        assert!(regular.strip_prefix("plugin:").is_none());
    }
}
