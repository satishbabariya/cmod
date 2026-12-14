use cmod_core::error::CmodError;
use cmod_core::lockfile::Lockfile;
use cmod_core::shell::Shell;
use cmod_security::sbom;

/// Run `cmod sbom` — generate a Software Bill of Materials.
pub fn run(output_path: Option<String>, shell: &Shell) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = super::common::load_config(&cwd, shell)?;

    // Load the lockfile
    let lockfile = if config.lockfile_path.exists() {
        Lockfile::load(&config.lockfile_path)?
    } else {
        shell.verbose("SBOM", "no lockfile found, generating with no dependencies");
        Lockfile::new()
    };

    shell.verbose(
        "Generating",
        format!(
            "SBOM for {} v{} ({} packages)",
            config.manifest.package.name,
            config.manifest.package.version,
            lockfile.packages.len(),
        ),
    );

    // What the lock was resolved from, but `[dev-dependencies]`: for a
    // workspace, its members' dependencies and build-dependencies count as
    // the root's, so a member's tools are excluded from what the workspace
    // ships, and so are the packages only tests use (#256).
    let manifest = super::resolve::shipped_manifest(&config)?;
    let bom = sbom::generate_sbom(&manifest, &lockfile)?;
    let json = sbom::sbom_to_json(&bom)?;

    match output_path {
        Some(path) => {
            std::fs::write(&path, &json)?;
            shell.status("SBOM", format!("written to {}", path));
        }
        None => {
            // Print to stdout
            println!("{}", json);
        }
    }

    Ok(())
}
