//! Host tools (ADR 0006): which packages run code at build time and where
//! they come from, the consent a fetched one needs (`[security]
//! build_tools`, [`consent`]) checked before a build builds anything and
//! again where code runs, the same check on a new lock (`--allow-build-tools`)
//! and in `cmod audit`, and host builds of the tools `[[generate]]` steps
//! run.
//!
//! A build's [`HostBuilds`] is made with its root ([`PackageCfg::root`])
//! and shared by every package of the build through its [`PackageCfg`].

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use cmod_build::compiler::BackendConfig;
use cmod_build::host::{self as host_files, ToolState};
use cmod_build::incremental::RebuildReason;
use cmod_build::runner::DryRunReport;
use cmod_core::cfg::CfgContext;
use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::lockfile::LockedPackage;
use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::{Dependency, Manifest, ToolStep};
use cmod_core::shell::{Shell, Verbosity};
use cmod_core::types::{sanitize_package_name_for_path, BuildType, Compiler, Profile};
use cmod_security::policy::{build_tools_entry, BuildToolsPolicy};

#[cfg(test)]
use super::common::MissingConsent;
use super::common::{BuildPackages, FeaturePlan, PackageCfg, Side};

/// Where a package that runs at build time comes from (ADR 0006 section
/// 9): locality is decided by how the build reaches a package, never by
/// how it is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The root, a workspace member, or a path dependency reached only
    /// through local packages; in `dir`.
    Local { dir: PathBuf },
    /// Reached through a git or vendored package, whatever its own
    /// declaration: `repo` and `commit` are those of the git package it
    /// is, or whose checkout holds it (a path sub-package), which is
    /// locked as `via`. `commit` is `None` before the package is locked.
    Fetched {
        repo: String,
        commit: Option<String>,
        via: String,
    },
}

/// Why a package runs at build time.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// It declares `[build-dependencies]`, whose tools its `[[generate]]`
    /// steps run.
    RunsTools,
    /// It is a tool: a build-dependency of the package `declarer`.
    Tool { declarer: String },
    /// It is in the host closure of the tool `tool`: built for the host
    /// with it, through `[dependencies]` or `[build-dependencies]`.
    InClosureOf { tool: String },
}

/// A package whose code runs on the user's machine during the build (ADR
/// 0006 section 9): one that runs tools, a tool, or a package in a tool's
/// host closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildTimePackage {
    /// Its locked name, or its own name for the root or a member.
    pub name: String,
    pub origin: Origin,
    pub roles: BTreeSet<Role>,
    /// Its `[[generate]]` tool steps, those of every `[[target.*.generate]]`
    /// block included, matching or not (ADR 0006, Amendment 1), as
    /// `(index, step)`, when its manifest was read: a fetched package that
    /// is not on disk is known from `cmod.lock` alone.
    pub steps: Vec<(usize, ToolStep)>,
    /// Its directory, canonical, when known: where its steps run and its
    /// tool builds from. A fetched package not on disk has none.
    pub dir: Option<PathBuf>,
    /// For a fetched package, the checkout (or vendored copy) of the git
    /// package it is or is inside, when on disk: the URL that checkout was
    /// cloned from must be the locked one, and it must be the locked
    /// commit, for consent ([`consent`]).
    pub checkout: Option<PathBuf>,
}

/// A package as [`build_time_packages`] knows it: one directory is one
/// package, however many declarations reach it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum NodeKey {
    /// A package whose directory is known, by canonical directory.
    Dir(PathBuf),
    /// A fetched one known only from the lock, by locked name.
    Locked(String),
}

struct Node {
    name: String,
    origin: Origin,
    dir: Option<PathBuf>,
    manifest: Option<Manifest>,
    /// The checkout of the fetched package this one is or is inside.
    checkout: Option<PathBuf>,
}

/// The edges out of each package on each side: `(side, package, whether
/// it is a build-dependency)`.
type Edges = HashMap<(Side, NodeKey), Vec<(Side, NodeKey, bool)>>;

/// One edge out of a package: the name it declares, the declaration (when
/// its manifest was read) and whether it is a build-dependency.
struct Edge {
    name: String,
    dep: Option<Dependency>,
    build: bool,
}

/// The packages a build of `roots` (the root and the workspace members,
/// each with its directory) runs at build time, with their origin and
/// roles, in name order: the one place that decides which packages run
/// code at build time and whether they are local (ADR 0006 section 9).
///
/// The graph is followed from the roots through both kinds of edge: on the
/// target side, the dependencies each manifest has in `cfg` (the build's
/// context; without one, every target's, as `cmod resolve` locks them) and
/// its build-dependencies; on the host side, every dependency
/// of a host package (whatever its target blocks match; the host's triple
/// is not needed here) and its build-dependencies. A package is local when
/// it is a root or a path dependency reached only through local packages;
/// anything reached through a git (or vendored) package is fetched,
/// including a path sub-package inside its checkout, which reports the
/// checkout's URL. Fetched wins: a directory that is also declared by path
/// from a local package, or that lies inside a fetched package's
/// directory, is fetched ([`mark_fetched`]).
///
/// Nothing is fetched: a git package's manifest is read only from the
/// checkout the build's walk found (`packages`); a package without one is
/// followed through `lockfile`'s `deps` and `build_deps`.
pub fn build_time_packages(
    roots: &[(Manifest, PathBuf)],
    packages: &BuildPackages,
    lockfile: Option<&Lockfile>,
    cfg: Option<&CfgContext>,
) -> Result<Vec<BuildTimePackage>, CmodError> {
    let mut nodes: BTreeMap<NodeKey, Node> = BTreeMap::new();
    let mut edges: Edges = HashMap::new();
    let mut queue: Vec<(Side, NodeKey)> = Vec::new();
    let mut root_keys: BTreeSet<NodeKey> = BTreeSet::new();

    for (manifest, dir) in roots {
        let key = NodeKey::Dir(canonical(dir));
        root_keys.insert(key.clone());
        nodes.entry(key.clone()).or_insert_with(|| Node {
            name: manifest.package.name.clone(),
            origin: Origin::Local { dir: dir.clone() },
            dir: Some(dir.clone()),
            manifest: Some(manifest.clone()),
            checkout: None,
        });
        queue.push((Side::Target, key));
    }

    while let Some((side, key)) = queue.pop() {
        if edges.contains_key(&(side, key.clone())) {
            continue;
        }
        let node = &nodes[&key];
        let out: Vec<Edge> = match &node.manifest {
            Some(manifest) => {
                let deps = match (side, cfg) {
                    (Side::Target, Some(cfg)) => manifest.dependencies_for(cfg),
                    _ => manifest.all_dependencies(),
                };
                let tools = manifest.build_dependencies.clone();
                deps.into_iter()
                    .map(|(name, dep)| (name, dep, false))
                    .chain(tools.into_iter().map(|(name, dep)| (name, dep, true)))
                    .map(|(name, dep, build)| Edge {
                        name,
                        dep: Some(dep),
                        build,
                    })
                    .collect()
            }
            None => match lockfile.and_then(|l| l.find_package(&node.name)) {
                Some(pkg) => pkg
                    .deps
                    .iter()
                    .map(|d| (d, false))
                    .chain(pkg.build_deps.iter().map(|d| (d, true)))
                    .map(|(name, build)| Edge {
                        name: name.clone(),
                        dep: None,
                        build,
                    })
                    .collect(),
                None => Vec::new(),
            },
        };
        let mut children = Vec::new();
        for edge in out {
            let Some((child_key, child)) = child_node(&nodes[&key], &edge, packages, lockfile)?
            else {
                continue;
            };
            match nodes.entry(child_key.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(child);
                }
                // The same directory, reached again: found to be a git
                // package now, it is fetched, under its locked name.
                Entry::Occupied(mut slot) => {
                    let known = slot.get_mut();
                    if matches!(known.origin, Origin::Local { .. })
                        && matches!(child.origin, Origin::Fetched { .. })
                        && !root_keys.contains(&child_key)
                    {
                        known.origin = child.origin;
                        known.name = child.name;
                        known.checkout = child.checkout;
                    }
                }
            }
            let child_side = if edge.build { Side::Host } else { side };
            children.push((child_side, child_key.clone(), edge.build));
            queue.push((child_side, child_key));
        }
        edges.insert((side, key), children);
    }
    mark_fetched(&mut nodes, &edges, &root_keys);

    let mut roles: BTreeMap<NodeKey, BTreeSet<Role>> = BTreeMap::new();
    for ((_, from), out) in &edges {
        for (_, tool, _) in out.iter().filter(|(_, _, build)| *build) {
            roles
                .entry(from.clone())
                .or_default()
                .insert(Role::RunsTools);
            roles.entry(tool.clone()).or_default().insert(Role::Tool {
                declarer: nodes[from].name.clone(),
            });
            // The tool's host closure.
            let tool_name = nodes[tool].name.clone();
            let mut seen = BTreeSet::new();
            let mut todo = vec![(Side::Host, tool.clone())];
            while let Some(at) = todo.pop() {
                for (side, next, _) in edges.get(&at).into_iter().flatten() {
                    if next != tool && seen.insert(next.clone()) {
                        roles
                            .entry(next.clone())
                            .or_default()
                            .insert(Role::InClosureOf {
                                tool: tool_name.clone(),
                            });
                        todo.push((*side, next.clone()));
                    }
                }
            }
        }
    }

    let mut found: Vec<BuildTimePackage> = roles
        .into_iter()
        .map(|(key, roles)| {
            let node = &nodes[&key];
            BuildTimePackage {
                name: node.name.clone(),
                origin: node.origin.clone(),
                roles,
                steps: node
                    .manifest
                    .iter()
                    .flat_map(|m| m.all_tool_steps())
                    .collect(),
                dir: node.dir.as_deref().map(canonical),
                checkout: node.checkout.clone(),
            }
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The package `edge` of `parent` leads to, with its key, or `None` when
/// it cannot be told (a path dependency of a package whose directory is
/// unknown, or a name neither declared with a path nor locked).
fn child_node(
    parent: &Node,
    edge: &Edge,
    packages: &BuildPackages,
    lockfile: Option<&Lockfile>,
) -> Result<Option<(NodeKey, Node)>, CmodError> {
    let locked = lockfile.and_then(|l| l.find_package(&edge.name));
    let path: Option<PathBuf> = match &edge.dep {
        Some(dep) => dep.path().map(Path::to_path_buf),
        None => locked
            .and_then(|pkg| pkg.repo.as_deref()?.strip_prefix("path:"))
            .map(PathBuf::from),
    };
    let load = |dir: &Path| -> Result<Option<Manifest>, CmodError> {
        let file = dir.join("cmod.toml");
        if file.is_file() {
            Manifest::load(&file).map(Some)
        } else {
            Ok(None)
        }
    };
    // Keyed by directory whenever it is known, so that two declarations
    // of one directory are one package.
    let key_of = |dir: &Option<PathBuf>| match dir {
        Some(dir) => NodeKey::Dir(canonical(dir)),
        None => NodeKey::Locked(edge.name.clone()),
    };
    if let Some(path) = path {
        let dir = parent.dir.as_ref().map(|d| d.join(&path));
        return Ok(Some(match &parent.origin {
            Origin::Local { .. } => {
                let Some(dir) = dir else {
                    return Ok(None);
                };
                let manifest = load(&dir)?;
                (
                    NodeKey::Dir(canonical(&dir)),
                    Node {
                        name: manifest
                            .as_ref()
                            .map_or(edge.name.clone(), |m| m.package.name.clone()),
                        origin: Origin::Local { dir: dir.clone() },
                        dir: Some(dir),
                        manifest,
                        checkout: None,
                    },
                )
            }
            // A path sub-package of a fetched package is fetched, from the
            // same repository, and stays inside its checkout.
            Origin::Fetched { .. } => {
                let dir = match (&parent.dir, &parent.checkout) {
                    (Some(parent_dir), Some(checkout)) => {
                        Some(cmod_resolver::resolver::path_dependency_dir(
                            Some(&canonical(checkout)),
                            &canonical(parent_dir),
                            &edge.name,
                            &path,
                        )?)
                    }
                    _ => dir,
                };
                let manifest = match &dir {
                    Some(dir) => load(dir)?,
                    None => None,
                };
                (
                    key_of(&dir),
                    Node {
                        name: edge.name.clone(),
                        origin: parent.origin.clone(),
                        dir,
                        manifest,
                        checkout: parent.checkout.clone(),
                    },
                )
            }
        }));
    }
    let declared_git = match &edge.dep {
        Some(Dependency::Detailed(d)) => d.git.clone(),
        _ => None,
    };
    if locked.is_none() && edge.dep.is_none() {
        return Ok(None);
    }
    // Only where the build's walk found it: a tool's checkout is never
    // asked for here.
    let dir = packages.checkout_of(&edge.name).map(Path::to_path_buf);
    let manifest = match &dir {
        Some(dir) => packages.manifest(dir)?,
        None => None,
    };
    Ok(Some((
        key_of(&dir),
        Node {
            name: edge.name.clone(),
            origin: Origin::Fetched {
                repo: locked
                    .and_then(|p| p.repo.clone())
                    .or(declared_git)
                    .unwrap_or_else(|| edge.name.clone()),
                commit: locked.and_then(|p| p.commit.clone()),
                via: edge.name.clone(),
            },
            checkout: dir.clone(),
            dir,
            manifest,
        },
    )))
}

/// Make fetched every package but a root that the walk found local and
/// that is fetched code all the same (ADR 0006 section 9: fetched wins):
/// one reached from a fetched package through an edge the walk had
/// already followed from a local package, or one whose directory is
/// inside a fetched package's (a path into a git checkout or a vendored
/// copy). Each takes the origin of the fetched package it is reached
/// through or lies inside, and passes it on, until nothing changes.
fn mark_fetched(nodes: &mut BTreeMap<NodeKey, Node>, edges: &Edges, root_keys: &BTreeSet<NodeKey>) {
    loop {
        // Each fetched directory, with its origin and the checkout that
        // holds it.
        type Fetched<'n> = (&'n Path, (&'n Origin, &'n Option<PathBuf>));
        let fetched_dirs: Vec<Fetched<'_>> = nodes
            .iter()
            .filter_map(|(key, node)| match (key, &node.origin) {
                (NodeKey::Dir(dir), Origin::Fetched { .. }) => {
                    Some((dir.as_path(), (&node.origin, &node.checkout)))
                }
                _ => None,
            })
            .collect();
        let mut updates: BTreeMap<NodeKey, (Origin, Option<PathBuf>)> = BTreeMap::new();
        for (key, node) in nodes.iter() {
            if root_keys.contains(key) || matches!(node.origin, Origin::Fetched { .. }) {
                continue;
            }
            if let NodeKey::Dir(dir) = key {
                if let Some((_, (origin, checkout))) =
                    fetched_dirs.iter().find(|(d, _)| dir.starts_with(d))
                {
                    updates.insert(key.clone(), ((*origin).clone(), (*checkout).clone()));
                }
            }
        }
        for ((_, from), out) in edges {
            let from = &nodes[from];
            if !matches!(from.origin, Origin::Fetched { .. }) {
                continue;
            }
            for (_, to, _) in out {
                if !root_keys.contains(to) && matches!(nodes[to].origin, Origin::Local { .. }) {
                    updates
                        .entry(to.clone())
                        .or_insert_with(|| (from.origin.clone(), from.checkout.clone()));
                }
            }
        }
        if updates.is_empty() {
            return;
        }
        for (key, (origin, checkout)) in updates {
            if let Some(node) = nodes.get_mut(&key) {
                node.origin = origin;
                node.checkout = checkout;
            }
        }
    }
}

/// Why a fetched package may not run code at build time ([`consent`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The root's `[security] build_tools` does not list its repository,
    /// or what the walk found is not what the lock says (not locked, or
    /// locked from another repository or at another commit).
    Unlisted,
    /// Its repository is listed, but its checkout (or vendored copy) on
    /// disk is not the locked commit, or cannot be read: why, in words.
    /// Consent is for the commit the lock pins, the one reviewed.
    NotAsLocked(String),
}

/// Whether `p` may run code at build time (ADR 0006 section 9): the one
/// place that decides it, for the check before the build
/// ([`check_consent`]), the checks where code is about to run
/// ([`HostBuilds::check_may_run`]) and `cmod audit`.
///
/// A local package may. A fetched one may only when the root's `[security]
/// build_tools` (`policy`) lists its repository: the one its lock entry (or,
/// for a path sub-package, that of the git package whose checkout holds
/// it) was resolved from, at the commit `lockfile` locks; and, when it is
/// on disk, only as that commit: a git checkout's HEAD must be the locked
/// commit and its origin (the URL it was cloned from) the locked
/// repository, and a vendored copy must be the locked commit
/// ([`super::common::verify_vendored_commit`]). A checkout moved to another commit
/// (by a refused `cmod update`, or by hand) never runs under the consent
/// given to the locked one. Anything else fails closed: a package not
/// locked, a lock entry that does not say what the walk found, a checkout
/// that cannot be read.
pub fn consent(
    p: &BuildTimePackage,
    policy: &BuildToolsPolicy,
    lockfile: Option<&Lockfile>,
) -> Result<(), Refusal> {
    let Origin::Fetched { repo, commit, via } = &p.origin else {
        return Ok(());
    };
    let Some(commit) = commit else {
        return Err(Refusal::Unlisted);
    };
    let Some(locked) = lockfile.and_then(|l| l.find_package(via)) else {
        return Err(Refusal::Unlisted);
    };
    if locked.repo.as_deref() != Some(repo.as_str()) || locked.commit.as_deref() != Some(commit) {
        return Err(Refusal::Unlisted);
    }
    if !policy.covers(repo, None) {
        return Err(Refusal::Unlisted);
    }
    let origin = match &p.checkout {
        Some(dir) => checkout_as_locked(locked, commit, dir).map_err(Refusal::NotAsLocked)?,
        None => None,
    };
    if policy.covers(repo, origin.as_deref()) {
        Ok(())
    } else {
        Err(Refusal::Unlisted)
    }
}

/// Check that `dir`, the checkout or vendored copy of `locked`, is its
/// locked `commit`: a git checkout's HEAD, and a vendored copy's checksums
/// ([`super::common::verify_vendored_commit`]). Returns the URL a git checkout
/// was cloned from, if it says; or why it is not the locked commit.
fn checkout_as_locked(
    locked: &LockedPackage,
    commit: &str,
    dir: &Path,
) -> Result<Option<String>, String> {
    let short = |c: &str| c[..12.min(c.len())].to_string();
    let mut origin = None;
    if dir.join(".git").exists() {
        let repo = git2::Repository::open(dir)
            .map_err(|e| format!("its checkout {} cannot be read: {}", dir.display(), e))?;
        let head = repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map(|c| c.id().to_string())
            .map_err(|e| {
                format!(
                    "the HEAD of its checkout {} cannot be read: {}",
                    dir.display(),
                    e
                )
            })?;
        if head != commit {
            return Err(format!(
                "its checkout {} is at commit {}, but cmod.lock locks {}; `cmod build` checks \
                 out the locked commit again",
                dir.display(),
                short(&head),
                short(commit)
            ));
        }
        origin = cmod_resolver::git::checkout_origin(&repo);
    }
    super::common::verify_vendored_commit(locked, dir).map_err(|e| e.to_string())?;
    Ok(origin)
}

/// Fail, before anything is built or run, when a fetched package in
/// `found` would run code at build time without consent ([`consent`]).
///
/// The error ([`CmodError::SecurityViolation`], exit 3) lists, per package,
/// its repository and locked commit and why it runs at build time: its
/// steps (tool and arguments), or the tool it is with that tool's whole
/// host closure. It ends with the `[security] build_tools` line to add to
/// the root manifest: the entries it has, and the repositories missing. A
/// listed package whose checkout is not the locked commit
/// ([`Refusal::NotAsLocked`]) is listed apart, with why.
pub fn check_consent(
    found: &[BuildTimePackage],
    policy: &BuildToolsPolicy,
    lockfile: Option<&Lockfile>,
) -> Result<(), CmodError> {
    let mut missing: Vec<&BuildTimePackage> = Vec::new();
    let mut not_as_locked: Vec<String> = Vec::new();
    for p in found {
        match consent(p, policy, lockfile) {
            Ok(()) => {}
            Err(Refusal::Unlisted) => missing.push(p),
            Err(Refusal::NotAsLocked(why)) => {
                not_as_locked.push(format!("  {}; {}", describe_package(p, found), why))
            }
        }
    }
    if missing.is_empty() && not_as_locked.is_empty() {
        return Ok(());
    }
    let not_as_locked = if not_as_locked.is_empty() {
        String::new()
    } else {
        format!(
            "fetched packages that would run code at build time are on disk at another commit \
             than cmod.lock locks, which the root's [security] build_tools does not consent to \
             (ADR 0006):\n{}\n",
            not_as_locked.join("\n")
        )
    };
    if missing.is_empty() {
        return Err(CmodError::SecurityViolation {
            reason: not_as_locked.trim_end().to_string(),
        });
    }
    let mut entries: Vec<String> = policy.entries().map(str::to_string).collect();
    for p in &missing {
        if let Origin::Fetched {
            repo,
            commit: Some(_),
            ..
        } = &p.origin
        {
            let entry = build_tools_entry(repo);
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    let line = format!(
        "build_tools = [{}]",
        entries
            .iter()
            .map(|e| format!("\"{}\"", e.escape_debug()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Err(CmodError::SecurityViolation {
        reason: format!(
            "{}fetched packages would run code at build time, and the root manifest's \
             [security] build_tools does not list their repositories (ADR 0006):\n{}\n\
             after reviewing what they run, list their repositories in the root's cmod.toml:\n  \
             [security]\n  {}\n\
             consent is a review record, not a sandbox: a consented tool runs with your \
             permissions (see docs/guide/security.md)",
            not_as_locked,
            missing
                .iter()
                .map(|p| format!("  {}", describe_package(p, found)))
                .collect::<Vec<_>>()
                .join("\n"),
            line
        ),
    })
}

/// `p` in one line: its name, where it comes from (repository and locked
/// commit, and the git package it is inside), and why it runs at build
/// time ([`describe_roles`]).
pub fn describe_package(p: &BuildTimePackage, found: &[BuildTimePackage]) -> String {
    format!(
        "{} ({}): {}",
        p.name,
        describe_origin(p),
        describe_roles(p, found)
    )
}

/// Where `p` comes from, in words: `local` or its repository, commit and
/// the git package whose checkout holds it.
fn describe_origin(p: &BuildTimePackage) -> String {
    let Origin::Fetched { repo, commit, via } = &p.origin else {
        return "local".to_string();
    };
    let at = match commit {
        Some(c) => format!(" at {}", &c[..12.min(c.len())]),
        None => " (not locked; run `cmod resolve`)".to_string(),
    };
    let inside = if via != &p.name {
        format!(", inside {}", via)
    } else {
        String::new()
    };
    format!("{}{}{}", repo, at, inside)
}

/// Why `p` runs at build time, in words: the steps it runs (tool and
/// arguments), and for a tool, the package it is a tool of and its whole
/// host closure, from `found`.
fn describe_roles(p: &BuildTimePackage, found: &[BuildTimePackage]) -> String {
    p.roles
        .iter()
        .map(|role| match role {
            Role::RunsTools if p.steps.is_empty() => "declares [build-dependencies]".to_string(),
            Role::RunsTools => format!(
                "runs {}",
                p.steps
                    .iter()
                    .map(|(i, s)| format!("{} (`{} {}`)", s.label(*i), s.tool, s.args.join(" ")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Role::Tool { declarer } => {
                let closure: Vec<String> = found
                    .iter()
                    .filter(|q| {
                        q.roles.contains(&Role::InClosureOf {
                            tool: p.name.clone(),
                        })
                    })
                    .map(|q| format!("{} ({})", q.name, describe_origin(q)))
                    .collect();
                if closure.is_empty() {
                    format!("is a tool of {}, and needs no other package", declarer)
                } else {
                    format!(
                        "is a tool of {}, with the host closure [{}]",
                        declarer,
                        closure.join(", ")
                    )
                }
            }
            Role::InClosureOf { tool } => format!("is in the host closure of the tool {}", tool),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What a host build does besides building: the options of the build it is
/// part of.
#[derive(Clone, Copy)]
pub struct HostBuildOptions<'a> {
    pub jobs: usize,
    pub force: bool,
    pub remote_url: &'a Option<String>,
    pub no_cache: bool,
    /// A dry run builds nothing and reports the host build's units, marked
    /// `host`, with the rest.
    pub dry_run: &'a Option<Arc<DryRunReport>>,
}

/// A tool, built for the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTool {
    /// The `[build-dependencies]` key steps name it by.
    pub key: String,
    /// Its package's name.
    pub package: String,
    /// Its package's directory.
    pub root: PathBuf,
    /// The directory its host build writes to:
    /// `<root>/build/host/<triple>-<compiler>/`, or for a fetched tool
    /// `<build root>/build/host/<triple>-<compiler>/<name>-<commit>/`.
    pub host_dir: PathBuf,
    /// The executable: `<host_dir>/<package>` (`.exe` on Windows).
    pub path: PathBuf,
    /// The hash recorded when it was linked; `None` after a dry run.
    pub hash: Option<String>,
}

/// The host a build builds its tools for, worked out when a tool is first
/// needed.
#[derive(Debug)]
pub struct HostContext {
    /// The host triple, as the host compiler (or `HOST_TARGET`) says it;
    /// passed to Clang as `--target`.
    pub triple: String,
    /// `<triple>-<compiler>`, the directory under `build/host/`.
    pub dir_name: String,
    /// The `cfg(...)` context of a host package, without its features: the
    /// host triple, `release`, the root's compiler family.
    pub cfg: CfgContext,
    /// The build's feature plan, read for the host side.
    features: Arc<FeaturePlan>,
    /// `HOST_CXX`, the driver host builds use; `None` uses the target
    /// build's (Clang with `--target=<triple>`).
    pub driver: Option<PathBuf>,
    /// `HOST_SCAN_DEPS`, Clang's scanner for host builds; `None` uses the
    /// driver's (beside `HOST_CXX`, else the target build's).
    pub scanner: Option<PathBuf>,
}

/// The host side of one build (ADR 0006): which packages run at build
/// time, the checks made on them up front, and the host builds of tools,
/// each built at most once per build.
#[derive(Debug)]
pub struct HostBuilds {
    /// The root package's directory.
    root: PathBuf,
    /// Where the root's dependencies are fetched to: its `build/deps` and
    /// `vendor`, or its workspace's ([`Config::lock_root`]).
    fetched_dirs: [PathBuf; 2],
    /// The root's compiler family, which builds the tools too.
    compiler: Compiler,
    /// The root's context.
    target_cfg: CfgContext,
    packages: Arc<BuildPackages>,
    build_time: Vec<BuildTimePackage>,
    /// The root's `[security] build_tools`: the only consent that counts.
    policy: BuildToolsPolicy,
    /// The build's lock, which consent and fetched tools are read from.
    lockfile: Option<Lockfile>,
    context: OnceLock<Result<Arc<HostContext>, String>>,
    /// `HOST_CXX` and `HOST_TARGET`, read once.
    env: host_files::HostEnv,
    /// Why this build cannot build its host tools
    /// ([`HostBuilds::check_host`]), once checked: then no tool is built,
    /// and no step runs.
    refusal: OnceLock<String>,
    /// The tools built so far, by canonical package directory.
    built: Mutex<HashMap<PathBuf, HostTool>>,
    /// The tools being built, outermost first: a tool needing itself is a
    /// cycle (the resolver refuses one in a locked graph first).
    building: Mutex<Vec<PathBuf>>,
}

/// The packages a build of `config` in `cfg` runs at build time
/// ([`build_time_packages`]), over the packages its walk found: none
/// without a build-dependency, which the walk would have read or the lock
/// would hold.
pub fn find_build_time(
    config: &Config,
    cfg: &CfgContext,
    packages: &BuildPackages,
    lockfile: Option<&Lockfile>,
) -> Result<Vec<BuildTimePackage>, CmodError> {
    if !packages.has_build_dependencies(lockfile) {
        return Ok(Vec::new());
    }
    let roots = super::common::build_roots(config)?;
    build_time_packages(&roots, packages, lockfile, Some(cfg))
}

/// The git packages of `lockfile` whose checkouts a build needs to run
/// `found` and the walk did not ask for: fetched build-time packages known
/// from the lock alone (a tool, or a package in a tool's host closure, and
/// the git package a path sub-package of theirs is inside), in name order.
pub fn checkouts_to_find<'a>(
    found: &[BuildTimePackage],
    lockfile: Option<&'a Lockfile>,
) -> Vec<&'a LockedPackage> {
    let Some(lockfile) = lockfile else {
        return Vec::new();
    };
    let names: BTreeSet<&str> = found
        .iter()
        .filter_map(|p| match &p.origin {
            Origin::Fetched { via, .. } if p.checkout.is_none() => Some(via.as_str()),
            _ => None,
        })
        .collect();
    names
        .into_iter()
        .filter_map(|name| lockfile.find_package(name))
        .filter(|pkg| super::common::is_fetched(pkg))
        .collect()
}

impl HostBuilds {
    /// The host side of a build of `config` in `cfg` (the root's
    /// context), over the packages its walk found: which packages run at
    /// build time ([`find_build_time`]), and the consent the root gives
    /// (its `[security] build_tools`; a dependency's never counts). Nothing
    /// is built or checked, and no compiler is run.
    pub fn new(
        config: &Config,
        cfg: &CfgContext,
        packages: Arc<BuildPackages>,
        lockfile: Option<&Lockfile>,
    ) -> Result<Self, CmodError> {
        let build_time = find_build_time(config, cfg, &packages, lockfile)?;
        Ok(HostBuilds {
            root: config.root.clone(),
            fetched_dirs: [config.deps_dir(), config.vendor_dir()],
            compiler: super::build::manifest_compiler(config),
            target_cfg: cfg.clone(),
            packages,
            build_time,
            policy: BuildToolsPolicy::from_manifest(config.manifest.security.as_ref())?,
            lockfile: lockfile.cloned(),
            context: OnceLock::new(),
            env: host_files::HostEnv::from_env(),
            refusal: OnceLock::new(),
            built: Mutex::new(HashMap::new()),
            building: Mutex::new(Vec::new()),
        })
    }

    /// The packages this build runs at build time, with their origin: what
    /// consent (`[security] build_tools`) and `cmod audit` list.
    #[cfg(test)]
    pub fn build_time(&self) -> &[BuildTimePackage] {
        &self.build_time
    }

    /// The root's compiler family, which builds the tools and is what
    /// steps see as `CMOD_COMPILER`.
    pub fn compiler(&self) -> &Compiler {
        &self.compiler
    }

    /// The directory of the locked git package `name` as the build found
    /// it (a checkout or a vendored copy), for `{dep:<name>}` and fetched
    /// tools.
    pub fn checkout_of(&self, name: &str) -> Option<PathBuf> {
        self.packages.checkout_of(name).map(Path::to_path_buf)
    }

    /// The first package of the build that has a `[[generate]]` tool
    /// step, if any.
    pub fn first_with_steps(&self) -> Option<&BuildTimePackage> {
        self.build_time.iter().find(|p| !p.steps.is_empty())
    }

    /// The directories of the local packages this build builds for the
    /// host: its local tools and the local packages of their host
    /// closures, in the walk's order. `cmod compile-commands` describes
    /// their host builds, so editors index the tools (ADR 0006 section 10).
    pub fn local_host_packages(&self) -> Vec<PathBuf> {
        self.build_time
            .iter()
            .filter(|p| matches!(p.origin, Origin::Local { .. }))
            .filter(|p| {
                p.roles
                    .iter()
                    .any(|r| matches!(r, Role::Tool { .. } | Role::InClosureOf { .. }))
            })
            .filter_map(|p| p.dir.clone())
            .collect()
    }

    /// The host build of the package in `dir`: its configuration
    /// ([`HostBuilds::host_config`]) and its context, the host's with the
    /// features the build's plan gives it on the host side.
    pub fn host_package(
        self: &Arc<Self>,
        dir: &Path,
        shell: &Shell,
    ) -> Result<(Config, PackageCfg), CmodError> {
        let ctx = self.context()?;
        let config = self.host_config(dir, shell)?;
        let features = ctx
            .features
            .features_of(dir, &config.manifest.package.name, &config.manifest)
            .unwrap_or_else(|| config.manifest.activated_features(&[], true));
        let cfg = ctx.cfg.with_features(features);
        let build = super::common::package_build(&config.manifest, &cfg, shell)?;
        let std = Arc::new(super::std_module::StdModuleBuilds::for_root(
            &config, &build,
        ));
        let pkg = PackageCfg {
            cfg,
            build,
            packages: self.packages.clone(),
            features: ctx.features.clone(),
            host: self.clone(),
            path_deps: Default::default(),
            std,
            relink: None,
        };
        Ok((config, pkg))
    }

    /// Fail, before anything is built, when a fetched package would run
    /// code at build time without the root's consent ([`check_consent`]).
    pub fn check_consent(&self) -> Result<(), CmodError> {
        check_consent(&self.build_time, &self.policy, self.lockfile.as_ref())
    }

    /// Fail closed where code is about to run: the package in `dir` (named
    /// `name`) may run its tool steps or be built as a tool (`as_tool`)
    /// only if the walk before the build found it in that directory with
    /// that role, and it is local or consented ([`consent`], the same
    /// decision as before the build). This check does not depend on every
    /// path into the build having been walked: a directory the walk did not
    /// record is refused, and one inside the root's `build/deps/` or
    /// `vendor/` is fetched code whatever the walk said.
    pub fn check_may_run(&self, name: &str, dir: &Path, as_tool: bool) -> Result<(), CmodError> {
        let dir = canonical(dir);
        let what = if as_tool {
            "built as a tool"
        } else {
            "run its [[generate]] tool steps"
        };
        let found = self.build_time.iter().find(|p| {
            p.dir.as_ref() == Some(&dir)
                && p.roles.iter().any(|r| match r {
                    Role::RunsTools => !as_tool,
                    Role::Tool { .. } | Role::InClosureOf { .. } => as_tool,
                })
        });
        let in_fetched_dir = self
            .fetched_dirs
            .iter()
            .any(|f| dir.starts_with(canonical(f)));
        match found {
            Some(p) if matches!(p.origin, Origin::Local { .. }) && !in_fetched_dir => Ok(()),
            Some(p) if matches!(p.origin, Origin::Fetched { .. }) => {
                let why = match consent(p, &self.policy, self.lockfile.as_ref()) {
                    Ok(()) => return Ok(()),
                    Err(Refusal::Unlisted) => {
                        "the root's [security] build_tools does not list its repository".to_string()
                    }
                    Err(Refusal::NotAsLocked(why)) => why,
                };
                Err(CmodError::SecurityViolation {
                    reason: format!(
                        "{} in {} is fetched code ({}), and {}, so it may not be {}",
                        name,
                        dir.display(),
                        describe_origin(p),
                        why,
                        what
                    ),
                })
            }
            _ if in_fetched_dir => Err(CmodError::SecurityViolation {
                reason: format!(
                    "{} in {} is fetched code that was not checked as a consented build-time \
                     package before the build, so it may not be {}",
                    name,
                    dir.display(),
                    what
                ),
            }),
            _ => Err(CmodError::SecurityViolation {
                reason: format!(
                    "{} in {} was not checked as a build-time package before the build, so it \
                     may not be {}",
                    name,
                    dir.display(),
                    what
                ),
            }),
        }
    }

    /// The directory a host build of the package in `dir` writes to, when
    /// it is fetched (ADR 0006 section 5):
    /// `<root>/build/host/<triple>-<compiler>/<name>-<commit, 12 hex>/`,
    /// outside its checkout, so a `build/` committed in it is never read
    /// or written. `None` for a local package, which builds under its own
    /// `build/host/`. A fetched package the walk did not record, or one not
    /// locked, is refused.
    pub fn fetched_host_dir(&self, dir: &Path) -> Result<Option<PathBuf>, CmodError> {
        let canon = canonical(dir);
        let fetched = self
            .build_time
            .iter()
            .find(|p| p.dir.as_ref() == Some(&canon) && matches!(p.origin, Origin::Fetched { .. }));
        let Some(p) = fetched else {
            return Ok(None);
        };
        let Origin::Fetched {
            commit: Some(commit),
            ..
        } = &p.origin
        else {
            return Err(CmodError::SecurityViolation {
                reason: format!(
                    "{} in {} is fetched code that is not locked; run `cmod resolve`",
                    p.name,
                    dir.display()
                ),
            });
        };
        let ctx = self.context()?;
        Ok(Some(
            self.root
                .join("build")
                .join("host")
                .join(&ctx.dir_name)
                .join(format!(
                    "{}-{}",
                    sanitize_package_name_for_path(&p.name),
                    &commit[..12.min(commit.len())]
                )),
        ))
    }

    /// The configuration of a host build of the package in `dir`: profile
    /// `release`, the host triple, the root's compiler family with the host
    /// driver (`HOST_CXX`, or the target build's) and Clang's scanner for
    /// it (`HOST_SCAN_DEPS`, or the driver's), and its host directory
    /// ([`HostBuilds::fetched_host_dir`] for a fetched package). Nothing of
    /// the root's target reaches it: the root's `--target`, `[toolchain]
    /// target` and `sysroot`, and its flags, stay the root's; the package's
    /// own settings are its own, as a dependency's are.
    fn host_config(&self, dir: &Path, shell: &Shell) -> Result<Config, CmodError> {
        let ctx = self.context()?;
        let mut config = Config::load_package(dir)?;
        let name = config.manifest.package.name.clone();
        config.profile = Profile::Release;
        config.target = Some(ctx.triple.clone());
        config.host = Some(ctx.dir_name.clone());
        config.host_dir = self.fetched_host_dir(dir)?;
        config.host_cxx = ctx.driver.clone();
        config.host_scan_deps = ctx.scanner.clone();
        super::build::use_compiler(&mut config, &self.compiler, &name, shell);
        Ok(config)
    }

    /// The git packages the tool locked as `key` links, for its host
    /// build: those of the build's lock reachable from it through `deps`
    /// (its `[dependencies]`, transitively), as a lock of their own. A
    /// tool's build-dependencies are tools of its own, built apart.
    fn link_closure(&self, key: &str) -> Option<Lockfile> {
        let lockfile = self.lockfile.as_ref()?;
        let mut seen = BTreeSet::new();
        let mut todo: Vec<&str> = lockfile
            .find_package(key)
            .map(|p| p.deps.iter().map(String::as_str).collect())
            .unwrap_or_default();
        while let Some(name) = todo.pop() {
            if name == key || !seen.insert(name.to_string()) {
                continue;
            }
            if let Some(pkg) = lockfile.find_package(name) {
                todo.extend(pkg.deps.iter().map(String::as_str));
            }
        }
        let mut closure = Lockfile::new();
        for pkg in &lockfile.packages {
            if seen.contains(&pkg.name) && super::common::is_fetched(pkg) {
                closure.upsert_package(pkg.clone());
            }
        }
        Some(closure)
    }

    /// When the build has tool steps, check that it can build their tools
    /// for the host ([`host_files::check_host_build`]), before anything is
    /// built: a GCC cross build without `HOST_CXX` and an MSVC cross build
    /// fail. A failure is kept, so that a command that warns instead
    /// (`compile-commands`) builds no tool and runs no step afterwards.
    pub fn check_host(&self, config: &Config) -> Result<(), CmodError> {
        let Some(package) = self.first_with_steps() else {
            return Ok(());
        };
        let explicit = config
            .target
            .clone()
            .or_else(|| config.manifest.toolchain.as_ref()?.target.clone());
        let target_driver =
            cmod_build::compiler::make_backend(self.compiler.clone(), &BackendConfig::default())?;
        let msvc_cl = (self.compiler == Compiler::Msvc)
            .then(|| host_files::msvc_cl_arches(target_driver.compiler_path()))
            .flatten();
        let result = host_files::check_host_build(
            &host_files::HostCheck {
                package: &package.name,
                compiler: &self.compiler,
                env: &self.env,
                explicit_target: explicit.as_deref(),
                target_driver: target_driver.compiler_path(),
                machine: (std::env::consts::ARCH, std::env::consts::OS),
                msvc_cl,
            },
            || Ok(self.context()?.triple.clone()),
            || target_driver.default_triple(),
        );
        if let Err(e) = &result {
            let _ = self.refusal.set(match e {
                CmodError::BuildFailed { reason } => reason.clone(),
                other => other.to_string(),
            });
        }
        result
    }

    /// The host the tools are built for, worked out on first use: the host
    /// triple ([`host_files::host_triple`]: `HOST_TARGET`, else what the
    /// host driver says), the driver (`HOST_CXX`, else the target build's),
    /// the host context, and the build's feature plan with its host side.
    /// An error once [`HostBuilds::check_host`] refused the build.
    pub fn context(&self) -> Result<Arc<HostContext>, CmodError> {
        if let Some(reason) = self.refusal.get() {
            return Err(CmodError::BuildFailed {
                reason: reason.clone(),
            });
        }
        self.context
            .get_or_init(|| {
                let triple = host_triple(&self.compiler, &self.env)?;
                self.make_context(triple, self.env.cxx.clone())
            })
            .clone()
            .map_err(|reason| CmodError::BuildFailed { reason })
    }

    fn make_context(
        &self,
        triple: String,
        driver: Option<PathBuf>,
    ) -> Result<Arc<HostContext>, String> {
        let cfg = CfgContext::new(
            &triple,
            Profile::Release,
            self.compiler.clone(),
            Vec::<String>::new(),
        );
        let config = Config::load_package(&self.root).map_err(|e| e.to_string())?;
        let features =
            FeaturePlan::with_host(&config, &self.target_cfg, Some(&cfg), &self.packages)
                .map_err(|e| e.to_string())?
                .view(Side::Host);
        Ok(Arc::new(HostContext {
            dir_name: host_files::host_dir_name(&triple, &self.compiler),
            triple,
            cfg,
            features: Arc::new(features),
            driver,
            scanner: self.env.scan_deps.clone(),
        }))
    }

    /// The tools the `[[generate]]` steps of `manifest` (the package in
    /// `dir`) run, each built for the host first ([`HostBuilds::build_tool`]),
    /// by `[build-dependencies]` key. Empty, building nothing, for a
    /// package without tool steps.
    pub fn tools_for(
        self: &Arc<Self>,
        manifest: &Manifest,
        dir: &Path,
        shell: &Shell,
        opts: HostBuildOptions<'_>,
    ) -> Result<BTreeMap<String, HostTool>, CmodError> {
        let mut tools = BTreeMap::new();
        for (_, step) in manifest.tool_steps() {
            if !tools.contains_key(&step.tool) {
                let tool = self.build_tool(manifest, dir, &step.tool, shell, opts)?;
                tools.insert(step.tool.clone(), tool);
            }
        }
        Ok(tools)
    }

    /// Build the build-dependency `key` of `declarer` (the package in
    /// `declarer_dir`) for the host, with its host closure, unless this
    /// build already did, and return its tool (ADR 0006 section 5).
    ///
    /// The tool's package is built in profile `release` with the root's
    /// compiler family, its own settings and the features the build's
    /// plan gives it on the host side, into
    /// `<its root>/build/host/<triple>-<compiler>/` (a fetched one into
    /// [`HostBuilds::fetched_host_dir`], outside its checkout); its path
    /// dependencies and the git packages it links likewise, each into its
    /// own host directory. Nothing goes to
    /// `build/debug` or `build/release`. The executable's hash is recorded
    /// when it is linked; one that is not what cmod linked is relinked,
    /// never reused. Host compiles use the artifact cache, whose keys hold
    /// the host triple and `release`.
    pub fn build_tool(
        self: &Arc<Self>,
        declarer: &Manifest,
        declarer_dir: &Path,
        key: &str,
        shell: &Shell,
        opts: HostBuildOptions<'_>,
    ) -> Result<HostTool, CmodError> {
        match self.tool_dir(declarer, declarer_dir, key)? {
            Some(dir) => self.build_at(&dir, key, shell, opts),
            // A fetched tool not on disk: a dry run fetches nothing, and
            // reports it; a build fetched it before it started.
            None => match opts.dry_run {
                Some(report) => {
                    report.push(cmod_build::runner::DryRunEntry {
                        node_id: key.to_string(),
                        kind: cmod_core::types::NodeKind::Link,
                        module: None,
                        source: None,
                        outputs: vec![],
                        reason: Some(RebuildReason::DependencyNotFetched),
                        host: true,
                    });
                    Ok(HostTool {
                        key: key.to_string(),
                        package: key.to_string(),
                        root: PathBuf::new(),
                        host_dir: PathBuf::new(),
                        path: PathBuf::new(),
                        hash: None,
                    })
                }
                None => Err(not_on_disk(declarer, key)),
            },
        }
    }

    /// Before `tool` runs: the same tool when its executable is still the
    /// one cmod linked; otherwise it is relinked (and rebuilt as needed)
    /// and the new one returned. Call it once per tool before a package's
    /// steps run, not inside each step.
    pub fn ensure_current(
        self: &Arc<Self>,
        tool: &HostTool,
        shell: &Shell,
        opts: HostBuildOptions<'_>,
    ) -> Result<HostTool, CmodError> {
        if let ToolState::Linked(hash) = host_files::tool_state(&tool.path)? {
            if tool.hash.as_ref() == Some(&hash) {
                return Ok(tool.clone());
            }
        }
        lock(&self.built).remove(&canonical(&tool.root));
        self.build_at(&tool.root, &tool.key, shell, opts)
    }

    /// The tool `key` of `declarer` when it is already built for the host
    /// and up to date: the executable cmod linked, and a dry run of its
    /// host build finds nothing to do. Builds nothing: for
    /// `cmod compile-commands`, which runs a step only then.
    pub fn built_tool(
        self: &Arc<Self>,
        declarer: &Manifest,
        declarer_dir: &Path,
        key: &str,
    ) -> Result<Option<HostTool>, CmodError> {
        let Some(dir) = self.tool_dir(declarer, declarer_dir, key)? else {
            return Ok(None);
        };
        let report = Arc::new(DryRunReport::default());
        let dry_run = Some(report.clone());
        let quiet = Shell::new(Verbosity::Quiet);
        let opts = HostBuildOptions {
            jobs: 1,
            force: false,
            remote_url: &None,
            no_cache: true,
            dry_run: &dry_run,
        };
        let tool = self.build_uncached(&dir, key, &quiet, opts)?;
        let ToolState::Linked(hash) = host_files::tool_state(&tool.path)? else {
            return Ok(None);
        };
        let stale = report.entries().iter().any(|e| e.reason.is_some())
            || report.headers().iter().any(|h| h.reason.is_some())
            || report.steps().iter().any(|s| s.reason.is_some());
        Ok((!stale).then_some(HostTool {
            hash: Some(hash),
            ..tool
        }))
    }

    /// Where the build-dependency `key` of `declarer` (in `declarer_dir`)
    /// is, and the executable its host build links (whether it is built or
    /// not): for `cmod plan`.
    pub fn tool_path(
        &self,
        declarer: &Manifest,
        declarer_dir: &Path,
        key: &str,
    ) -> Result<(PathBuf, PathBuf), CmodError> {
        let dir = self
            .tool_dir(declarer, declarer_dir, key)?
            .ok_or_else(|| not_on_disk(declarer, key))?;
        let ctx = self.context()?;
        let config = self.host_config(&dir, &Shell::new(Verbosity::Quiet))?;
        let path = host_files::tool_path(
            &config.build_dir(),
            &config.manifest.package.name,
            &ctx.triple,
        );
        Ok((dir, path))
    }

    /// The directory of the build-dependency `key` of `declarer` (in
    /// `declarer_dir`): a path one's, which in a fetched package must stay
    /// inside its checkout, or a git one's checkout as the build found it,
    /// `None` when it is not on disk.
    pub(crate) fn tool_dir(
        &self,
        declarer: &Manifest,
        declarer_dir: &Path,
        key: &str,
    ) -> Result<Option<PathBuf>, CmodError> {
        let dep =
            declarer
                .build_dependencies
                .get(key)
                .ok_or_else(|| CmodError::InvalidManifest {
                    reason: format!(
                        "{}: `{}` is not a key of its [build-dependencies]",
                        declarer.package.name, key
                    ),
                })?;
        let Some(path) = dep.path() else {
            return Ok(self.checkout_of(key));
        };
        let declarer_dir = canonical(declarer_dir);
        let checkout = self
            .build_time
            .iter()
            .find(|p| {
                p.dir.as_ref() == Some(&declarer_dir) && matches!(p.origin, Origin::Fetched { .. })
            })
            .and_then(|p| p.checkout.as_deref())
            .map(canonical);
        // The comparisons above use canonical paths, which are verbatim
        // (`\\?\C:\...`) on Windows: compilers cannot open those, so the
        // directory the tool is built in is given in the ordinary form.
        let dir = cmod_resolver::resolver::path_dependency_dir(
            checkout.as_deref(),
            &declarer_dir,
            key,
            path,
        )?;
        let handed_on = plain(&dir);
        // The ordinary form must name the directory that was checked.
        if checkout.is_some() && canonical(&handed_on) != canonical(&dir) {
            return Err(CmodError::SecurityViolation {
                reason: format!(
                    "{}: the build-dependency `{}` ({}) does not resolve to the directory \
                     checked inside its checkout",
                    declarer.package.name,
                    key,
                    path.display()
                ),
            });
        }
        Ok(Some(handed_on))
    }

    /// [`HostBuilds::build_tool`] for the package in `dir`.
    fn build_at(
        self: &Arc<Self>,
        dir: &Path,
        key: &str,
        shell: &Shell,
        opts: HostBuildOptions<'_>,
    ) -> Result<HostTool, CmodError> {
        let canon = canonical(dir);
        if let Some(tool) = lock(&self.built).get(&canon) {
            return Ok(tool.clone());
        }
        {
            let mut building = lock(&self.building);
            if let Some(at) = building.iter().position(|d| *d == canon) {
                let cycle: Vec<String> = building[at..]
                    .iter()
                    .chain(std::iter::once(&canon))
                    .map(|d| d.display().to_string())
                    .collect();
                return Err(CmodError::CircularDependency {
                    cycle: format!(
                        "{}: a tool needs itself to be built (ADR 0006)",
                        cycle.join(" -[build]-> ")
                    ),
                });
            }
            building.push(canon.clone());
        }
        let result = self.build_uncached(dir, key, shell, opts);
        lock(&self.building).retain(|d| *d != canon);
        let tool = result?;
        lock(&self.built).insert(canon, tool.clone());
        Ok(tool)
    }

    /// Build the tool in `dir` for the host (see [`HostBuilds::build_tool`]).
    fn build_uncached(
        self: &Arc<Self>,
        dir: &Path,
        key: &str,
        shell: &Shell,
        opts: HostBuildOptions<'_>,
    ) -> Result<HostTool, CmodError> {
        self.check_may_run(key, dir, true)?;
        let ctx = self.context()?;
        let (config, mut pkg) = self.host_package(dir, shell)?;
        let name = config.manifest.package.name.clone();
        if pkg.build.build_type.unwrap_or_default() != BuildType::Binary {
            return Err(CmodError::BuildFailed {
                reason: format!(
                    "{}: the build-dependency `{}` is not a `type = \"binary\"` package, and \
                     only a binary can be a tool (ADR 0006)",
                    dir.join("cmod.toml").display(),
                    key
                ),
            });
        }

        let host_dir = config.build_dir();
        let before = host_files::tool_path(&host_dir, &name, &ctx.triple);
        let relink = match host_files::tool_state(&before)? {
            ToolState::Changed => Some(RebuildReason::ToolChanged),
            _ => None,
        };
        if relink.is_some() && opts.dry_run.is_none() {
            shell.status(
                "Relinking",
                format!(
                    "{} ({} is not the executable cmod linked)",
                    name,
                    super::build::display_relative(&before)
                ),
            );
        }
        shell.status(
            if opts.dry_run.is_some() {
                "Checking"
            } else {
                "Building"
            },
            format!("{} (host tool, {})", name, ctx.triple),
        );
        pkg.relink = relink;
        super::build::build_module(
            &config,
            &pkg,
            shell,
            opts.jobs,
            opts.force,
            opts.remote_url,
            false,
            &[],
            opts.no_cache,
            false,
            &[],
            // The git packages it links, built for the host with it.
            self.link_closure(key).as_ref(),
            opts.dry_run,
        )?;

        let path = host_files::tool_path(&host_dir, &name, &ctx.triple);
        let hash = if opts.dry_run.is_some() {
            None
        } else {
            Some(match host_files::tool_state(&path)? {
                ToolState::Linked(hash) => hash,
                // Linked by this build.
                ToolState::Changed => host_files::record_tool(&path)?,
                ToolState::Missing => {
                    return Err(CmodError::BuildFailed {
                        reason: format!(
                            "the host build of {} linked no executable at {}",
                            name,
                            path.display()
                        ),
                    })
                }
            })
        };
        Ok(HostTool {
            key: key.to_string(),
            package: name,
            root: dir.to_path_buf(),
            host_dir,
            path,
            hash,
        })
    }
}

/// What a new resolution changes in the code a build runs at build time
/// (ADR 0006 section 9), from `old` (the lock before) to `new`, for the
/// build of `config` on any target, each as a line for the user: a fetched
/// build-time package (one that runs tools, a tool, or in a tool's host
/// closure, in `new`) whose repository's locked commit or URL changed,
/// with the old and new commits, and a fetched package that joins the host
/// closure of a tool `old` already locked. A package that is new to the
/// lock, or newly runs at build time without a change of commit, is not
/// listed: the root's `build_tools` line is consent for the first lock of
/// a repository. Only the locks and local manifests are read.
pub fn build_tool_changes(
    config: &Config,
    old: &Lockfile,
    new: &Lockfile,
) -> Result<Vec<String>, CmodError> {
    let roots = super::common::build_roots(config)?;
    let none = BuildPackages::default();
    let before = build_time_packages(&roots, &none, Some(old), None)?;
    let after = build_time_packages(&roots, &none, Some(new), None)?;
    let short = |c: &str| c[..12.min(c.len())].to_string();
    let mut changes = Vec::new();

    // Changed commits, once per repository's locked package.
    let mut seen = BTreeSet::new();
    for p in &after {
        let Origin::Fetched {
            repo,
            commit: Some(commit),
            via,
        } = &p.origin
        else {
            continue;
        };
        if !seen.insert(via.clone()) {
            continue;
        }
        let Some(was) = old.find_package(via) else {
            continue;
        };
        let (Some(old_commit), Some(old_repo)) = (&was.commit, &was.repo) else {
            continue;
        };
        if old_commit != commit || old_repo != repo {
            let moved = if old_repo != repo {
                format!(" (from {})", old_repo)
            } else {
                String::new()
            };
            changes.push(format!(
                "{} ({}{}): {} -> {}",
                via,
                repo,
                moved,
                short(old_commit),
                short(commit)
            ));
        }
    }

    // Packages new to the host closure of a tool the old lock had.
    let old_tools: BTreeSet<&str> = before
        .iter()
        .filter(|p| p.roles.iter().any(|r| matches!(r, Role::Tool { .. })))
        .map(|p| p.name.as_str())
        .collect();
    for p in &after {
        let Origin::Fetched { repo, commit, .. } = &p.origin else {
            continue;
        };
        for role in &p.roles {
            let Role::InClosureOf { tool } = role else {
                continue;
            };
            let was_there = before
                .iter()
                .any(|q| q.name == p.name && q.roles.contains(role));
            if old_tools.contains(tool.as_str()) && !was_there {
                changes.push(format!(
                    "{} ({} at {}) joins the host closure of the tool {}",
                    p.name,
                    repo,
                    commit.as_deref().map(short).unwrap_or_default(),
                    tool
                ));
            }
        }
    }
    Ok(changes)
}

/// Before a command writes the lock `new` over `old` (`cmod resolve`,
/// `update`, `add`): fail when it changes what runs at build time
/// ([`build_tool_changes`]) unless `allow` (`--allow-build-tools`), listing
/// the changes; with `allow`, name them. Without an old lock nothing is
/// checked: the root's `build_tools` line is consent for the first lock.
///
/// The resolver has checked out what it resolved in `build/deps/` by then
/// (it reads the manifests of the commits it resolves). A refusal puts
/// those checkouts back at `old`'s commits ([`restore_locked_checkouts`]),
/// so the refused commits are left neither in the lock nor on disk.
pub fn check_build_tool_changes(
    config: &Config,
    old: Option<&Lockfile>,
    new: &Lockfile,
    allow: bool,
    shell: &Shell,
) -> Result<(), CmodError> {
    let Some(old) = old else {
        return Ok(());
    };
    let changes = build_tool_changes(config, old, new)?;
    if changes.is_empty() {
        return Ok(());
    }
    if allow {
        for change in &changes {
            shell.status("Allowing", format!("build-time change: {}", change));
        }
        return Ok(());
    }
    restore_locked_checkouts(&config.deps_dir(), old, shell);
    Err(CmodError::SecurityViolation {
        reason: format!(
            "this resolution changes code that runs at build time (ADR 0006), which needs new \
             consent:\n{}\n\
             review the changes, then run again with --allow-build-tools; cmod.lock is \
             unchanged, and its packages' checkouts in build/deps/ are back at its commits",
            changes
                .iter()
                .map(|c| format!("  {}", c))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    })
}

/// Put each git package of `lock` whose checkout in `deps_dir` is at
/// another commit back at its locked commit, from the objects the checkout
/// has; one that does not have it is removed, for the next build to fetch
/// the locked commit again. Only checkouts cmod cloned are touched
/// ([`cmod_resolver::git::cmod_checkout`]); one that is not there, or a
/// repository the user put there, is left alone: a build never reads one at another commit
/// ([`super::common::ensure_dep_on_disk`]), nor does consent pass one
/// ([`consent`]).
pub fn restore_locked_checkouts(deps_dir: &Path, lock: &Lockfile, shell: &Shell) {
    for pkg in &lock.packages {
        let Some(commit) = pkg
            .commit
            .as_deref()
            .filter(|_| super::common::is_fetched(pkg))
        else {
            continue;
        };
        if cmod_core::types::check_dependency_name(&pkg.name).is_err() {
            continue;
        }
        let dir = deps_dir.join(sanitize_package_name_for_path(&pkg.name));
        // Only a checkout cmod cloned is moved or removed: a repository the
        // user put there is left alone (consent refuses it at another
        // commit anyway).
        let Some(repo) = cmod_resolver::git::cmod_checkout(deps_dir, &dir) else {
            continue;
        };
        let head = repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map(|c| c.id().to_string());
        if head.as_deref().ok() == Some(commit) {
            continue;
        }
        let restored = git2::Oid::from_str(commit)
            .map_err(|e| CmodError::GitError {
                reason: e.to_string(),
            })
            .and_then(|oid| cmod_resolver::git::checkout_commit(&repo, oid));
        if restored.is_err() {
            drop(repo);
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                shell.warn(format!(
                    "{} in {} is not at the commit cmod.lock locks and could not be removed: \
                     {}",
                    pkg.name,
                    dir.display(),
                    e
                ));
            }
        }
    }
}

/// The packages that run at build time in a build of `config` with
/// `lockfile`, on any target, as `cmod audit` reports them: read where
/// they already are on disk (checkouts and vendored copies, the fetched
/// tools' included), fetching nothing.
pub fn on_disk_build_time(
    config: &Config,
    lockfile: &Lockfile,
) -> Result<Vec<BuildTimePackage>, CmodError> {
    let cfg = super::build::build_cfg_context(config, &[], false);
    let mut packages = BuildPackages::on_disk(config, &cfg, Some(lockfile))?;
    if !packages.has_build_dependencies(Some(lockfile)) {
        return Ok(Vec::new());
    }
    let roots = super::common::build_roots(config)?;
    let found = build_time_packages(&roots, &packages, Some(lockfile), None)?;
    let vendor_dir = config.vendor_dir();
    let deps_dir = config.deps_dir();
    packages.add_checkouts(checkouts_to_find(&found, Some(lockfile)), |pkg| {
        Ok(super::common::locked_checkout_on_disk(
            pkg,
            &vendor_dir,
            &deps_dir,
        ))
    })?;
    build_time_packages(&roots, &packages, Some(lockfile), None)
}

/// For `cmod audit` (ADR 0006 section 9): each fetched package that runs
/// code at build time ([`on_disk_build_time`]), with its roles, URL,
/// commit, steps and, for a tool, its host closure, and whether the root's
/// `[security] build_tools` lists it ([`consent`], the build's own
/// decision); then each entry of that list that matches no such package.
/// Returns the number of unlisted packages and unmatched entries; both are
/// warnings, as the build itself refuses an unlisted package.
pub fn audit_build_time(
    config: &Config,
    lockfile: &Lockfile,
    shell: &Shell,
) -> Result<usize, CmodError> {
    let policy = BuildToolsPolicy::from_manifest(config.manifest.security.as_ref())?;
    let found = on_disk_build_time(config, lockfile)?;
    let fetched: Vec<&BuildTimePackage> = found
        .iter()
        .filter(|p| matches!(p.origin, Origin::Fetched { .. }))
        .collect();
    let mut warnings = 0;
    if !fetched.is_empty() {
        shell.status(
            "Build-time",
            format!(
                "{} fetched package(s) run code at build time (ADR 0006)",
                fetched.len()
            ),
        );
    }
    for p in &fetched {
        match consent(p, &policy, Some(lockfile)) {
            Ok(()) => shell.status("Listed", describe_package(p, &found)),
            Err(Refusal::Unlisted) => {
                warnings += 1;
                shell.warn(format!(
                    "not listed in [security] build_tools: {}",
                    describe_package(p, &found)
                ));
            }
            Err(Refusal::NotAsLocked(why)) => {
                warnings += 1;
                shell.warn(format!(
                    "listed in [security] build_tools, but not run as it is on disk: {}; {}",
                    describe_package(p, &found),
                    why
                ));
            }
        }
    }
    let repos: Vec<&str> = fetched
        .iter()
        .filter_map(|p| match &p.origin {
            Origin::Fetched { repo, .. } => Some(repo.as_str()),
            Origin::Local { .. } => None,
        })
        .collect();
    for entry in policy.unmatched(&repos) {
        warnings += 1;
        shell.warn(format!(
            "[security] build_tools entry '{}' matches no package that runs at build time",
            entry
        ));
    }
    Ok(warnings)
}

/// The host triple for tools built with `compiler`: `HOST_TARGET`, or
/// what the host driver says: `HOST_CXX`, else the target build's (`CXX`,
/// or the family's driver on `PATH`).
fn host_triple(compiler: &Compiler, env: &host_files::HostEnv) -> Result<String, String> {
    let backend = cmod_build::compiler::make_backend(
        compiler.clone(),
        &BackendConfig {
            compiler_path: env.cxx.clone(),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    host_files::host_triple(
        backend.as_ref(),
        env.target.as_deref().map(std::ffi::OsStr::new),
    )
    .map_err(|e| e.to_string())
}

/// The error for the git build-dependency `key` of `declarer` when its
/// checkout is not on disk.
fn not_on_disk(declarer: &Manifest, key: &str) -> CmodError {
    CmodError::BuildFailed {
        reason: format!(
            "{}: the build-dependency `{}` is not on disk; run `cmod build` to fetch it",
            declarer.package.name, key
        ),
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// `path` without the verbatim prefix `canonicalize` gives on Windows
/// (`\\?\C:\x` is `C:\x`, `\\?\UNC\server\share` is
/// `\\server\share`), for paths handed to compilers and other tools,
/// which do not all accept verbatim paths. Unchanged elsewhere.
pub(crate) fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmod_build::compiler::CompilerBackend;
    use tempfile::TempDir;

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{body}"),
        )
        .unwrap();
    }

    const BINARY: &str = "[build]\ntype = \"binary\"\n";

    /// A `[[generate]]` step running `tool`.
    fn step(tool: &str) -> String {
        format!(
            "[[generate]]\ntool = \"{tool}\"\nargs = [\"{{input}}\", \"{{output}}\"]\n\
             inputs = [\"ops.def\"]\noutputs = [\"ops.inc\"]\n"
        )
    }

    /// A locked package: a git one (`repo` a URL) or a path one
    /// (`repo` = `path:<dir>`).
    fn locked(name: &str, repo: &str, deps: &[&str], build_deps: &[&str]) -> LockedPackage {
        let git = !repo.starts_with("path:");
        serde_json::from_value(serde_json::json!({
            "name": name,
            "version": "1.0.0",
            "source": if git { "git" } else { "path" },
            "repo": repo,
            "commit": if git { Some(COMMIT) } else { None },
            "deps": deps,
            "build_deps": build_deps,
        }))
        .unwrap()
    }

    /// The check before a build, without consent to anything.
    fn refuse(found: &[BuildTimePackage]) -> Result<(), CmodError> {
        check_consent(found, &BuildToolsPolicy::default(), None)
    }

    fn lock_of(packages: Vec<LockedPackage>) -> Lockfile {
        let mut lock = Lockfile::new();
        for p in packages {
            lock.upsert_package(p);
        }
        lock
    }

    fn quiet() -> Shell {
        Shell::new(Verbosity::Quiet)
    }

    /// The build-time packages of a build of `config`, its walk finding
    /// git packages with `checkout`.
    fn found(
        config: &Config,
        lock: Option<&Lockfile>,
        checkout: impl FnMut(&LockedPackage) -> Result<Option<PathBuf>, CmodError>,
    ) -> Vec<BuildTimePackage> {
        let cfg = CfgContext::platform(LINUX);
        let packages = Arc::new(BuildPackages::new(config, &cfg, lock, checkout).unwrap());
        HostBuilds::new(config, &cfg, packages, lock)
            .unwrap()
            .build_time()
            .to_vec()
    }

    fn summary(found: &[BuildTimePackage]) -> Vec<(String, bool, Vec<Role>)> {
        found
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    matches!(p.origin, Origin::Fetched { .. }),
                    p.roles.iter().cloned().collect(),
                )
            })
            .collect()
    }

    fn tool(declarer: &str) -> Role {
        Role::Tool {
            declarer: declarer.into(),
        }
    }

    fn in_closure(tool: &str) -> Role {
        Role::InClosureOf { tool: tool.into() }
    }

    /// ADR 0006 section 9: the root's tool, the tool's own dependencies
    /// (its host closure) and the root are local and run at build time; a
    /// dependency only the target links does not.
    #[test]
    fn local_tools_and_their_host_closure_run_at_build_time() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("calc"),
            "calc",
            &format!(
                "[dependencies]\nshared = {{ path = \"../shared\" }}\n\n\
                 [build-dependencies]\nmkinc = {{ path = \"../mkinc\" }}\n\n{}",
                step("mkinc")
            ),
        );
        write(
            &t.join("mkinc"),
            "mkinc",
            &format!("{BINARY}\n[dependencies]\nsupport = {{ path = \"../support\" }}\n"),
        );
        write(&t.join("support"), "support", "");
        write(&t.join("shared"), "shared", "");
        let config = Config::load(&t.join("calc")).unwrap();
        let found = found(&config, None, |_| Ok(None));
        assert_eq!(
            summary(&found),
            [
                ("calc".to_string(), false, vec![Role::RunsTools]),
                ("mkinc".to_string(), false, vec![tool("calc")]),
                ("support".to_string(), false, vec![in_closure("mkinc")]),
            ]
        );
        assert_eq!(
            found[1].origin,
            Origin::Local {
                dir: t.join("calc").join("../mkinc")
            }
        );
        assert_eq!(found[0].steps.len(), 1);
        assert_eq!(found[0].steps[0].1.tool, "mkinc");
        refuse(&found).unwrap();

        // Without a build-dependency anywhere, nothing runs at build time,
        // and nothing is read to find that out.
        write(
            &t.join("calc"),
            "calc",
            "[dependencies]\nshared = { path = \"../shared\" }\n",
        );
        let config = Config::load(&t.join("calc")).unwrap();
        assert!(super::tests::found(&config, None, |_| Ok(None)).is_empty());
    }

    /// A git package `g` checked out for the build, which runs a tool from
    /// its own path sub-package, and `app` using it.
    fn app_using_git_tools(t: &Path, g_manifest: &str) -> (Config, Lockfile, PathBuf) {
        write(
            &t.join("app"),
            "app",
            "[dependencies]\n\"github.com/acme/g\" = \"^1\"\n",
        );
        let checkout = t.join("app/build/deps/github.com_acme_g");
        write(&checkout, "g", g_manifest);
        write(&checkout.join("tools/gen"), "gen", BINARY);
        write(
            &checkout.join("sub"),
            "sub",
            &format!(
                "[build-dependencies]\ngen = {{ path = \"../tools/gen\" }}\n\n{}",
                step("gen")
            ),
        );
        let config = Config::load(&t.join("app")).unwrap();
        (config, Lockfile::new(), checkout)
    }

    /// ADR 0006 section 9: a git package that runs a step, and the tool it
    /// runs from a path sub-package of its checkout, are fetched, and the
    /// build is refused before anything is built, naming the repository,
    /// the commit and the step.
    #[test]
    fn a_fetched_package_running_tools_is_refused_up_front() {
        let tmp = TempDir::new().unwrap();
        let (config, _, checkout) = app_using_git_tools(
            tmp.path(),
            &format!(
                "[build-dependencies]\ngen = {{ path = \"tools/gen\" }}\n\n{}",
                step("gen")
            ),
        );
        let lock = lock_of(vec![
            locked(
                "github.com/acme/g",
                "https://github.com/acme/g",
                &[],
                &["gen"],
            ),
            locked("gen", "path:tools/gen", &[], &[]),
        ]);
        let found = found(&config, Some(&lock), |_| Ok(Some(checkout.clone())));
        assert_eq!(
            summary(&found),
            [
                ("gen".to_string(), true, vec![tool("github.com/acme/g")]),
                ("github.com/acme/g".to_string(), true, vec![Role::RunsTools]),
            ]
        );
        assert_eq!(
            found[0].origin,
            Origin::Fetched {
                repo: "https://github.com/acme/g".into(),
                commit: Some(COMMIT.into()),
                via: "github.com/acme/g".into(),
            }
        );

        // Through the build's root: refused before anything is built.
        let err = PackageCfg::root(
            &config,
            CfgContext::platform(LINUX),
            Some(&lock),
            |_| Ok(Some(checkout.clone())),
            &quiet(),
            MissingConsent::Fail,
        )
        .unwrap_err();
        assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
        let err = err.to_string();
        for part in [
            "github.com/acme/g (https://github.com/acme/g at 0123456789ab): runs \
             [[generate]] step 1 (`ops.inc`) (`gen {input} {output}`)",
            "gen (https://github.com/acme/g at 0123456789ab, inside github.com/acme/g): \
             is a tool of github.com/acme/g",
            "[security] build_tools",
        ] {
            assert!(err.contains(part), "{part} not in: {err}");
        }
    }

    /// `app` with `[security] build_tools = entries`, using `g` as
    /// [`app_using_git_tools`] sets it up, `g` running the tool of its own
    /// path sub-package `tools/gen`, with `g`'s own `[security]` consenting
    /// to itself (which never counts). The build's root and the lock.
    fn consenting_app(t: &Path, entries: &[&str]) -> (Config, Lockfile, PathBuf) {
        let (_, _, checkout) = app_using_git_tools(
            t,
            &format!(
                "[security]\nbuild_tools = [\"github.com/acme/g\"]\n\n\
                 [build-dependencies]\ngen = {{ path = \"tools/gen\" }}\n\n{}",
                step("gen")
            ),
        );
        // Not a git checkout, so vendored as far as the checks can tell.
        std::fs::write(
            checkout.join(super::super::common::VENDOR_CHECKSUM_FILE),
            serde_json::json!({ "commit": COMMIT, "files": {} }).to_string(),
        )
        .unwrap();
        let list = entries
            .iter()
            .map(|e| format!("\"{e}\""))
            .collect::<Vec<_>>()
            .join(", ");
        write(
            &t.join("app"),
            "app",
            &format!(
                "[dependencies]\n\"github.com/acme/g\" = \"^1\"\n\n\
                 [security]\nbuild_tools = [{list}]\n"
            ),
        );
        let lock = lock_of(vec![
            locked(
                "github.com/acme/g",
                "https://github.com/acme/g",
                &[],
                &["gen"],
            ),
            locked("gen", "path:tools/gen", &[], &[]),
        ]);
        (Config::load(&t.join("app")).unwrap(), lock, checkout)
    }

    /// The root of a build of `config`, its walk finding `g` in `checkout`.
    fn root_of(config: &Config, lock: &Lockfile, checkout: &Path) -> Result<PackageCfg, CmodError> {
        PackageCfg::root(
            config,
            CfgContext::platform(LINUX),
            Some(lock),
            |_| Ok(Some(checkout.to_path_buf())),
            &quiet(),
            MissingConsent::Fail,
        )
    }

    /// ADR 0006 section 9: the root's `build_tools` line for the repository
    /// consents to the git package's step and to the tool in its path
    /// sub-package (covered by the repository's line), however the line
    /// writes the URL; the checks where code runs pass then, for exactly
    /// those directories and roles.
    #[test]
    fn a_build_tools_line_consents_to_a_repository_and_its_sub_packages() {
        for entry in [
            "github.com/acme/g",
            "https://GitHub.com/acme/g.git",
            "git@github.com:acme/g",
        ] {
            let tmp = TempDir::new().unwrap();
            let (config, lock, checkout) = consenting_app(tmp.path(), &[entry]);
            let root = root_of(&config, &lock, &checkout).unwrap();
            root.host.check_may_run("g", &checkout, false).unwrap();
            root.host
                .check_may_run("gen", &checkout.join("tools/gen"), true)
                .unwrap();
            // The right package in the wrong role is still refused.
            assert!(root.host.check_may_run("g", &checkout, true).is_err());
            assert!(root
                .host
                .check_may_run("gen", &checkout.join("tools/gen"), false)
                .is_err());
        }
    }

    /// ADR 0006 section 9: without the line, the build is refused before
    /// anything is built, and the error names each package's repository,
    /// commit, steps, and the tool's host closure, and gives the exact
    /// line to add, keeping the entries the root has. A line for another
    /// repository whose package has the same name does not cover it, nor
    /// does a prefix of the URL, nor the dependency's own `[security]`.
    #[test]
    fn consent_is_the_roots_exact_repository_line() {
        for entries in [
            vec![],
            vec!["github.com/evil/g"],
            vec!["github.com/acme"],
            vec!["github.com/acme/g/tools/gen"],
        ] {
            let tmp = TempDir::new().unwrap();
            let (config, lock, checkout) = consenting_app(tmp.path(), &entries);
            let err = match root_of(&config, &lock, &checkout) {
                Ok(_) => panic!("{entries:?}: consented"),
                Err(e) => e,
            };
            assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
            let err = err.to_string();
            let mut line: Vec<String> = entries.iter().map(|e| format!("\"{e}\"")).collect();
            line.push("\"github.com/acme/g\"".into());
            for part in [
                "github.com/acme/g (https://github.com/acme/g at 0123456789ab): runs \
                 [[generate]] step 1 (`ops.inc`) (`gen {input} {output}`)"
                    .to_string(),
                "gen (https://github.com/acme/g at 0123456789ab, inside github.com/acme/g): \
                 is a tool of github.com/acme/g, and needs no other package"
                    .to_string(),
                format!("[security]\n  build_tools = [{}]", line.join(", ")),
                "not a sandbox".to_string(),
            ] {
                assert!(err.contains(&part), "{entries:?}: {part} not in: {err}");
            }
            // Nothing was built.
            assert!(!checkout.join("tools/gen/build").exists());
        }
    }

    /// The tool's whole host closure is listed with it: here a fetched
    /// tool known from the lock alone, and the git package it links.
    #[test]
    fn the_consent_error_lists_a_tools_host_closure() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("app"),
            "app",
            &format!(
                "[build-dependencies]\n\"github.com/acme/mkinc\" = \"^1\"\n\n{}",
                step("github.com/acme/mkinc")
            ),
        );
        let config = Config::load(&t.join("app")).unwrap();
        let lock = lock_of(vec![
            locked(
                "github.com/acme/mkinc",
                "https://github.com/acme/mkinc",
                &["github.com/acme/support"],
                &[],
            ),
            locked(
                "github.com/acme/support",
                "https://github.com/acme/support",
                &[],
                &[],
            ),
        ]);
        let found = found(&config, Some(&lock), |_| Ok(None));
        let err = check_consent(&found, &BuildToolsPolicy::default(), Some(&lock))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(
                "github.com/acme/mkinc (https://github.com/acme/mkinc at 0123456789ab): is a \
                 tool of app, with the host closure [github.com/acme/support \
                 (https://github.com/acme/support at 0123456789ab)]"
            ),
            "{err}"
        );
        assert!(
            err.contains("build_tools = [\"github.com/acme/mkinc\", \"github.com/acme/support\"]"),
            "{err}"
        );
    }

    /// Commit everything in the repository `repo` (on top of HEAD, if it
    /// has one) and return the commit.
    fn commit_all(repo: &git2::Repository, message: &str) -> String {
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents)
            .unwrap()
            .to_string()
    }

    /// [`consenting_app`] with `g`'s checkout a git repository at the
    /// locked commit: the build's root, the lock, the checkout, its
    /// repository and the commit.
    fn consenting_app_in_git(
        t: &Path,
        entries: &[&str],
    ) -> (Config, Lockfile, PathBuf, git2::Repository, String) {
        let (config, mut lock, checkout) = consenting_app(t, entries);
        std::fs::remove_file(checkout.join(super::super::common::VENDOR_CHECKSUM_FILE)).unwrap();
        let repo = git2::Repository::init(&checkout).unwrap();
        let commit = commit_all(&repo, "v1");
        let g = lock.find_package("github.com/acme/g").unwrap().clone();
        lock.upsert_package(at(g, &commit));
        (config, lock, checkout, repo, commit)
    }

    /// ADR 0006 section 9: consent is for the locked commit. A listed
    /// repository's checkout moved to another commit (by a refused `cmod
    /// update`, or by hand) runs nothing: the check before the build fails
    /// naming both commits, and so does the check where its step would run.
    #[test]
    fn consent_is_for_the_locked_commit_of_a_checkout() {
        let tmp = TempDir::new().unwrap();
        let (config, lock, checkout, repo, commit) =
            consenting_app_in_git(tmp.path(), &["github.com/acme/g"]);
        repo.remote("origin", "https://github.com/acme/g").unwrap();
        let root = root_of(&config, &lock, &checkout).unwrap();
        root.host.check_may_run("g", &checkout, false).unwrap();

        // The next commit, as `cmod update` checks it out before it refuses.
        std::fs::write(checkout.join("NOTES"), "unreviewed\n").unwrap();
        let moved = commit_all(&repo, "v2");
        let err = root.host.check_may_run("g", &checkout, false).unwrap_err();
        assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
        let at_moved = format!(
            "is at commit {}, but cmod.lock locks {}",
            &moved[..12],
            &commit[..12]
        );
        assert!(err.to_string().contains(&at_moved), "{err}");
        assert!(root
            .host
            .check_may_run("gen", &checkout.join("tools/gen"), true)
            .is_err());
        let err = root_of(&config, &lock, &checkout)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains(&at_moved) && !err.contains("does not list"),
            "{err}"
        );

        // Back at the locked commit, it runs again.
        repo.set_head_detached(git2::Oid::from_str(&commit).unwrap())
            .unwrap();
        root.host.check_may_run("g", &checkout, false).unwrap();
        root_of(&config, &lock, &checkout).unwrap();
    }

    /// A vendored copy runs under its repository's consent only as the
    /// locked commit: the commit and the files its checksums record.
    #[test]
    fn consent_is_for_the_locked_commit_of_a_vendored_copy() {
        let tmp = TempDir::new().unwrap();
        let (config, lock, copy) = consenting_app(tmp.path(), &["github.com/acme/g"]);
        let manifest = std::fs::read(copy.join("cmod.toml")).unwrap();
        let checksum = |commit: &str, sum: &str| {
            std::fs::write(
                copy.join(super::super::common::VENDOR_CHECKSUM_FILE),
                serde_json::json!({ "commit": commit, "files": { "cmod.toml": sum } }).to_string(),
            )
            .unwrap()
        };
        checksum(COMMIT, &super::super::common::sha256_hex(&manifest));
        let root = root_of(&config, &lock, &copy).unwrap();
        root.host.check_may_run("g", &copy, false).unwrap();

        checksum(COMMIT, &"0".repeat(64));
        let err = root.host.check_may_run("g", &copy, false).unwrap_err();
        assert!(err.to_string().contains("differs from commit"), "{err}");
        assert!(root_of(&config, &lock, &copy).is_err());

        checksum(
            &"f".repeat(40),
            &super::super::common::sha256_hex(&manifest),
        );
        assert!(root.host.check_may_run("g", &copy, false).is_err());
        assert!(root_of(&config, &lock, &copy).is_err());
    }

    /// A checkout cloned from another repository than the lock names is
    /// not run under the lock's consent, nor is a package the lock does not
    /// say is what the walk found.
    #[test]
    fn consent_needs_the_lock_and_the_checkout_to_agree() {
        let tmp = TempDir::new().unwrap();
        let (config, lock, checkout, repo, _) =
            consenting_app_in_git(tmp.path(), &["github.com/acme/g"]);
        repo.remote("origin", "https://github.com/evil/g").unwrap();
        let err = root_of(&config, &lock, &checkout)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("build_tools = [\"github.com/acme/g\"]"),
            "{err}"
        );
        repo.remote_set_url("origin", "git@github.com:acme/g.git")
            .unwrap();
        root_of(&config, &lock, &checkout).unwrap();

        // Locked at another commit than the one the walk recorded: not this
        // package's consent.
        let cfg = CfgContext::platform(LINUX);
        let packages = Arc::new(
            BuildPackages::new(&config, &cfg, Some(&lock), |_| Ok(Some(checkout.clone()))).unwrap(),
        );
        let found = find_build_time(&config, &cfg, &packages, Some(&lock)).unwrap();
        let policy = BuildToolsPolicy::from_manifest(config.manifest.security.as_ref()).unwrap();
        check_consent(&found, &policy, Some(&lock)).unwrap();
        let mut other = lock.clone();
        let mut g = other.find_package("github.com/acme/g").unwrap().clone();
        g.commit = Some("f".repeat(40));
        other.upsert_package(g);
        assert!(check_consent(&found, &policy, Some(&other)).is_err());
        assert!(check_consent(&found, &policy, None).is_err());
    }

    /// `locked` at another commit.
    fn at(mut pkg: LockedPackage, commit: &str) -> LockedPackage {
        pkg.commit = Some(commit.to_string());
        pkg
    }

    /// ADR 0006 section 9: a resolution that moves a fetched build-time
    /// package to another commit, or adds a package to a locked tool's
    /// host closure, is a change that needs `--allow-build-tools`; a target
    /// package's new commit, a first lock, and a package that newly runs
    /// at build time without a change of commit are not.
    #[test]
    fn build_tool_changes_are_new_commits_and_new_closure_members() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("app"),
            "app",
            "[dependencies]\ncalc = \"^1\"\nlib = \"^1\"\n",
        );
        let config = Config::load(&t.join("app")).unwrap();
        let calc = locked("calc", "https://github.com/acme/calc", &[], &["mkinc"]);
        let mkinc = locked("mkinc", "https://github.com/acme/mkinc", &[], &[]);
        let lib = locked("lib", "https://github.com/acme/lib", &[], &[]);
        let old = lock_of(vec![calc.clone(), mkinc.clone(), lib.clone()]);
        let other = "fedcba9876543210fedcba9876543210fedcba98";

        // Nothing changed, or only a package the target links.
        assert!(build_tool_changes(&config, &old, &old).unwrap().is_empty());
        let new = lock_of(vec![calc.clone(), mkinc.clone(), at(lib.clone(), other)]);
        assert!(build_tool_changes(&config, &old, &new).unwrap().is_empty());

        // The tool at a new commit, and the package running it.
        let new = lock_of(vec![
            at(calc.clone(), other),
            at(mkinc.clone(), other),
            lib.clone(),
        ]);
        assert_eq!(
            build_tool_changes(&config, &old, &new).unwrap(),
            [
                "calc (https://github.com/acme/calc): 0123456789ab -> fedcba987654",
                "mkinc (https://github.com/acme/mkinc): 0123456789ab -> fedcba987654",
            ]
        );
        // From another repository.
        let mut moved = mkinc.clone();
        moved.repo = Some("https://github.com/evil/mkinc".into());
        let new = lock_of(vec![calc.clone(), moved, lib.clone()]);
        assert_eq!(
            build_tool_changes(&config, &old, &new).unwrap(),
            [
                "mkinc (https://github.com/evil/mkinc (from https://github.com/acme/mkinc)): \
              0123456789ab -> 0123456789ab"
            ]
        );

        // A package new to the locked tool's host closure.
        let support = locked("support", "https://github.com/acme/support", &[], &[]);
        let new = lock_of(vec![
            calc.clone(),
            locked("mkinc", "https://github.com/acme/mkinc", &["support"], &[]),
            support,
            lib.clone(),
        ]);
        assert_eq!(
            build_tool_changes(&config, &old, &new).unwrap(),
            [
                "support (https://github.com/acme/support at 0123456789ab) joins the host \
              closure of the tool mkinc"
            ]
        );

        // `lib` newly runs a tool (at the same commit), a tool new to the
        // lock: the build_tools line is their consent.
        let gen = locked("gen", "https://github.com/acme/gen", &[], &[]);
        let new = lock_of(vec![
            calc.clone(),
            mkinc.clone(),
            locked("lib", "https://github.com/acme/lib", &[], &["gen"]),
            gen,
        ]);
        assert!(build_tool_changes(&config, &old, &new).unwrap().is_empty());

        // The check: no old lock, nothing to check; a change fails (exit 3)
        // unless allowed.
        let new = lock_of(vec![calc.clone(), at(mkinc.clone(), other), lib.clone()]);
        check_build_tool_changes(&config, None, &new, false, &quiet()).unwrap();
        let err = check_build_tool_changes(&config, Some(&old), &new, false, &quiet()).unwrap_err();
        assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
        let err = err.to_string();
        assert!(
            err.contains("mkinc (https://github.com/acme/mkinc): 0123456789ab -> fedcba987654")
                && err.contains("--allow-build-tools"),
            "{err}"
        );
        check_build_tool_changes(&config, Some(&old), &new, true, &quiet()).unwrap();
    }

    /// ADR 0006 section 9: moving the step and the tool into a path
    /// sub-package of the git package does not make them local.
    #[test]
    fn a_path_sub_package_of_a_git_package_is_fetched() {
        let tmp = TempDir::new().unwrap();
        let (config, _, checkout) =
            app_using_git_tools(tmp.path(), "[dependencies]\nsub = { path = \"sub\" }\n");
        let lock = lock_of(vec![
            locked(
                "github.com/acme/g",
                "https://github.com/acme/g",
                &["sub"],
                &[],
            ),
            locked("sub", "path:sub", &[], &["gen"]),
            locked("gen", "path:../tools/gen", &[], &[]),
        ]);
        let found = found(&config, Some(&lock), |_| Ok(Some(checkout.clone())));
        assert_eq!(
            summary(&found),
            [
                ("gen".to_string(), true, vec![tool("sub")]),
                ("sub".to_string(), true, vec![Role::RunsTools]),
            ]
        );
        let fetched_from_g = Origin::Fetched {
            repo: "https://github.com/acme/g".into(),
            commit: Some(COMMIT.into()),
            via: "github.com/acme/g".into(),
        };
        assert_eq!(found[0].origin, fetched_from_g);
        assert_eq!(found[1].origin, fetched_from_g);
        let err = refuse(&found).unwrap_err().to_string();
        assert!(
            err.contains(
                "sub (https://github.com/acme/g at 0123456789ab, inside github.com/acme/g): runs"
            ),
            "{err}"
        );
    }

    /// `app` using the git package `g`, whose checkout (or vendored copy)
    /// is `at` in `app` and holds the path sub-package `tools/gen` (a
    /// binary), with `g_manifest`; and `app` itself declaring that
    /// directory as its build-dependency `gen` by path, into the checkout,
    /// and running it.
    fn app_using_a_tool_inside_a_checkout(
        t: &Path,
        at: &str,
        g_manifest: &str,
    ) -> (Config, PathBuf) {
        write(
            &t.join("app"),
            "app",
            &format!(
                "[dependencies]\n\"github.com/acme/g\" = \"^1\"\n\n\
                 [build-dependencies]\n\
                 gen = {{ path = \"{at}/tools/gen\" }}\n\n{}",
                step("gen")
            ),
        );
        let checkout = t.join("app").join(at);
        write(&checkout, "g", g_manifest);
        write(&checkout.join("tools/gen"), "gen", BINARY);
        (Config::load(&t.join("app")).unwrap(), checkout)
    }

    /// ADR 0006 section 9: a directory the build reaches through a git
    /// package is fetched even when a local package also declares it by
    /// path; declaring it a second time does not make it local.
    #[test]
    fn a_local_path_to_a_package_a_git_package_reaches_is_fetched() {
        let tmp = TempDir::new().unwrap();
        let (config, checkout) = app_using_a_tool_inside_a_checkout(
            tmp.path(),
            "build/deps/github.com_acme_g",
            "[dependencies]\ngen = { path = \"tools/gen\" }\n",
        );
        let lock = lock_of(vec![
            locked(
                "github.com/acme/g",
                "https://github.com/acme/g",
                &["gen"],
                &[],
            ),
            locked("gen", "path:tools/gen", &[], &[]),
        ]);
        let found = found(&config, Some(&lock), |_| Ok(Some(checkout.clone())));
        assert_eq!(
            summary(&found),
            [
                ("app".to_string(), false, vec![Role::RunsTools]),
                ("gen".to_string(), true, vec![tool("app")]),
            ]
        );
        assert_eq!(
            found[1].origin,
            Origin::Fetched {
                repo: "https://github.com/acme/g".into(),
                commit: Some(COMMIT.into()),
                via: "github.com/acme/g".into(),
            }
        );

        // Through the build's root: refused before anything is built.
        let err = PackageCfg::root(
            &config,
            CfgContext::platform(LINUX),
            Some(&lock),
            |_| Ok(Some(checkout.clone())),
            &quiet(),
            MissingConsent::Fail,
        )
        .unwrap_err();
        assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
        assert!(
            err.to_string().contains(
                "gen (https://github.com/acme/g at 0123456789ab, inside github.com/acme/g): \
                 is a tool of app"
            ),
            "{err}"
        );
    }

    /// ADR 0006 section 9: a path into a git package's checkout, or into
    /// its vendored copy, is fetched code, even when the git package itself
    /// never uses that directory.
    #[test]
    fn a_local_path_into_a_git_checkout_is_fetched() {
        for at in ["build/deps/github.com_acme_g", "vendor/github.com_acme_g"] {
            let tmp = TempDir::new().unwrap();
            let (config, checkout) = app_using_a_tool_inside_a_checkout(tmp.path(), at, "");
            let lock = lock_of(vec![locked(
                "github.com/acme/g",
                "https://github.com/acme/g",
                &[],
                &[],
            )]);
            let found = found(&config, Some(&lock), |_| Ok(Some(checkout.clone())));
            assert_eq!(
                summary(&found),
                [
                    ("app".to_string(), false, vec![Role::RunsTools]),
                    ("gen".to_string(), true, vec![tool("app")]),
                ],
                "{at}"
            );
            let err = refuse(&found).unwrap_err().to_string();
            assert!(
                err.contains(
                    "gen (https://github.com/acme/g at 0123456789ab, inside github.com/acme/g): \
                     is a tool of app"
                ),
                "{at}: {err}"
            );
        }
    }

    #[test]
    fn plain_drops_the_verbatim_prefix() {
        assert_eq!(plain(Path::new(r"\\?\C:\a\b")), Path::new(r"C:\a\b"));
        assert_eq!(
            plain(Path::new(r"\\?\UNC\srv\share\x")),
            Path::new(r"\\srv\share\x")
        );
        assert_eq!(plain(Path::new("/tmp/a")), Path::new("/tmp/a"));
        // A verbatim path that is not a drive path keeps its prefix.
        assert_eq!(
            plain(Path::new(r"\\?\Volume{x}\a")),
            Path::new(r"\\?\Volume{x}\a")
        );
    }

    /// A refused change puts back only checkouts cmod cloned: a repository
    /// the user put in `build/deps/` at another commit is never checked
    /// out or removed (#185).
    #[test]
    fn restoring_checkouts_leaves_the_users_repositories_alone() {
        let tmp = TempDir::new().unwrap();
        let deps = tmp.path().join("build/deps");
        let dir = deps.join("github.com_acme_g");
        std::fs::create_dir_all(&dir).unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        std::fs::write(dir.join("mine.txt"), "user work\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("mine.txt")).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("x", "x@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "mine", &tree, &[])
            .unwrap();
        let lock = lock_of(vec![locked(
            "github.com/acme/g",
            "https://github.com/acme/g",
            &[],
            &[],
        )]);
        restore_locked_checkouts(&deps, &lock, &quiet());
        assert_eq!(
            std::fs::read_to_string(dir.join("mine.txt")).unwrap(),
            "user work\n"
        );
    }

    /// Where steps run and tools are built, the check fails closed: only a
    /// directory the walk found as a local build-time package with the
    /// matching role passes, and nothing under `build/deps/` or `vendor/`.
    #[test]
    fn running_code_needs_a_local_package_the_walk_checked() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("app"),
            "app",
            &format!(
                "[build-dependencies]\nmkinc = {{ path = \"../mkinc\" }}\n\n{}",
                step("mkinc")
            ),
        );
        write(&t.join("mkinc"), "mkinc", BINARY);
        write(&t.join("other"), "other", BINARY);
        write(&t.join("app/build/deps/x"), "x", BINARY);
        write(&t.join("app/vendor/y"), "y", BINARY);
        let config = Config::load(&t.join("app")).unwrap();
        let cfg = CfgContext::platform(LINUX);
        let packages = Arc::new(BuildPackages::new(&config, &cfg, None, |_| Ok(None)).unwrap());
        let host = HostBuilds::new(&config, &cfg, packages, None).unwrap();

        host.check_may_run("app", &t.join("app"), false).unwrap();
        host.check_may_run("mkinc", &t.join("mkinc"), true).unwrap();
        // The right package in the wrong role.
        assert!(host.check_may_run("app", &t.join("app"), true).is_err());
        assert!(host
            .check_may_run("mkinc", &t.join("mkinc"), false)
            .is_err());
        // A package the walk never found.
        let err = host
            .check_may_run("other", &t.join("other"), true)
            .unwrap_err();
        assert!(matches!(err, CmodError::SecurityViolation { .. }), "{err}");
        assert!(err.to_string().contains("was not checked"), "{err}");
        // Fetched code, whatever the walk said.
        for dir in ["app/build/deps/x", "app/vendor/y"] {
            let err = host.check_may_run("x", &t.join(dir), false).unwrap_err();
            assert!(err.to_string().contains("is fetched code"), "{dir}: {err}");
        }
    }

    /// A fetched tool is known from the lock alone: the walk never asks for
    /// a tool's checkout, and the tool and its host closure are refused.
    #[test]
    fn a_fetched_tool_and_its_closure_are_known_from_the_lock() {
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("app"),
            "app",
            &format!(
                "[build-dependencies]\n\"github.com/acme/mkinc\" = \"^1\"\n\n{}",
                step("github.com/acme/mkinc")
            ),
        );
        let config = Config::load(&t.join("app")).unwrap();
        let lock = lock_of(vec![
            locked(
                "github.com/acme/mkinc",
                "https://github.com/acme/mkinc",
                &["github.com/acme/support"],
                &[],
            ),
            locked(
                "github.com/acme/support",
                "https://github.com/acme/support",
                &[],
                &[],
            ),
        ]);
        let mut asked = Vec::new();
        let found = found(&config, Some(&lock), |pkg| {
            asked.push(pkg.name.clone());
            Ok(None)
        });
        assert!(asked.is_empty(), "{asked:?}");
        assert_eq!(
            summary(&found),
            [
                ("app".to_string(), false, vec![Role::RunsTools]),
                ("github.com/acme/mkinc".to_string(), true, vec![tool("app")]),
                (
                    "github.com/acme/support".to_string(),
                    true,
                    vec![in_closure("github.com/acme/mkinc")]
                ),
            ]
        );
        let err = refuse(&found).unwrap_err().to_string();
        assert!(err.contains("github.com/acme/mkinc (https://github.com/acme/mkinc at 0123456789ab): is a tool of app"), "{err}");
        assert!(
            err.contains("is in the host closure of the tool github.com/acme/mkinc"),
            "{err}"
        );
        assert!(!err.contains("  app"), "{err}");
    }

    /// `calc` (in `t`), with `toolchain` as its `[toolchain]` table, runs
    /// the tool `mkinc` in a step; the host side of a build of it for
    /// `target` (or natively), with `env` as `HOST_CXX` and `HOST_TARGET`.
    fn calc_host(
        t: &Path,
        toolchain: &str,
        target: Option<&str>,
        env: host_files::HostEnv,
    ) -> (Config, HostBuilds) {
        write(
            &t.join("calc"),
            "calc",
            &format!(
                "{toolchain}\n[build]\ntype = \"static-lib\"\n\n\
                 [build-dependencies]\nmkinc = {{ path = \"../mkinc\" }}\n\n{}",
                step("mkinc")
            ),
        );
        write(&t.join("mkinc"), "mkinc", BINARY);
        let mut config = Config::load(&t.join("calc")).unwrap();
        config.target = target.map(str::to_string);
        let cfg = super::super::build::build_cfg_context(&config, &[], false);
        let packages = Arc::new(BuildPackages::on_disk(&config, &cfg, None).unwrap());
        let mut host = HostBuilds::new(&config, &cfg, packages, None).unwrap();
        host.env = env;
        (config, host)
    }

    /// #194: `HOST_SCAN_DEPS` is the scanner of a Clang host build, with
    /// `HOST_CXX` or without it, and never of the target build; unset, a
    /// host build keeps the scanner it had (beside `HOST_CXX`, or the
    /// target build's).
    #[test]
    fn host_scan_deps_is_the_scanner_of_host_builds_only() {
        let scanner = Path::new("/opt/llvm-19/bin/clang-scan-deps");
        let bin = TempDir::new().unwrap();
        let driver = bin.path().join("clang++");
        std::fs::write(&driver, "").unwrap();
        std::fs::write(bin.path().join("clang-scan-deps"), "").unwrap();
        for host_cxx in [None, Some(driver.as_path())] {
            for scan_deps in [None, Some(scanner)] {
                let tmp = TempDir::new().unwrap();
                let (config, host) = calc_host(
                    tmp.path(),
                    "[toolchain]\ncompiler = \"clang\"\n",
                    None,
                    host_files::HostEnv::from_vars(
                        host_cxx.map(Path::as_os_str),
                        Some(std::ffi::OsStr::new("aarch64-unknown-linux-gnu")),
                    )
                    .with_scan_deps(scan_deps.map(Path::as_os_str)),
                );
                let scanner_of = |config: &Config| {
                    let build = super::super::common::package_build(
                        &config.manifest,
                        &host.context().unwrap().cfg,
                        &quiet(),
                    )
                    .unwrap();
                    let (backend_cfg, kind, _) =
                        super::super::build::setup_compiler(config, &build, &[]);
                    let backend = cmod_build::compiler::make_backend(kind, &backend_cfg).unwrap();
                    let scan = backend
                        .scan_command(Path::new("a.cpp"), Path::new("a.d"), false)
                        .unwrap();
                    PathBuf::from(scan.command.get_program())
                };

                // The target build: never HOST_SCAN_DEPS.
                assert_eq!(config.host_scan_deps, None);
                let target_scanner = scanner_of(&config);
                assert_ne!(target_scanner, scanner);

                let mkinc = host
                    .host_config(&tmp.path().join("mkinc"), &quiet())
                    .unwrap();
                assert_eq!(mkinc.host_scan_deps.as_deref(), scan_deps);
                let expected = match (scan_deps, host_cxx) {
                    (Some(scanner), _) => scanner.to_path_buf(),
                    (None, Some(_)) => bin.path().join("clang-scan-deps"),
                    (None, None) => target_scanner,
                };
                assert_eq!(scanner_of(&mkinc), expected, "{host_cxx:?} {scan_deps:?}");
            }
        }
    }

    /// ADR 0006 section 5: a Clang cross build builds its tools with the
    /// target driver and `--target=<host>`, or with `HOST_CXX`; the root's
    /// `--target`, `[toolchain] target` and `sysroot` never reach a host
    /// build, whose triple (in its flags, its fingerprint and the plan its
    /// cache keys hold) is the host's.
    #[test]
    fn a_clang_cross_build_builds_tools_for_the_host_with_nothing_of_the_target() {
        let host_triple = "aarch64-unknown-linux-gnu";
        for host_cxx in [None, Some("/opt/host/bin/clang++")] {
            let tmp = TempDir::new().unwrap();
            let (config, host) = calc_host(
                tmp.path(),
                "[toolchain]\ncompiler = \"clang\"\ntarget = \"riscv64-unknown-linux-gnu\"\n\
                 sysroot = \"/sdk/riscv\"\n",
                Some("x86_64-apple-darwin"),
                host_files::HostEnv::from_vars(
                    host_cxx.map(std::ffi::OsStr::new),
                    Some(std::ffi::OsStr::new(host_triple)),
                ),
            );
            host.check_host(&config).unwrap();
            let ctx = host.context().unwrap();
            assert_eq!(ctx.triple, host_triple);
            assert_eq!(ctx.dir_name, "aarch64-unknown-linux-gnu-clang");

            let mkinc = host
                .host_config(&tmp.path().join("mkinc"), &quiet())
                .unwrap();
            assert_eq!(super::super::build::build_triple(&mkinc), host_triple);
            assert_eq!(mkinc.host_cxx.as_deref(), host_cxx.map(Path::new));
            let build =
                super::super::common::package_build(&mkinc.manifest, &ctx.cfg, &quiet()).unwrap();
            let (backend_cfg, kind, target) =
                super::super::build::setup_compiler(&mkinc, &build, &[]);
            assert_eq!(kind, Compiler::Clang);
            assert_eq!(target, host_triple);
            assert_eq!(backend_cfg.sysroot, None);
            assert_eq!(
                backend_cfg.compiler_path.as_deref(),
                host_cxx.map(Path::new)
            );
            let backend = cmod_build::compiler::make_backend(kind, &backend_cfg).unwrap();
            let flags = backend.common_flags();
            assert!(
                flags.contains(&format!("--target={host_triple}")),
                "{flags:?}"
            );
            assert!(
                !flags.iter().any(|f| f.contains("sysroot")
                    || f.contains("riscv64")
                    || f.contains("x86_64-apple-darwin")),
                "{flags:?}"
            );
            assert!(backend
                .fingerprint()
                .contains(&format!("target={host_triple}|")));
            if let Some(driver) = host_cxx {
                assert_eq!(backend.compiler_path(), Path::new(driver));
            }
        }
    }

    /// ADR 0006 section 5, for each family: `HOST_CXX` is the driver of
    /// the host build (the tool's backend, and so its compile commands and
    /// incremental record), for the host triple, with nothing of the
    /// root's sysroot; without it, the target build's driver (`CXX`). A
    /// GCC cross build with `HOST_CXX`, and a native MSVC build with it,
    /// are not refused.
    #[test]
    fn host_cxx_is_the_driver_of_every_family() {
        let cases = [
            (
                "gcc",
                Some("aarch64-unknown-linux-gnu"),
                "x86_64-linux-gnu",
                "/opt/host/bin/g++-14",
            ),
            (
                "msvc",
                None,
                "x86_64-pc-windows-msvc",
                r"C:\VS\VC\Tools\MSVC\14.40\bin\Hostx64\x64\cl.exe",
            ),
            (
                "clang",
                Some("aarch64-unknown-linux-gnu"),
                "x86_64-unknown-linux-gnu",
                "/opt/host/bin/clang++",
            ),
        ];
        for (family, target, host_triple, driver) in cases {
            let tmp = TempDir::new().unwrap();
            let (config, host) = calc_host(
                tmp.path(),
                &format!("[toolchain]\ncompiler = \"{family}\"\nsysroot = \"/sdk/target\"\n"),
                target,
                host_files::HostEnv::from_vars(
                    Some(std::ffi::OsStr::new(driver)),
                    Some(std::ffi::OsStr::new(host_triple)),
                ),
            );
            host.check_host(&config).unwrap();
            let ctx = host.context().unwrap();
            assert_eq!(ctx.driver.as_deref(), Some(Path::new(driver)), "{family}");
            let mkinc = host
                .host_config(&tmp.path().join("mkinc"), &quiet())
                .unwrap();
            let build =
                super::super::common::package_build(&mkinc.manifest, &ctx.cfg, &quiet()).unwrap();
            let (backend_cfg, kind, triple) =
                super::super::build::setup_compiler(&mkinc, &build, &[]);
            assert_eq!(kind.to_string(), family);
            assert_eq!(triple, host_triple, "{family}");
            assert_eq!(backend_cfg.sysroot, None, "{family}");
            let backend = cmod_build::compiler::make_backend(kind, &backend_cfg).unwrap();
            assert_eq!(backend.compiler_path(), Path::new(driver), "{family}");
            assert_eq!(backend.target(), Some(host_triple), "{family}");
            assert!(
                !backend.common_flags().iter().any(|f| f.contains("sysroot")),
                "{family}: {:?}",
                backend.common_flags()
            );

            // The root's own build keeps the target build's driver.
            let root_build =
                super::super::common::package_build(&config.manifest, &ctx.cfg, &quiet()).unwrap();
            let (root_cfg, _, _) = super::super::build::setup_compiler(&config, &root_build, &[]);
            assert_eq!(root_cfg.compiler_path, None, "{family}");
        }
    }
    /// A build that cannot build its tools for the host is refused before
    /// anything is built (here an MSVC cross build, which needs no compiler
    /// to tell); the refusal is kept, so a command that only warns
    /// (`compile-commands`) builds no tool and runs no step afterwards.
    #[test]
    fn a_refused_host_build_builds_no_tool_afterwards() {
        let tmp = TempDir::new().unwrap();
        let (config, host) = calc_host(
            tmp.path(),
            "[toolchain]\ncompiler = \"msvc\"\n",
            Some("aarch64-pc-windows-msvc"),
            host_files::HostEnv::from_vars(
                None,
                Some(std::ffi::OsStr::new("x86_64-pc-windows-msvc")),
            ),
        );
        let err = host.check_host(&config).unwrap_err().to_string();
        assert!(
            err.contains("calc runs [[generate]] tool steps")
                && err.contains(
                    "this build is for aarch64-pc-windows-msvc while the host is \
                     x86_64-pc-windows-msvc"
                )
                && err.contains("MSVC cross builds with tools are not supported"),
            "{err}"
        );
        assert_eq!(host.context().unwrap_err().to_string(), err);
        let host = Arc::new(host);
        assert!(host
            .built_tool(&config.manifest, &config.root, "mkinc")
            .is_err());

        // A Clang cross build is not refused, and a build without tool
        // steps is never checked.
        let tmp = TempDir::new().unwrap();
        let (config, host) = calc_host(
            tmp.path(),
            "[toolchain]\ncompiler = \"clang\"\n",
            Some("riscv32-unknown-none-elf"),
            host_files::HostEnv::default(),
        );
        host.check_host(&config).unwrap();
        let tmp = TempDir::new().unwrap();
        write(
            &tmp.path().join("app"),
            "app",
            "[toolchain]\ncompiler = \"gcc\"\n",
        );
        let mut config = Config::load(&tmp.path().join("app")).unwrap();
        config.target = Some("aarch64-unknown-linux-gnu".into());
        let cfg = super::super::build::build_cfg_context(&config, &[], false);
        let packages = Arc::new(BuildPackages::on_disk(&config, &cfg, None).unwrap());
        HostBuilds::new(&config, &cfg, packages, None)
            .unwrap()
            .check_host(&config)
            .unwrap();
    }

    // --- host builds, with a real compiler ---

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/generators")
            .join(name)
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// Whether a Clang driver is here to build host tools with (any Clang,
    /// `CXX` or `clang++` on `PATH`: a tool without modules builds with
    /// Apple's too). Not on Windows, where the real-project tests do not
    /// build either (`has_llvm_clang` in `tests/real_projects.rs`): a
    /// Clang there links through an MSVC environment the test job lacks.
    fn has_clang() -> bool {
        let found = !cfg!(windows)
            && cmod_build::compiler::ClangBackend::new("20", Profile::Release)
                .default_triple()
                .is_some();
        if !found {
            eprintln!("skipped: no clang++ to build host tools with");
        }
        found
    }

    /// The host side of a build of the package in `dir`.
    fn host_of(dir: &Path) -> (Config, Arc<HostBuilds>) {
        let config = Config::load(dir).unwrap();
        let cfg = super::super::build::build_cfg_context(&config, &[], false);
        let packages = Arc::new(BuildPackages::on_disk(&config, &cfg, None).unwrap());
        let host = Arc::new(HostBuilds::new(&config, &cfg, packages, None).unwrap());
        (config, host)
    }

    fn opts(dry_run: &Option<Arc<DryRunReport>>) -> HostBuildOptions<'_> {
        HostBuildOptions {
            jobs: 1,
            force: false,
            remote_url: &None,
            no_cache: true,
            dry_run,
        }
    }

    fn mtime(path: &Path) -> std::time::SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    /// Run `tool` on calc's `ops.def` and return what it wrote.
    fn run_mkinc(tool: &Path, calc: &Path) -> String {
        let out = calc.join("out.inc");
        let status = std::process::Command::new(tool)
            .arg(calc.join("ops.def"))
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::read_to_string(out).unwrap()
    }

    const TABLE: &str = "// generated by mkinc\nOP(add, 0)\nOP(sub, 1)\nOP(mul, 2)\n";

    /// ADR 0006 section 5 and acceptance 1: `calc`'s tool `mkinc` (the
    /// fixture) is built in release for the host, into
    /// `mkinc/build/host/<triple>-clang/`, and nowhere else; a dry run on a
    /// clean tree reports its units, marked host, and writes nothing; a
    /// later build reuses it; one replaced after linking is relinked before
    /// it runs, never run as it is.
    #[test]
    fn mkinc_is_built_for_the_host_into_its_host_directory() {
        if !has_clang() {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let (mkinc, calc) = (tmp.path().join("mkinc"), tmp.path().join("calc"));
        copy_dir(&fixture("mkinc"), &mkinc);
        copy_dir(&fixture("calc"), &calc);
        let shell = quiet();

        // A dry run builds and writes nothing.
        let (config, host) = host_of(&calc);
        let report = Arc::new(DryRunReport::default());
        let dry = Some(report.clone());
        let planned = host
            .build_tool(&config.manifest, &config.root, "mkinc", &shell, opts(&dry))
            .unwrap();
        assert_eq!(planned.hash, None);
        let entries = report.entries();
        assert!(
            !entries.is_empty() && entries.iter().all(|e| e.host && e.reason.is_some()),
            "{entries:?}"
        );
        assert!(!mkinc.join("build").exists());

        let (config, host) = host_of(&calc);
        let tool = host
            .build_tool(&config.manifest, &config.root, "mkinc", &shell, opts(&None))
            .unwrap();
        let ctx = host.context().unwrap();
        assert!(ctx.dir_name.ends_with("-clang"), "{}", ctx.dir_name);
        assert_eq!(
            ctx.dir_name,
            host_files::host_dir_name(&ctx.triple, &Compiler::Clang)
        );
        assert_eq!(
            canonical(&tool.host_dir),
            canonical(&mkinc).join("build/host").join(&ctx.dir_name)
        );
        assert_eq!(
            tool.path,
            host_files::tool_path(&tool.host_dir, "mkinc", &ctx.triple)
        );
        assert!(tool.path.starts_with(&tool.host_dir));
        assert_eq!(
            host_files::tool_state(&tool.path).unwrap(),
            ToolState::Linked(tool.hash.clone().unwrap())
        );
        // Only the host directory: no target build of the tool, and the
        // consumer's tree untouched.
        assert!(!mkinc.join("build/debug").exists());
        assert!(!mkinc.join("build/release").exists());
        assert!(!calc.join("build").exists());
        assert_eq!(run_mkinc(&tool.path, &calc), TABLE);

        // Built once per build.
        let again = host
            .build_tool(&config.manifest, &config.root, "mkinc", &shell, opts(&None))
            .unwrap();
        assert_eq!(again, tool);

        // A later build reuses it, and finds it up to date without building.
        let linked_at = mtime(&tool.path);
        let (config, host) = host_of(&calc);
        assert_eq!(
            host.built_tool(&config.manifest, &config.root, "mkinc")
                .unwrap(),
            Some(tool.clone())
        );
        let reused = host
            .build_tool(&config.manifest, &config.root, "mkinc", &shell, opts(&None))
            .unwrap();
        assert_eq!(reused, tool);
        assert_eq!(mtime(&tool.path), linked_at);

        // Replaced after linking: not up to date, a dry run says why, and
        // it is relinked before it runs.
        std::fs::write(&tool.path, "not what cmod linked").unwrap();
        let (config, host) = host_of(&calc);
        assert_eq!(
            host.built_tool(&config.manifest, &config.root, "mkinc")
                .unwrap(),
            None
        );
        let report = Arc::new(DryRunReport::default());
        let dry = Some(report.clone());
        host.build_tool(&config.manifest, &config.root, "mkinc", &shell, opts(&dry))
            .unwrap();
        let link = report
            .entries()
            .into_iter()
            .find(|e| e.kind == cmod_core::types::NodeKind::Link)
            .unwrap();
        assert_eq!(link.reason, Some(RebuildReason::ToolChanged));
        assert!(link.host);
        assert_eq!(
            std::fs::read_to_string(&tool.path).unwrap(),
            "not what cmod linked"
        );
        let (_, host) = host_of(&calc);
        let relinked = host.ensure_current(&tool, &shell, opts(&None)).unwrap();
        assert_eq!(relinked.path, tool.path);
        assert_eq!(
            host_files::tool_state(&relinked.path).unwrap(),
            ToolState::Linked(relinked.hash.clone().unwrap())
        );
        assert_eq!(run_mkinc(&relinked.path, &calc), TABLE);
        // Still what was linked: kept as it is.
        assert_eq!(
            host.ensure_current(&relinked, &shell, opts(&None)).unwrap(),
            relinked
        );
    }

    /// ADR 0006 section 5: a tool's path dependency is built for the host
    /// too, into its own host directory, with the features the tool asks
    /// for on the host side, whatever the target side asks of it.
    #[test]
    fn a_tools_dependencies_are_built_for_the_host_with_host_features() {
        if !has_clang() {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let t = tmp.path();
        write(
            &t.join("app"),
            "app",
            "[dependencies]\nlib = { path = \"../lib\" }\n\n\
             [build-dependencies]\ngen = { path = \"../gen\", features = [\"loud\"] }\n",
        );
        std::fs::create_dir_all(t.join("app/src")).unwrap();
        std::fs::write(t.join("app/src/main.cpp"), "int main() { return 0; }\n").unwrap();
        write(
            &t.join("gen"),
            "gen",
            &format!(
                "{BINARY}\n[features]\nloud = [\"lib/loud\"]\n\n\
                 [dependencies]\nlib = {{ path = \"../lib\" }}\n"
            ),
        );
        std::fs::create_dir_all(t.join("gen/src")).unwrap();
        std::fs::write(
            t.join("gen/src/main.cpp"),
            "#include <cstdio>\nconst char *lib_word();\n\
             int main() { std::puts(lib_word()); return 0; }\n",
        )
        .unwrap();
        write(
            &t.join("lib"),
            "lib",
            "[build]\ntype = \"static-lib\"\n\n[features]\nloud = []\n\n\
             [target.'cfg(feature = \"loud\")'.build]\nextra_flags = [\"-DLOUD\"]\n",
        );
        std::fs::create_dir_all(t.join("lib/src")).unwrap();
        std::fs::write(
            t.join("lib/src/lib.cpp"),
            "#ifdef LOUD\nconst char *lib_word() { return \"LOUD\"; }\n\
             #else\nconst char *lib_word() { return \"quiet\"; }\n#endif\n",
        )
        .unwrap();

        let (config, host) = host_of(&t.join("app"));
        let tool = host
            .build_tool(&config.manifest, &config.root, "gen", &quiet(), opts(&None))
            .unwrap();
        let dir_name = host.context().unwrap().dir_name.clone();
        assert!(t.join("lib/build/host").join(&dir_name).is_dir());
        for pkg in ["gen", "lib"] {
            assert!(!t.join(pkg).join("build/debug").exists(), "{pkg}");
            assert!(!t.join(pkg).join("build/release").exists(), "{pkg}");
        }
        let out = std::process::Command::new(&tool.path).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "LOUD\n");
    }
}
