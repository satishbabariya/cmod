use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::error::CmodError;

/// The lockfile format this cmod reads and writes. A lockfile with
/// another `version` is refused (see [`Lockfile::from_str`]); a change an
/// older cmod would misread raises it.
pub const LOCKFILE_VERSION: u32 = 1;

/// The cmod.lock lockfile format.
///
/// Locks exact dependency versions, commit hashes, and toolchain info
/// for reproducible builds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lockfile {
    /// Lockfile format version.
    pub version: u32,

    /// Integrity hash of the package data (SHA-256), for `--verify` mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,

    /// Locked packages.
    #[serde(default, rename = "package")]
    pub packages: Vec<LockedPackage>,
}

/// A single locked dependency in the lockfile.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedPackage {
    /// Dependency key (e.g., `github.com/fmtlib/fmt`).
    pub name: String,

    /// Exact resolved version string.
    pub version: String,

    /// Source type (`git` or `path`).
    #[serde(default)]
    pub source: Option<String>,

    /// Git repository URL.
    #[serde(default)]
    pub repo: Option<String>,

    /// Exact commit hash.
    #[serde(default)]
    pub commit: Option<String>,

    /// Content hash of the resolved sources.
    #[serde(default)]
    pub hash: Option<String>,

    /// Locked toolchain info for this package.
    #[serde(default)]
    pub toolchain: Option<LockedToolchain>,

    /// Locked target platforms.
    #[serde(default)]
    pub targets: BTreeMap<String, toml::Value>,

    /// Dependencies of this package.
    #[serde(default)]
    pub deps: Vec<String>,

    /// Activated features for this package.
    #[serde(default)]
    pub features: Vec<String>,

    /// The package's build-dependencies (ADR 0006): the names of its
    /// `[build-dependencies]`, the host tools its `[[generate]]` steps run.
    /// A tool is not linked into the package, so these are kept apart from
    /// `deps`. Written only when there are some, so a lock without
    /// build-dependencies is the file it was before they existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub build_deps: Vec<String>,
}

/// Toolchain info locked in the lockfile.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedToolchain {
    #[serde(default)]
    pub compiler: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub stdlib: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
}

impl Lockfile {
    /// Create a new empty lockfile.
    pub fn new() -> Self {
        Lockfile {
            version: LOCKFILE_VERSION,
            integrity: None,
            packages: Vec::new(),
        }
    }

    /// Load a lockfile from disk. A file that cannot be read is
    /// [`CmodError::LockfileNotFound`]; one this cmod cannot parse is
    /// [`CmodError::InvalidLockfile`], with the path.
    pub fn load(path: &Path) -> Result<Self, CmodError> {
        let content = std::fs::read_to_string(path).map_err(|_| CmodError::LockfileNotFound)?;
        Self::from_str(&content).map_err(|e| match e {
            CmodError::InvalidLockfile { reason } => CmodError::InvalidLockfile {
                reason: format!("{}: {}", path.display(), reason),
            },
            e => e,
        })
    }

    /// The lockfile at `path`, or `None` when there is none. A lockfile
    /// that is there but cannot be read is an error, not `None`: a command
    /// that went on without it would resolve afresh and replace it, losing
    /// what a newer cmod wrote.
    pub fn load_existing(path: &Path) -> Result<Option<Self>, CmodError> {
        if !path.exists() {
            return Ok(None);
        }
        Self::load(path).map(Some)
    }

    /// Parse a lockfile from a TOML string.
    ///
    /// The format `version` is read first: a lockfile from a newer cmod is
    /// refused as such, before any key it has that this cmod does not know.
    /// An unknown key in a lockfile of this version is refused too, as one
    /// a newer cmod may have added.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(content: &str) -> Result<Self, CmodError> {
        let invalid = |reason: String| CmodError::InvalidLockfile { reason };
        let table: toml::Table = content
            .parse()
            .map_err(|e: toml::de::Error| invalid(e.to_string()))?;
        match table.get("version") {
            Some(toml::Value::Integer(v)) if *v == i64::from(LOCKFILE_VERSION) => {}
            Some(toml::Value::Integer(v)) if *v > i64::from(LOCKFILE_VERSION) => {
                return Err(invalid(format!(
                    "it is lockfile format version {}, written by a newer cmod; this cmod \
                     ({}) reads version {}. Install a newer cmod to use it",
                    v,
                    env!("CARGO_PKG_VERSION"),
                    LOCKFILE_VERSION
                )));
            }
            Some(v) => {
                return Err(invalid(format!(
                    "`version = {}` is not a lockfile format version; this cmod ({}) reads \
                     version {}",
                    v,
                    env!("CARGO_PKG_VERSION"),
                    LOCKFILE_VERSION
                )));
            }
            None => {
                return Err(invalid(format!(
                    "it has no format `version`; this cmod ({}) reads version {}",
                    env!("CARGO_PKG_VERSION"),
                    LOCKFILE_VERSION
                )));
            }
        }
        toml::from_str(content).map_err(|e: toml::de::Error| {
            let msg = e.to_string();
            if msg.contains("unknown field") {
                invalid(format!(
                    "{}\nThis cmod ({}) does not know that key: a newer cmod may have \
                     written it. Install a newer cmod to use this lockfile",
                    msg.trim_end(),
                    env!("CARGO_PKG_VERSION")
                ))
            } else {
                invalid(msg)
            }
        })
    }

    /// Serialize lockfile to TOML.
    pub fn to_toml_string(&self) -> Result<String, CmodError> {
        toml::to_string_pretty(self).map_err(|e| CmodError::LockfileIntegrity {
            reason: e.to_string(),
        })
    }

    /// Write the lockfile to disk, with the integrity hash of the packages
    /// it writes, which it also keeps, so a build verifying the lockfile it
    /// just resolved checks that hash. Every command that changes the
    /// packages saves through here (add, remove, update, a build's
    /// resolve): one that kept the loaded hash left a lockfile `--verify`
    /// rejects, and one that dropped it turned the check off.
    pub fn save(&mut self, path: &Path) -> Result<(), CmodError> {
        self.compute_integrity();
        let content = self.to_toml_string()?;
        std::fs::write(path, content)?;
        Ok(())
    }

    /// Find a locked package by name.
    pub fn find_package(&self, name: &str) -> Option<&LockedPackage> {
        self.packages.iter().find(|p| p.name == name)
    }

    /// Check that no two packages share a checkout directory
    /// ([`crate::types::dependency_dir_key`]): the build would compile
    /// both from one checkout. An earlier cmod could lock such names.
    pub fn check_checkout_dirs(&self) -> Result<(), CmodError> {
        let mut dirs: BTreeMap<String, &str> = BTreeMap::new();
        for pkg in &self.packages {
            let key = crate::types::dependency_dir_key(&pkg.name);
            if let Some(other) = dirs.insert(key, &pkg.name) {
                return Err(crate::types::shared_checkout_dir(
                    other, None, &pkg.name, None,
                ));
            }
        }
        Ok(())
    }

    /// Add or update a locked package.
    pub fn upsert_package(&mut self, pkg: LockedPackage) {
        if let Some(existing) = self.packages.iter_mut().find(|p| p.name == pkg.name) {
            *existing = pkg;
        } else {
            self.packages.push(pkg);
        }
        // Keep packages sorted for deterministic output.
        self.packages.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// Remove a package from the lockfile.
    pub fn remove_package(&mut self, name: &str) {
        self.packages.retain(|p| p.name != name);
    }

    /// Check whether the lockfile contains any packages.
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// The packages only host tools need (ADR 0006), for readers of the
    /// lock: those reachable, through `deps` and `build_deps`, from a
    /// build-dependency (`root_tools`, the root manifest's, or a package's
    /// `build_deps`), and not through `deps` alone from what the target
    /// builds: `root_deps` and every package no build edge reaches. A
    /// package used both ways is not in it.
    pub fn build_only_packages<'a>(
        &'a self,
        root_deps: impl IntoIterator<Item = &'a str>,
        root_tools: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        let closure = |seeds: Vec<&str>, follow_tools: bool| {
            let mut seen = BTreeSet::new();
            let mut todo = seeds;
            while let Some(name) = todo.pop() {
                let Some(pkg) = self.find_package(name) else {
                    continue;
                };
                if seen.insert(name.to_string()) {
                    todo.extend(pkg.deps.iter().map(String::as_str));
                    if follow_tools {
                        todo.extend(pkg.build_deps.iter().map(String::as_str));
                    }
                }
            }
            seen
        };
        let tools = self
            .packages
            .iter()
            .flat_map(|p| p.build_deps.iter().map(String::as_str));
        let host = closure(root_tools.into_iter().chain(tools).collect(), true);
        if host.is_empty() {
            return host;
        }
        let others = self
            .packages
            .iter()
            .map(|p| p.name.as_str())
            .filter(|name| !host.contains(*name));
        let target = closure(root_deps.into_iter().chain(others).collect(), false);
        host.into_iter()
            .filter(|name| !target.contains(name))
            .collect()
    }

    /// Compute the integrity hash string from the package data.
    ///
    /// The hash covers all package names, versions, commits, content hashes,
    /// deps, and toolchain info in a deterministic order.
    fn integrity_hash(&self) -> String {
        let mut hasher = Sha256::new();
        for pkg in &self.packages {
            hasher.update(pkg.name.as_bytes());
            hasher.update(b":");
            hasher.update(pkg.version.as_bytes());
            hasher.update(b":");
            if let Some(ref commit) = pkg.commit {
                hasher.update(commit.as_bytes());
            }
            hasher.update(b":");
            if let Some(ref hash) = pkg.hash {
                hasher.update(hash.as_bytes());
            }
            hasher.update(b":");
            // Include deps in the hash for completeness
            for dep in &pkg.deps {
                hasher.update(dep.as_bytes());
                hasher.update(b",");
            }
            // Build edges only when there are some: a lock without them
            // keeps the integrity hash it had before they existed.
            if !pkg.build_deps.is_empty() {
                hasher.update(b"build:");
                for dep in &pkg.build_deps {
                    hasher.update(dep.as_bytes());
                    hasher.update(b",");
                }
            }
            hasher.update(b":");
            // Include toolchain info
            if let Some(ref tc) = pkg.toolchain {
                if let Some(ref c) = tc.compiler {
                    hasher.update(c.as_bytes());
                }
                hasher.update(b"/");
                if let Some(ref v) = tc.version {
                    hasher.update(v.as_bytes());
                }
                hasher.update(b"/");
                if let Some(ref t) = tc.target {
                    hasher.update(t.as_bytes());
                }
            }
            hasher.update(b"\n");
        }
        let result = hasher.finalize();
        format!("sha256:{}", hex::encode(result))
    }

    /// Compute and set the integrity hash from the package data.
    ///
    /// The hash covers all package names, versions, commits, content hashes,
    /// deps, and toolchain info in a deterministic order.
    pub fn compute_integrity(&mut self) {
        self.integrity = Some(self.integrity_hash());
    }

    /// Verify the lockfile integrity hash matches the package data.
    ///
    /// Returns Ok(()) if no integrity hash is set (backwards compatible).
    pub fn verify_integrity(&self) -> Result<(), CmodError> {
        let expected = match self.integrity.as_ref() {
            Some(h) => h,
            None => return Ok(()), // No integrity hash = don't verify
        };

        let computed = self.integrity_hash();

        if computed != *expected {
            return Err(CmodError::LockfileIntegrity {
                reason: format!(
                    "integrity hash mismatch: expected {}, computed {}",
                    expected, computed
                ),
            });
        }

        Ok(())
    }
}

impl Default for Lockfile {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_lockfile() {
        let lock = Lockfile::new();
        assert_eq!(lock.version, 1);
        assert!(lock.is_empty());
    }

    #[test]
    fn test_lockfile_roundtrip() {
        let mut lock = Lockfile::new();
        lock.upsert_package(LockedPackage {
            name: "github.com/fmtlib/fmt".to_string(),
            version: "10.2.1".to_string(),
            source: Some("git".to_string()),
            repo: Some("https://github.com/fmtlib/fmt".to_string()),
            commit: Some("a1b2c3d4".to_string()),
            hash: Some("sha256:abcdef1234567890".to_string()),
            toolchain: Some(LockedToolchain {
                compiler: Some("clang".to_string()),
                version: Some("18.1.0".to_string()),
                stdlib: Some("libc++".to_string()),
                target: Some("x86_64-linux-gnu".to_string()),
            }),
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });

        let toml_str = lock.to_toml_string().unwrap();
        let parsed = Lockfile::from_str(&toml_str).unwrap();
        assert_eq!(parsed.packages.len(), 1);
        assert_eq!(parsed.packages[0].name, "github.com/fmtlib/fmt");
        assert_eq!(parsed.packages[0].version, "10.2.1");
        assert_eq!(parsed.packages[0].commit.as_deref(), Some("a1b2c3d4"));
    }

    #[test]
    fn test_lockfile_upsert_and_remove() {
        let mut lock = Lockfile::new();

        lock.upsert_package(LockedPackage {
            name: "pkg_a".to_string(),
            version: "1.0.0".to_string(),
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
        lock.upsert_package(LockedPackage {
            name: "pkg_b".to_string(),
            version: "2.0.0".to_string(),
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
        assert_eq!(lock.packages.len(), 2);

        // Upsert (update) pkg_a
        lock.upsert_package(LockedPackage {
            name: "pkg_a".to_string(),
            version: "1.1.0".to_string(),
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
        assert_eq!(lock.packages.len(), 2);
        assert_eq!(lock.find_package("pkg_a").unwrap().version, "1.1.0");

        lock.remove_package("pkg_b");
        assert_eq!(lock.packages.len(), 1);
        assert!(lock.find_package("pkg_b").is_none());
    }

    #[test]
    fn test_integrity_hash_roundtrip() {
        let mut lock = Lockfile::new();
        lock.upsert_package(LockedPackage {
            name: "dep_a".to_string(),
            version: "1.0.0".to_string(),
            source: Some("git".to_string()),
            repo: None,
            commit: Some("abc123".to_string()),
            hash: Some("sha256:deadbeef".to_string()),
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });
        lock.compute_integrity();

        assert!(lock.integrity.is_some());
        assert!(lock.integrity.as_ref().unwrap().starts_with("sha256:"));
        assert!(lock.verify_integrity().is_ok());
    }

    #[test]
    fn test_save_writes_the_integrity_of_what_it_saves() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("cmod.lock");
        let mut lock = Lockfile::new();
        for name in ["a", "b"] {
            lock.upsert_package(LockedPackage {
                name: name.to_string(),
                version: "1.0.0".to_string(),
                source: Some("git".to_string()),
                repo: None,
                commit: Some("abc".to_string()),
                hash: None,
                toolchain: None,
                targets: BTreeMap::new(),
                deps: Vec::new(),
                features: Vec::new(),
                build_deps: Vec::new(),
            });
        }
        lock.compute_integrity();
        lock.save(&path).unwrap();

        // A command that loads it, changes a package and saves it...
        let mut loaded = Lockfile::load(&path).unwrap();
        loaded.remove_package("a");
        loaded.save(&path).unwrap();
        let saved = Lockfile::load(&path).unwrap();
        assert!(saved.integrity.is_some());
        assert!(saved.verify_integrity().is_ok());

        // ...and one that never computed a hash.
        let mut fresh = Lockfile::new();
        fresh.upsert_package(saved.packages[0].clone());
        fresh.save(&path).unwrap();
        let saved = Lockfile::load(&path).unwrap();
        assert!(saved.integrity.is_some());
        assert!(saved.verify_integrity().is_ok());
        // The lockfile saved carries the hash it wrote, for a caller that
        // goes on to verify it (a build's resolve with --verify).
        assert_eq!(fresh.integrity, saved.integrity);
    }

    #[test]
    fn test_integrity_hash_detects_tampering() {
        let mut lock = Lockfile::new();
        lock.upsert_package(LockedPackage {
            name: "dep_a".to_string(),
            version: "1.0.0".to_string(),
            source: Some("git".to_string()),
            repo: None,
            commit: Some("abc123".to_string()),
            hash: Some("sha256:deadbeef".to_string()),
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });
        lock.compute_integrity();

        // Tamper with a package version
        lock.packages[0].version = "2.0.0".to_string();

        let result = lock.verify_integrity();
        assert!(result.is_err());
    }

    #[test]
    fn test_integrity_hash_deterministic() {
        let mut lock1 = Lockfile::new();
        lock1.upsert_package(LockedPackage {
            name: "dep".to_string(),
            version: "1.0.0".to_string(),
            source: None,
            repo: None,
            commit: Some("abc".to_string()),
            hash: None,
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        });
        lock1.compute_integrity();

        let mut lock2 = lock1.clone();
        lock2.integrity = None;
        lock2.compute_integrity();

        assert_eq!(lock1.integrity, lock2.integrity);
    }

    /// Every committed example lock reads and writes back to the same
    /// bytes, integrity included: `build_deps` (ADR 0006) changes nothing
    /// for a lock without build-dependencies.
    #[test]
    fn test_example_locks_are_unchanged_by_build_deps() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut checked = 0;
        for entry in std::fs::read_dir(&examples).unwrap() {
            let path = entry.unwrap().path().join("cmod.lock");
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            // A Windows checkout may have converted the line endings.
            let text = text.replace("\r\n", "\n");
            let mut lock = Lockfile::from_str(&text).unwrap();
            assert!(lock.packages.iter().all(|p| p.build_deps.is_empty()));
            if lock.integrity.is_some() {
                lock.verify_integrity()
                    .unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
                assert_eq!(lock.to_toml_string().unwrap(), text, "{}", path.display());
            }
            lock.compute_integrity();
            assert!(!lock.to_toml_string().unwrap().contains("build_deps"));
            checked += 1;
        }
        assert!(checked >= 4, "found {} example locks", checked);
    }

    #[test]
    fn test_build_deps_are_written_and_hashed_only_when_present() {
        let pkg = |build_deps: Vec<String>| LockedPackage {
            name: "calc".to_string(),
            version: "1.0.0".to_string(),
            source: Some("git".to_string()),
            repo: Some("https://example.com/calc".to_string()),
            commit: Some("abc".to_string()),
            hash: Some("sha256:00".to_string()),
            toolchain: None,
            targets: BTreeMap::new(),
            deps: vec!["lib".to_string()],
            features: vec![],
            build_deps,
        };
        let mut without = Lockfile::new();
        without.upsert_package(pkg(vec![]));
        without.compute_integrity();
        let mut with = Lockfile::new();
        with.upsert_package(pkg(vec!["mkinc".to_string()]));
        with.compute_integrity();

        let text = without.to_toml_string().unwrap();
        assert!(!text.contains("build_deps"), "{text}");
        let text = with.to_toml_string().unwrap();
        assert!(text.contains("build_deps = [\"mkinc\"]"), "{text}");
        assert_ne!(with.integrity, without.integrity);

        let parsed = Lockfile::from_str(&text).unwrap();
        assert_eq!(parsed.packages[0].build_deps, vec!["mkinc".to_string()]);
        parsed.verify_integrity().unwrap();
        // A build edge is not a link edge: moving the name changes the hash.
        let mut moved = parsed.clone();
        moved.packages[0].build_deps.clear();
        moved.packages[0].deps.push("mkinc".to_string());
        assert!(moved.verify_integrity().is_err());
    }

    #[test]
    fn test_verify_integrity_no_hash_passes() {
        let lock = Lockfile::new();
        assert!(lock.verify_integrity().is_ok());
    }

    /// `app -> calc -[build]-> mkinc -> {support, shared}`, `calc ->
    /// shared`, and the root's own tool `gen`: what only tools need is
    /// `gen`, `mkinc` and `support`.
    #[test]
    fn test_build_only_packages() {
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
        let mut lock = Lockfile::new();
        for p in [
            pkg("calc", &["shared"], &["mkinc"]),
            pkg("mkinc", &["support", "shared"], &[]),
            pkg("support", &[], &[]),
            pkg("shared", &[], &[]),
            pkg("gen", &[], &[]),
        ] {
            lock.upsert_package(p);
        }
        let only = lock.build_only_packages(["calc"], ["gen"]);
        assert_eq!(
            only.iter().map(String::as_str).collect::<Vec<_>>(),
            ["gen", "mkinc", "support"]
        );
        // A tool the root also depends on is the target's too.
        let only = lock.build_only_packages(["calc", "mkinc"], []);
        assert!(only.is_empty(), "{only:?}");
        // Without build edges, nothing is.
        let mut plain = lock.clone();
        plain.packages.iter_mut().for_each(|p| p.build_deps.clear());
        assert!(plain.build_only_packages(["calc"], []).is_empty());
    }

    fn invalid(content: &str) -> String {
        match Lockfile::from_str(content) {
            Err(CmodError::InvalidLockfile { reason }) => reason,
            other => panic!("expected an invalid lockfile, got {:?}", other.map(|_| ())),
        }
    }

    /// ADR 0010, B1: a lockfile from a newer cmod is refused as such, before
    /// the keys this cmod does not know.
    #[test]
    fn test_a_newer_lockfile_version_is_refused() {
        let err = invalid("version = 99\nfuture_key = \"x\"\n");
        assert!(
            err.starts_with(
                "it is lockfile format version 99, written by a newer cmod; this cmod ("
            ),
            "{err}"
        );
        assert!(
            err.ends_with(") reads version 1. Install a newer cmod to use it"),
            "{err}"
        );
        assert!(err.contains(env!("CARGO_PKG_VERSION")), "{err}");
    }

    #[test]
    fn test_a_lockfile_without_a_known_version_is_refused() {
        assert!(invalid("version = 0\n").contains("`version = 0` is not a lockfile format version"));
        assert!(invalid("version = \"1\"\n").contains("is not a lockfile format version"));
        assert!(invalid("[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n")
            .starts_with("it has no format `version`"));
    }

    /// A key this version does not have may be one a newer cmod added
    /// without raising `version`: refused, at the top and in a package.
    #[test]
    fn test_unknown_lockfile_keys_are_refused() {
        let err = invalid("version = 1\nfuture_key = \"x\"\n");
        assert!(err.contains("unknown field `future_key`"), "{err}");
        assert!(err.contains("a newer cmod may have written it"), "{err}");
        let err = invalid(
            "version = 1\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\nmirror = \"x\"\n",
        );
        assert!(err.contains("unknown field `mirror`"), "{err}");
        let err = invalid(
            "version = 1\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n\
             [package.toolchain]\nabi = \"x\"\n",
        );
        assert!(err.contains("unknown field `abi`"), "{err}");
    }

    /// `load_existing`: no file is `None`; a file that cannot be read is an
    /// error naming it, so a command does not resolve afresh over it.
    #[test]
    fn test_load_existing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cmod.lock");
        assert!(Lockfile::load_existing(&path).unwrap().is_none());
        Lockfile::new().save(&path).unwrap();
        assert!(Lockfile::load_existing(&path).unwrap().is_some());
        std::fs::write(&path, "version = 2\n").unwrap();
        match Lockfile::load_existing(&path) {
            Err(CmodError::InvalidLockfile { reason }) => {
                assert!(
                    reason.starts_with(&format!(
                        "{}: it is lockfile format version 2",
                        path.display()
                    )),
                    "{reason}"
                )
            }
            other => panic!("expected an invalid lockfile, got {:?}", other.map(|_| ())),
        }
    }
}
