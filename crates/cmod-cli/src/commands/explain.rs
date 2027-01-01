use std::sync::Arc;

use cmod_build::graph::ModuleNode;
use cmod_build::incremental::RebuildReason;
use cmod_build::runner::{self, DryRunEntry, DryRunReport};
use cmod_core::error::CmodError;
use cmod_core::shell::{Shell, Verbosity};
use cmod_core::types::Profile;

/// Global flags that change what a build would do, passed through to the
/// dry run so it matches the build the user runs.
#[derive(Debug, Default, Clone)]
pub struct BuildFlags {
    pub locked: bool,
    pub offline: bool,
    pub target: Option<String>,
    pub features: Vec<String>,
    pub no_default_features: bool,
    pub no_cache: bool,
}

/// Run `cmod explain <module>` — explain why a module would be rebuilt.
pub fn run(module_name: String, shell: &Shell, flags: &BuildFlags) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;
    config.target = flags.target.clone();
    let verbose = shell.verbosity() == Verbosity::Verbose;

    // The sources the dry run below compiles: the blocks evaluated in the
    // context `cmod build` makes for the same flags.
    let root = super::build::root_package(
        &config,
        &flags.features,
        flags.no_default_features,
        &Shell::new(Verbosity::Quiet),
    )?;
    let sources = runner::discover_build_sources(&config.root, &root.build)?;

    // Find the module
    let mut found_node: Option<ModuleNode> = None;
    for source in &sources {
        if let Ok(Some(name)) = runner::extract_module_name(source) {
            if name == module_name {
                let kind = runner::classify_source(source)?;
                found_node = Some(ModuleNode {
                    id: name.clone(),
                    name: name.clone(),
                    kind,
                    source: source.clone(),
                    package: config.manifest.package.name.clone(),
                    imports: vec![],
                    partition_of: None,
                });
                break;
            }
        }
        // Also check by filename stem
        if let Some(stem) = source.file_stem().and_then(|s| s.to_str()) {
            if stem == module_name {
                let kind = runner::classify_source(source)?;
                found_node = Some(ModuleNode {
                    id: module_name.clone(),
                    name: module_name.clone(),
                    kind,
                    source: source.clone(),
                    package: config.manifest.package.name.clone(),
                    imports: vec![],
                    partition_of: None,
                });
                break;
            }
        }
    }

    // An assembly unit (ADR 0005), by file stem or name, when no C or C++
    // unit has that name.
    let assembly = super::common::package_assembly(
        &config.root,
        &config.manifest,
        &root.build,
        &super::build::manifest_compiler(&config),
    )?;
    let found_asm = found_node.is_none().then(|| {
        assembly.iter().find(|file| {
            file.file_stem().and_then(|s| s.to_str()) == Some(module_name.as_str())
                || file.file_name().and_then(|s| s.to_str()) == Some(module_name.as_str())
        })
    });
    let (node_source, sources) = match (&found_node, found_asm.flatten()) {
        (Some(node), _) => {
            println!("Module: {}", node.name);
            println!("Source: {}", node.source.display());
            println!("Kind:   {:?}", node.kind);
            (node.source.clone(), sources)
        }
        (None, Some(file)) => {
            println!("Module: {}", module_name);
            println!("Source: {}", file.display());
            println!("Kind:   Assembly");
            (file.clone(), assembly.clone())
        }
        (None, None) => {
            return Err(CmodError::Other(format!(
                "module '{}' not found in source tree",
                module_name
            )))
        }
    };
    println!();

    // Ask the build itself: a dry run makes the same decisions `cmod build`
    // would (sources, headers, imported BMIs, flags, outputs), for this
    // package and its dependencies, without building anything.
    let report = Arc::new(DryRunReport::default());
    super::build::run(
        false,
        flags.locked,
        flags.offline,
        shell,
        flags.target.clone(),
        0,
        false,
        None,
        true,
        false,
        false,
        &flags.features,
        flags.no_default_features,
        flags.no_cache,
        false,
        vec![],
        Some(report.clone()),
        false,
    )?;

    // This package's own steps for the module: dependencies can have
    // sources whose (file-stem) module names collide with ours.
    let entries: Vec<DryRunEntry> = report
        .entries()
        .into_iter()
        .filter(|e| e.source.as_ref().is_some_and(|s| sources.contains(s)))
        .filter(|e| {
            e.module.as_deref() == Some(module_name.as_str())
                || e.source.as_ref() == Some(&node_source)
        })
        .collect();

    let profile_name = match config.profile {
        Profile::Debug => "debug",
        Profile::Release => "release",
    };
    let reasons: Vec<String> = entries
        .iter()
        .filter_map(|e| {
            let reason = e.reason.as_ref()?;
            let source = e
                .source
                .as_deref()
                .map(super::build::display_relative)
                .unwrap_or_default();
            let why = match reason {
                RebuildReason::GeneratedHeaderWillChange(header) => generated_by(&report, header)
                    .map(|by| format!("; {}", by))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            Some(format!("{}: {}{}", source, reason, why))
        })
        .collect();

    if reasons.is_empty() {
        println!("  Status: UP TO DATE — no rebuild needed");
        println!("  Profile: {}", profile_name);
    } else {
        println!("  Status: NEEDS REBUILD");
        println!("  Profile: {}", profile_name);
        println!("  Reasons:");
        for (i, reason) in reasons.iter().enumerate() {
            println!("    {}. {}", i + 1, reason);
        }
    }
    if verbose {
        println!();
        super::build::print_dry_run(&report);
    }

    Ok(())
}

/// What would write the generated header `header` again in the dry run of
/// `report`, and why: a `[[generate]]` tool step that would run (ADR 0006
/// section 10, `explain` reaches steps through included headers), or a
/// template that would be rendered again (ADR 0003).
fn generated_by(report: &DryRunReport, header: &std::path::Path) -> Option<String> {
    let same = |p: &std::path::Path| {
        p == header
            || p.canonicalize().ok().as_deref() == Some(header)
            || header.canonicalize().ok().as_deref() == Some(p)
    };
    if let Some(step) = report
        .steps()
        .into_iter()
        .find(|s| s.reason.is_some() && s.outputs.iter().any(|o| same(o)))
    {
        return Some(format!(
            "{} of {} would run its tool {} ({})",
            step.label,
            step.package,
            step.tool,
            step.reason.as_ref()?
        ));
    }
    let template = report
        .headers()
        .into_iter()
        .find(|h| h.reason.is_some() && same(&h.path))?;
    Some(format!(
        "{} of {} would be rendered again ({})",
        template.output,
        template.package,
        template.reason.as_ref()?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmod_core::shell::Shell;

    #[test]
    fn test_explain_module_not_found() {
        let tmp = tempfile::TempDir::new().unwrap();
        let toml = "[package]\nname = \"test\"\nversion = \"0.1.0\"\n";
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();

        let original = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();

        let shell = Shell::new(Verbosity::Normal);
        let result = run(
            "nonexistent_module".to_string(),
            &shell,
            &BuildFlags::default(),
        );
        assert!(result.is_err());

        std::env::set_current_dir(original).unwrap();
    }
}
