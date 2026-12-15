use std::collections::HashMap;
use std::path::PathBuf;

use cmod_build::compiler::make_backend;
use cmod_build::generate::PackageOrigin;
use cmod_build::plan::{BuildPlan, CompileCommand};
use cmod_build::runner;
use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::shell::Shell;

use cmod_workspace::WorkspaceManager;

use super::build::{
    build_module_graph, build_triple, generate_package_headers, member_build,
    resolve_build_features, root_package, setup_compiler, Generation, SourceScan,
};
use super::common::PackageCfg;

/// Run `cmod compile-commands` — generate a compile_commands.json without building.
/// `features` and `no_default_features` are `--features` and
/// `--no-default-features`, as `cmod build` takes them.
pub fn run(
    shell: &Shell,
    target_override: Option<String>,
    features: &[String],
    no_default_features: bool,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;

    if let Some(t) = target_override {
        config.target = Some(t);
    }

    // The context the blocks are evaluated in, as `cmod build` (debug, and
    // `--features`) makes it: once, here.
    let root = root_package(&config, features, no_default_features, shell)?;
    // The `-D` defines `cmod build` gives the root's active features.
    let defines = resolve_build_features(&config.manifest, features, no_default_features);

    // Headers are generated as `cmod build` generates them, except that a
    // tool step runs only when its tool is already built and up to date:
    // this command never builds a tool (ADR 0006 section 10).
    let triple = build_triple(&config);
    let gen = Generation {
        host: &root.host,
        opts: super::host::HostBuildOptions {
            jobs: 0,
            force: false,
            remote_url: &None,
            no_cache: false,
            dry_run: &None,
        },
        build_tools: false,
        target: &triple,
        profile: config.profile,
    };
    let mut commands = if config.manifest.is_workspace() {
        workspace_commands(&config, &root, shell, &gen)?
    } else {
        match package_commands(&config, &root, &defines, shell, &gen)? {
            Some(commands) => commands,
            None => return Ok(()),
        }
    };
    commands.extend(host_commands(&root, &commands, shell)?);

    let json = serde_json::to_string_pretty(&commands).map_err(|e| CmodError::BuildFailed {
        reason: format!("failed to serialize compile_commands.json: {}", e),
    })?;

    let output_path = config.root.join("compile_commands.json");
    std::fs::write(&output_path, &json)?;

    shell.status(
        "Generated",
        format!("{} with {} entries", output_path.display(), commands.len()),
    );

    for cmd in &commands {
        shell.verbose("Entry", &cmd.file);
    }

    Ok(())
}

/// The entries of a single package, or `None` (with a warning) when it has
/// no sources.
fn package_commands(
    config: &Config,
    root: &PackageCfg,
    defines: &[String],
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<Option<Vec<CompileCommand>>, CmodError> {
    // The generated headers the commands include, as `cmod build` writes
    // them: clangd needs them on disk, and so does the scan below.
    generate_package_headers(
        &config.manifest,
        &config.root,
        &config.generated_include_dir(),
        &root.cfg,
        PackageOrigin::Local,
        shell,
        gen,
    )?;

    let src_dirs = root.build.source_dirs(&config.root);
    let sources = runner::discover_build_sources(&config.root, &root.build)?;

    // The build's own flags: the database must describe the commands
    // `cmod build` runs, or clangd sees different headers and macros.
    let (mut backend_cfg, compiler_kind, target) = setup_compiler(config, &root.build, defines);
    let assembly = super::common::package_assembly(
        &config.root,
        &config.manifest,
        &root.build,
        &compiler_kind,
    )?;

    if sources.is_empty() && assembly.is_empty() {
        let dirs: Vec<_> = src_dirs.iter().map(|d| d.display().to_string()).collect();
        shell.warn(format!("no source files found in {}", dirs.join(", ")));
        return Ok(None);
    }

    let build_dir = config.build_dir();
    let build_type = root.build.build_type.unwrap_or_default();
    let bmi_ext = make_backend(compiler_kind.clone(), &backend_cfg)?.bmi_extension();

    // Dependencies as the build sees them (without building them): path
    // dependencies, and git dependencies when there is a lockfile.
    let mut dep_artifacts = super::common::collect_path_dep_artifacts(
        config,
        root,
        bmi_ext,
        &std::collections::BTreeSet::new(),
    )?;
    if let Some(lockfile) = cmod_core::lockfile::Lockfile::load_existing(&config.lockfile_path)? {
        dep_artifacts.merge(&super::common::collect_dep_artifacts(
            config, root, &lockfile, bmi_ext,
        )?);
    }
    generate_dependency_headers(&dep_artifacts, shell, gen)?;
    // The dependencies' BMIs are not flags here: each unit gets them, with
    // its own, where the build passes them (`BuildPlan::unit_bmis`).
    for inc_dir in &dep_artifacts.include_dirs {
        backend_cfg
            .extra_flags
            .push(format!("-I{}", inc_dir.display()));
    }
    // And the defines and flags they pass on (ADR 0008)
    super::common::add_flags(&mut backend_cfg.extra_flags, &dep_artifacts.compile_flags);
    let backend = make_backend(compiler_kind, &backend_cfg)?;
    // As `cmod build` does: an assembly file this compiler cannot assemble
    // is reported with the package and its manifest.
    super::common::check_assembler(&config.root, &config.manifest, backend.as_ref(), &assembly)?;

    let scan = SourceScan::for_backend(backend.as_ref(), &build_dir, true);
    let graph = build_module_graph(&sources, &config.manifest.package.name, scan.as_ref())?;
    graph.validate()?;
    // The standard library module, built as `cmod build` builds it, so that
    // clangd finds the BMI the commands name (ADR 0009)
    if let Some(std) = root.std.ensure(
        &config.manifest.package.name,
        graph
            .external_imports
            .values()
            .flatten()
            .chain(&std_imports_of_packages(root)),
        &backend_cfg,
        &backend.kind(),
        shell,
    )? {
        dep_artifacts.pcms.extend(std.bmis);
    }

    let plan = BuildPlan::from_graph_with_assembly(
        &graph,
        &build_dir,
        &target,
        config.profile,
        build_type,
        Some(&config.manifest.package.name),
        backend.bmi_extension(),
        &assembly,
    )?;

    Ok(Some(plan.compile_commands(
        backend.as_ref(),
        &config.root,
        &dep_artifacts.pcms,
    )?))
}

/// The entries of the host builds of the local packages the build builds
/// for the host (ADR 0006 section 10): its local tools and the local
/// packages of their host closures, as their host builds compile them
/// (the host triple as `--target`, or `HOST_CXX`), so editors index the
/// tools. A file `target` already describes keeps the target's entry
/// only. Nothing is built: a tool's own steps run only when their tool is
/// built, current and consented, as for the root. A build that cannot
/// build its tools for the host has none, with a warning.
fn host_commands(
    root: &PackageCfg,
    target: &[CompileCommand],
    shell: &Shell,
) -> Result<Vec<CompileCommand>, CmodError> {
    let dirs = root.host.local_host_packages();
    if dirs.is_empty() {
        return Ok(Vec::new());
    }
    let ctx = match root.host.context() {
        Ok(ctx) => ctx,
        Err(e) => {
            shell.warn(format!(
                "{}; compile_commands.json has no entries for the host builds of tools",
                e
            ));
            return Ok(Vec::new());
        }
    };
    let gen = Generation {
        host: &root.host,
        opts: super::host::HostBuildOptions {
            jobs: 0,
            force: false,
            remote_url: &None,
            no_cache: false,
            dry_run: &None,
        },
        build_tools: false,
        target: &ctx.triple,
        profile: cmod_core::types::Profile::Release,
    };
    let mut seen: std::collections::HashSet<String> =
        target.iter().map(|c| c.file.clone()).collect();
    let mut commands = Vec::new();
    for dir in dirs {
        let (config, pkg) = root.host.host_package(&dir, shell)?;
        let Some(entries) = package_commands(&config, &pkg, &[], shell, &gen)? else {
            continue;
        };
        commands.extend(entries.into_iter().filter(|c| seen.insert(c.file.clone())));
    }
    Ok(commands)
}

/// Generate the headers of the dependencies in `deps` that have
/// `[[generate]]` entries, each from its own manifest in its own context,
/// as `cmod build` does: the database points at their generated include
/// directories, and clangd and the scan need the headers there before the
/// first build. Checkouts that are not on disk were left out of `deps`;
/// nothing is fetched.
fn generate_dependency_headers(
    deps: &super::common::DepArtifacts,
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<(), CmodError> {
    for dep in &deps.generators {
        generate_package_headers(
            &dep.manifest,
            &dep.root,
            &dep.gen_dir,
            &dep.cfg,
            dep.origin,
            shell,
            gen,
        )?;
    }
    Ok(())
}

/// The entries of every workspace member, each described as `cmod build`
/// compiles it (see [`member_build`]): its flags, the git dependencies'
/// BMIs and include directories, and those of the members it depends on.
fn workspace_commands(
    config: &Config,
    root: &PackageCfg,
    shell: &Shell,
    gen: &Generation<'_>,
) -> Result<Vec<CompileCommand>, CmodError> {
    let ws = WorkspaceManager::load(&config.root)?;
    let (root_cfg, root_compiler, _) = setup_compiler(config, &root.build, &[]);
    let bmi_ext = make_backend(root_compiler, &root_cfg)?.bmi_extension();
    let lockfile = cmod_core::lockfile::Lockfile::load_existing(&config.lockfile_path)?;
    let all_git = match &lockfile {
        Some(lockfile) => super::common::collect_dep_artifacts(config, root, lockfile, bmi_ext)?,
        None => Default::default(),
    };
    generate_dependency_headers(&all_git, shell, gen)?;

    // The root's generated headers reach every member, as in `cmod build`;
    // a member generates its own in `member_build`.
    if !ws.members.iter().any(|m| m.path == config.root) {
        generate_package_headers(
            &config.manifest,
            &config.root,
            &config.generated_include_dir(),
            &root.cfg,
            PackageOrigin::Local,
            shell,
            gen,
        )?;
    }

    let mut commands = Vec::new();
    let mut member_pcms: HashMap<String, HashMap<String, PathBuf>> = HashMap::new();
    let mut member_include_dirs: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for member in ws.build_order()? {
        // The git packages this member uses (#278), and what they import
        // of std: a member that uses one that imports it needs its BMI
        // (#232)
        let member_pkg =
            root.for_member(&member.path, &member.manifest, lockfile.as_ref(), false)?;
        let git_deps = match &lockfile {
            Some(lockfile) => {
                super::common::collect_dep_artifacts(config, &member_pkg, lockfile, bmi_ext)?
            }
            None => Default::default(),
        };
        let dependency_std = std_imports_of_packages(&member_pkg);
        let Some(mb) = member_build(
            config,
            root,
            &ws,
            member,
            &git_deps,
            &member_include_dirs,
            shell,
            gen,
        )?
        else {
            continue;
        };
        let mut pcms = git_deps.pcms.clone();
        for dep in &mb.transitive_deps {
            pcms.extend(member_pcms.get(dep).cloned().unwrap_or_default());
        }
        let backend = make_backend(mb.compiler_kind, &mb.backend_cfg)?;
        super::common::check_assembler(
            &member.path,
            &member.manifest,
            backend.as_ref(),
            &mb.assembly,
        )?;

        let scan = SourceScan::for_backend(backend.as_ref(), &mb.build_dir, true);
        let graph = build_module_graph(&mb.sources, &member.name, scan.as_ref())?;
        graph.validate()?;
        if let Some(std) = root.std.ensure(
            &member.name,
            graph
                .external_imports
                .values()
                .flatten()
                .chain(&dependency_std),
            &mb.backend_cfg,
            &backend.kind(),
            shell,
        )? {
            pcms.extend(std.bmis);
        }
        let plan = BuildPlan::from_graph_with_assembly(
            &graph,
            &mb.build_dir,
            &mb.target,
            config.profile,
            mb.build_type,
            Some(&member.name),
            backend.bmi_extension(),
            &mb.assembly,
        )?;
        commands.extend(plan.compile_commands(backend.as_ref(), &config.root, &pcms)?);

        // Where the member's BMIs go, from its plan: a database written
        // before the first build must name them too.
        member_pcms.insert(member.name.clone(), plan.pcm_paths().into_iter().collect());
        member_include_dirs.insert(member.name.clone(), mb.include_dirs);
    }
    Ok(commands)
}

/// The standard library modules (ADR 0009) that the packages the build
/// uses import, from their source text: `compile-commands` builds none of
/// them, so it learns from no build that one imports `std`. A package that
/// imports such a dependency's module needs the std BMI too (#232).
fn std_imports_of_packages(pkg: &PackageCfg) -> Vec<String> {
    let mut found = std::collections::BTreeSet::new();
    for (dir, manifest) in pkg.packages.read_packages() {
        let Ok(build) = manifest.default_build() else {
            continue;
        };
        let Ok(sources) = runner::discover_build_sources(dir, &build) else {
            continue;
        };
        for source in sources {
            let Ok(content) = std::fs::read_to_string(&source) else {
                continue;
            };
            found.extend(
                runner::extract_imports_from_content(&content)
                    .into_iter()
                    .filter(|m| cmod_build::stdmodule::STD_MODULES.contains(&m.as_str())),
            );
        }
    }
    found.into_iter().collect()
}
