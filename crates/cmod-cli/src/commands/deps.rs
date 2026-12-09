use std::collections::{BTreeMap, BTreeSet};

use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::{LockedPackage, Lockfile};
use cmod_core::manifest::Manifest;
use cmod_core::shell::Shell;
use cmod_resolver::{Resolver, VersionConflict};

/// The build edges (ADR 0006) the lock alone does not hold: the tools of
/// the manifest the lock was resolved from
/// ([`super::resolve::resolution_manifest`]), and what follows from them.
#[derive(Default)]
struct BuildEdges {
    /// The root's dependencies, which no lock entry names either.
    root_deps: BTreeSet<String>,
    /// The root's build-dependencies that are not also its dependencies:
    /// no lock entry names them.
    root_tools: BTreeSet<String>,
    /// The packages only tools need ([`Lockfile::build_only_packages`]).
    build_only: BTreeSet<String>,
}

impl BuildEdges {
    fn new(manifest: &Manifest, lockfile: &Lockfile) -> Self {
        let declared = manifest.all_dependencies();
        let root_deps = declared.keys().cloned().collect();
        let root_tools = manifest
            .build_dependencies
            .keys()
            .filter(|name| !declared.contains_key(*name))
            .cloned()
            .collect();
        let build_only = lockfile.build_only_packages(
            declared.keys().map(String::as_str),
            manifest.build_dependencies.keys().map(String::as_str),
        );
        BuildEdges {
            root_deps,
            root_tools,
            build_only,
        }
    }

    fn root_deps(&self) -> BTreeSet<&str> {
        self.root_deps.iter().map(String::as_str).collect()
    }

    fn root_tools(&self) -> BTreeSet<&str> {
        self.root_tools.iter().map(String::as_str).collect()
    }

    /// The lines `--why` prints for `dep_name` ([`Resolver::explain_dep`]).
    fn explain(&self, lockfile: &Lockfile, dep_name: &str) -> Vec<String> {
        Resolver::explain_dep(
            lockfile,
            dep_name,
            &self.root_deps(),
            &self.root_tools(),
            &self.build_only,
        )
    }
}

/// Run `cmod deps` — display the dependency graph.
pub fn run(
    tree: bool,
    why: Option<String>,
    conflicts: bool,
    shell: &Shell,
) -> Result<(), CmodError> {
    let cwd = std::env::current_dir()?;
    let config = Config::load(&cwd)?;

    let lockfile =
        Lockfile::load(&config.lockfile_path).map_err(|_| CmodError::LockfileNotFound)?;

    // The root's own tools, which no lock entry names; for a workspace,
    // its members' too, as the lock was resolved from them.
    let edges = || -> Result<BuildEdges, CmodError> {
        let manifest = super::resolve::resolution_manifest(&config)?;
        Ok(BuildEdges::new(&manifest, &lockfile))
    };
    // The flat list and `--why` read only the lock otherwise: members
    // whose manifests cannot be combined cost them the `(build)` marks,
    // not their output.
    let lock_edges = || edges().unwrap_or_default();

    // --why <dep>: explain why a dependency is included
    if let Some(dep_name) = why {
        let reasons = lock_edges().explain(&lockfile, &dep_name);
        if reasons.is_empty() {
            shell.status(
                "Deps",
                format!("'{}' is not in the dependency graph", dep_name),
            );
        } else {
            for reason in &reasons {
                println!("  {}", reason);
            }
        }
        return Ok(());
    }

    // --conflicts: show shared transitive deps
    if conflicts {
        let found = Resolver::check_conflicts(&lockfile);
        if found.is_empty() {
            shell.status("Deps", "no version conflicts detected");
        } else {
            print!("{}", render_conflicts(&found));
        }
        return Ok(());
    }

    if lockfile.is_empty() {
        shell.status("Deps", "no dependencies");
        return Ok(());
    }

    if tree {
        print_tree(
            &config.manifest.package.name,
            &config.manifest.package.version,
            &lockfile,
            &edges()?.root_tools(),
        );
    } else {
        print!("{}", render_flat(&lockfile, &lock_edges().build_only));
    }

    Ok(())
}

/// The shared dependencies `--conflicts` lists, one per line with what
/// requires it; a requester through a build edge (ADR 0006) is marked
/// `(build)`.
fn render_conflicts(found: &[VersionConflict]) -> String {
    let mut out = String::new();
    for c in found {
        let requesters: Vec<String> = c
            .requesters
            .iter()
            .map(|r| {
                if c.build_requesters.contains(r) {
                    format!("{} (build)", r)
                } else {
                    r.clone()
                }
            })
            .collect();
        out.push_str(&format!(
            "  {} v{} — required by: {}\n",
            c.package,
            c.resolved_version,
            requesters.join(", ")
        ));
    }
    out
}

/// Dependencies as a flat list. A package only tools need (`build_only`,
/// ADR 0006) is marked `(build)`.
fn render_flat(lockfile: &Lockfile, build_only: &BTreeSet<String>) -> String {
    let mut out = String::new();
    for pkg in &lockfile.packages {
        let source_info = if let Some(ref commit) = pkg.commit {
            format!(
                "{}#{}",
                pkg.repo.as_deref().unwrap_or("?"),
                &commit[..8.min(commit.len())]
            )
        } else {
            "local".to_string()
        };
        let kind = if build_only.contains(&pkg.name) {
            " (build)"
        } else {
            ""
        };
        out.push_str(&format!(
            "{} v{} ({}){}\n",
            pkg.name, pkg.version, source_info, kind
        ));
    }
    out.push('\n');
    out.push_str(&format!(
        "{} dependencies total.\n",
        lockfile.packages.len()
    ));
    out
}

/// Print dependencies as an indented tree with box-drawing characters.
///
/// A build-dependency (ADR 0006), reached through a `build_deps` edge or
/// one of the root's `root_tools`, is marked `(build)`: a tool the build
/// runs, not a library linked in.
fn print_tree(
    root_name: &str,
    root_version: &str,
    lockfile: &Lockfile,
    root_tools: &BTreeSet<&str>,
) {
    // Build an index of packages by name
    let pkg_map: BTreeMap<&str, &LockedPackage> = lockfile
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();

    // Find root-level deps (not a transitive dep of any other package)
    let all_transitive: BTreeSet<&str> = lockfile
        .packages
        .iter()
        .flat_map(|p| p.deps.iter().chain(&p.build_deps).map(|d| d.as_str()))
        .collect();

    let root_deps: Vec<&LockedPackage> = lockfile
        .packages
        .iter()
        .filter(|p| !all_transitive.contains(p.name.as_str()))
        .collect();

    println!("{} v{}", root_name, root_version);

    let total = root_deps.len();
    for (i, pkg) in root_deps.iter().enumerate() {
        let is_last = i == total - 1;
        let build = root_tools.contains(pkg.name.as_str());
        print_tree_node(pkg, &pkg_map, "", is_last, build, &mut BTreeSet::new());
    }
}

/// Recursively print a tree node.
fn print_tree_node(
    pkg: &LockedPackage,
    pkg_map: &BTreeMap<&str, &LockedPackage>,
    indent: &str,
    is_last: bool,
    build: bool,
    visited: &mut BTreeSet<String>,
) {
    let connector = if is_last { "└── " } else { "├── " };
    let child_indent = if is_last {
        format!("{}    ", indent)
    } else {
        format!("{}│   ", indent)
    };

    let kind = if build { " (build)" } else { "" };
    println!(
        "{}{}{} v{}{}",
        indent, connector, pkg.name, pkg.version, kind
    );

    // Avoid infinite recursion on cycles
    if !visited.insert(pkg.name.clone()) {
        return;
    }

    let edges: Vec<(&String, bool)> = pkg
        .deps
        .iter()
        .map(|d| (d, false))
        .chain(pkg.build_deps.iter().map(|d| (d, true)))
        .collect();
    let total = edges.len();
    for (j, (dep_name, build)) in edges.into_iter().enumerate() {
        let dep_is_last = j == total - 1;
        if let Some(dep_pkg) = pkg_map.get(dep_name.as_str()) {
            print_tree_node(dep_pkg, pkg_map, &child_indent, dep_is_last, build, visited);
        } else {
            let dep_connector = if dep_is_last {
                "└── "
            } else {
                "├── "
            };
            println!("{}{}{} (unresolved)", child_indent, dep_connector, dep_name);
        }
    }

    visited.remove(&pkg.name);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, deps: &[&str], build_deps: &[&str]) -> LockedPackage {
        LockedPackage {
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: None,
            repo: Some(format!("https://github.com/x/{name}")),
            commit: Some("0123456789abcdef".to_string()),
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: deps.iter().map(|d| d.to_string()).collect(),
            features: vec![],
            build_deps: build_deps.iter().map(|d| d.to_string()).collect(),
        }
    }

    /// `app` depends on `calc` and `support`; `calc` builds with `mkinc`,
    /// which links `support` and `util`; the root runs `gen`.
    fn lock_and_manifest() -> (Lockfile, Manifest) {
        let mut lockfile = Lockfile::new();
        for pkg in [
            package("calc", &[], &["mkinc"]),
            package("gen", &[], &[]),
            package("mkinc", &["support", "util"], &[]),
            package("support", &[], &[]),
            package("util", &[], &[]),
        ] {
            lockfile.upsert_package(pkg);
        }
        let manifest = Manifest::from_str(
            "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n\
             [dependencies]\ncalc = { git = \"https://github.com/x/calc\", version = \"^1\" }\n\
             support = { git = \"https://github.com/x/support\", version = \"^1\" }\n\n\
             [build-dependencies]\ngen = { git = \"https://github.com/x/gen\", version = \"^1\" }\n",
        )
        .unwrap();
        (lockfile, manifest)
    }

    #[test]
    fn test_build_edges_from_the_manifest() {
        let (lockfile, manifest) = lock_and_manifest();
        let edges = BuildEdges::new(&manifest, &lockfile);
        assert_eq!(edges.root_tools(), BTreeSet::from(["gen"]));
        assert_eq!(
            edges.build_only,
            BTreeSet::from(["gen", "mkinc", "util"].map(String::from))
        );
    }

    /// #194: `--why` agrees with the flat list on a dependency of the root
    /// that a tool also needs; with no manifest to read, it says only what
    /// the lock does.
    #[test]
    fn test_why_names_the_root_dependencies() {
        let (lockfile, manifest) = lock_and_manifest();
        let edges = BuildEdges::new(&manifest, &lockfile);
        assert_eq!(
            edges.explain(&lockfile, "support"),
            [
                "mkinc (v1.0.0) depends on support (build)",
                "support is a direct dependency"
            ]
        );
        assert_eq!(
            edges.explain(&lockfile, "calc"),
            ["calc is a direct dependency"]
        );
        assert_eq!(
            BuildEdges::default().explain(&lockfile, "support"),
            ["mkinc (v1.0.0) depends on support"]
        );
    }

    /// ADR 0006 (#194): the flat list marks the packages only tools need;
    /// without build edges it is as it was.
    #[test]
    fn test_flat_list_marks_build_only_packages() {
        let (lockfile, manifest) = lock_and_manifest();
        let edges = BuildEdges::new(&manifest, &lockfile);
        assert_eq!(
            render_flat(&lockfile, &edges.build_only),
            "calc v1.0.0 (https://github.com/x/calc#01234567)\n\
             gen v1.0.0 (https://github.com/x/gen#01234567) (build)\n\
             mkinc v1.0.0 (https://github.com/x/mkinc#01234567) (build)\n\
             support v1.0.0 (https://github.com/x/support#01234567)\n\
             util v1.0.0 (https://github.com/x/util#01234567) (build)\n\
             \n\
             5 dependencies total.\n"
        );
        let mut plain = Lockfile::new();
        let mut local = package("fmt", &[], &[]);
        local.commit = None;
        plain.upsert_package(local);
        assert_eq!(
            render_flat(&plain, &BTreeSet::new()),
            "fmt v1.0.0 (local)\n\n1 dependencies total.\n"
        );
    }

    /// ADR 0006 (#194): `--conflicts` counts a build edge and marks it.
    #[test]
    fn test_conflicts_mark_build_requesters() {
        let (mut lockfile, _) = lock_and_manifest();
        lockfile.upsert_package(package("other", &["mkinc", "support"], &[]));
        let found = Resolver::check_conflicts(&lockfile);
        assert_eq!(
            render_conflicts(&found),
            "  mkinc v1.0.0 — required by: calc (build), other\n  \
             support v1.0.0 — required by: mkinc, other\n"
        );
    }
}
