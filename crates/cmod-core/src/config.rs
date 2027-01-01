use std::path::{Path, PathBuf};

use crate::error::CmodError;
use crate::manifest::{Build, Manifest};
use crate::shell::Verbosity;
use crate::types::{sanitize_package_name_for_path, Profile};

/// Global context for a cmod session.
///
/// Holds resolved paths, the parsed manifest, and runtime configuration.
pub struct Config {
    /// Path to the project root (directory containing cmod.toml).
    pub root: PathBuf,

    /// Path to the manifest file.
    pub manifest_path: PathBuf,

    /// Parsed manifest.
    pub manifest: Manifest,

    /// Path to the lockfile.
    pub lockfile_path: PathBuf,

    /// Build profile.
    pub profile: Profile,

    /// Target triple override (from CLI or manifest).
    pub target: Option<String>,

    /// Whether to use the lockfile strictly (--locked).
    pub locked: bool,

    /// Whether to allow network access.
    pub offline: bool,

    /// Output verbosity level.
    pub verbosity: Verbosity,

    /// Explicitly enabled features (from --features CLI flag).
    pub enabled_features: Vec<String>,

    /// Whether default features are disabled (from --no-default-features).
    pub no_default_features: bool,

    /// Skip build cache lookups.
    pub no_cache: bool,

    /// Compile the package's own code with coverage instrumentation
    /// (`cmod test --coverage`), into a build directory of its own
    /// ([`Config::build_dir`]), so instrumented and plain objects never mix.
    /// Set for the root, its path dependencies and workspace members, never
    /// for a git dependency or a host build.
    pub coverage: bool,

    /// Set when the package is built as a host tool (ADR 0006): the
    /// `<triple>-<compiler>` directory under `build/host/` the build writes
    /// to ([`Config::build_dir`]), whatever the profile. `None` for a build
    /// for the target.
    pub host: Option<String>,

    /// The host build directory itself, for a fetched package built for
    /// the host (ADR 0006 section 5): outside its checkout, under the
    /// root's `build/host/`, so a `build/` committed in the checkout is
    /// never read or written. It overrides [`Config::build_dir`]; `None`
    /// builds under the package's own `build/`.
    pub host_dir: Option<PathBuf>,

    /// The compiler driver of a host build, `HOST_CXX` (ADR 0006 section
    /// 5). `None` builds with the target build's driver (`CXX`, or the
    /// family's on `PATH`), and always for a build for the target.
    pub host_cxx: Option<PathBuf>,

    /// Clang's dependency scanner for a host build, `HOST_SCAN_DEPS`
    /// (ADR 0006 section 5). `None` keeps the scanner of the driver
    /// (beside `HOST_CXX`, else `SCAN_DEPS` or beside `CXX`), and always
    /// for a build for the target.
    pub host_scan_deps: Option<PathBuf>,

    /// The root of the workspace the package is a member of, when a
    /// command runs in a member (see [`Config::join_workspace`]): the
    /// lockfile, the checkouts in `build/deps` and `vendor` are the
    /// workspace's. `None` for a package on its own and for a workspace
    /// root.
    pub workspace_root: Option<PathBuf>,
}

impl Config {
    /// Load configuration from the current working directory (or a specified path).
    ///
    /// This is the root of whatever command runs: its `[security]
    /// build_tools` entries are checked here, and only here, since only the
    /// root's count (ADR 0006 section 9); a dependency's, loaded with
    /// [`Config::load_package`], is never read.
    pub fn load(start_dir: &Path) -> Result<Self, CmodError> {
        let manifest_path =
            Manifest::find(start_dir).ok_or_else(|| CmodError::ManifestNotFound {
                path: start_dir.join("cmod.toml").display().to_string(),
            })?;
        let config = Self::from_manifest_path(manifest_path)?;
        if let Some(security) = &config.manifest.security {
            security.check_build_tools().map_err(|e| match e {
                CmodError::InvalidManifest { reason } => CmodError::InvalidManifest {
                    reason: format!("{}: {}", config.manifest_path.display(), reason),
                },
                other => other,
            })?;
        }
        Ok(config)
    }

    /// Load the configuration of the package in `dir`, a dependency's
    /// directory, from `dir/cmod.toml` only: unlike [`Config::load`], never
    /// from a directory above it, so a dependency directory without a
    /// manifest is never taken for the package that holds it (or, through
    /// a link, for one elsewhere).
    pub fn load_package(dir: &Path) -> Result<Self, CmodError> {
        let manifest_path = dir.join("cmod.toml");
        if !manifest_path.is_file() {
            return Err(CmodError::ManifestNotFound {
                path: manifest_path.display().to_string(),
            });
        }
        Self::from_manifest_path(manifest_path)
    }

    /// The configuration of the package whose manifest is `manifest_path`.
    fn from_manifest_path(manifest_path: PathBuf) -> Result<Self, CmodError> {
        let root = manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();

        let manifest = Manifest::load(&manifest_path)?;
        let lockfile_path = root.join("cmod.lock");

        Ok(Config {
            root,
            manifest_path,
            manifest,
            lockfile_path,
            profile: Profile::Debug,
            target: None,
            locked: false,
            offline: false,
            verbosity: Verbosity::Normal,
            enabled_features: Vec::new(),
            no_default_features: false,
            no_cache: false,
            coverage: false,
            host: None,
            host_dir: None,
            host_cxx: None,
            host_scan_deps: None,
            workspace_root: None,
        })
    }

    /// Build output directory: `build/<profile>`, `build/<profile>-coverage`
    /// with [`Config::coverage`], or for a host build (ADR 0006) `build/host/<triple>-<compiler>` (see [`Config::host`]),
    /// or [`Config::host_dir`] when it is set.
    pub fn build_dir(&self) -> PathBuf {
        if let Some(dir) = &self.host_dir {
            return dir.clone();
        }
        if let Some(host) = &self.host {
            return self.root.join("build").join("host").join(host);
        }
        let profile_name = match (self.profile, self.coverage) {
            (Profile::Debug, false) => "debug",
            (Profile::Release, false) => "release",
            (Profile::Debug, true) => "debug-coverage",
            (Profile::Release, true) => "release-coverage",
        };
        self.root.join("build").join(profile_name)
    }

    /// Where `cmod test --coverage` writes its profiles and the merged one:
    /// `build/<profile>/coverage`, or `build/<profile>/<member>/coverage`
    /// for a workspace member, when `self` is the workspace root's.
    pub fn coverage_report_dir(&self, member: Option<&str>) -> PathBuf {
        let profile_name = match self.profile {
            Profile::Debug => "debug",
            Profile::Release => "release",
        };
        let mut dir = self.root.join("build").join(profile_name);
        if let Some(member) = member {
            dir.push(member);
        }
        dir.join("coverage")
    }

    /// The directory this build writes the package's `[[generate]]`
    /// outputs to: [`crate::manifest::generated_include_dir`] for a build
    /// for the target, with or without coverage (the headers are the same),
    /// and `gen/include` under [`Config::build_dir`] for a host build.
    pub fn generated_include_dir(&self) -> PathBuf {
        if self.host_dir.is_none() && self.host.is_none() {
            return crate::manifest::generated_include_dir(&self.root, self.profile);
        }
        self.build_dir().join("gen").join("include")
    }

    /// Local cache directory.
    pub fn cache_dir(&self) -> PathBuf {
        if let Some(ref cache) = self.manifest.cache {
            if let Some(ref local) = cache.local_path {
                return local.clone();
            }
        }
        dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from(".cache"))
            .join("cmod")
    }

    /// Use the lockfile, the dependency checkouts and the vendored copies
    /// of the workspace whose root is `root`, as every command run in a
    /// member does (#271). The member's own build output stays under its
    /// [`Config::build_dir`].
    pub fn join_workspace(&mut self, root: PathBuf) {
        self.lockfile_path = root.join("cmod.lock");
        self.workspace_root = Some(root);
    }

    /// The directory whose `cmod.lock`, `build/deps` and `vendor` the
    /// package uses: its workspace's root, or its own.
    pub fn lock_root(&self) -> &Path {
        self.workspace_root.as_deref().unwrap_or(&self.root)
    }

    /// Dependency sources directory (where fetched deps are checked out):
    /// `build/deps` under [`Config::lock_root`].
    pub fn deps_dir(&self) -> PathBuf {
        self.lock_root().join("build").join("deps")
    }

    /// The vendored dependencies (`cmod vendor`): `vendor` under
    /// [`Config::lock_root`].
    pub fn vendor_dir(&self) -> PathBuf {
        self.lock_root().join("vendor")
    }

    /// Source directory (legacy, prefer `default_src_dirs()` or a build's
    /// `Build::source_dirs`).
    pub fn src_dir(&self) -> PathBuf {
        self.root.join("src")
    }

    /// The `[build]` settings outside a build, with the matching
    /// `[target.*.build]` blocks folded in (see [`Manifest::default_build`]).
    /// A build folds them in its own context instead.
    pub fn default_build(&self) -> Result<Build, CmodError> {
        self.manifest.default_build()
    }

    /// Source directories outside a build: `[build].sources` and those of
    /// the matching `[target.*.build]` blocks, defaulting to `["src"]`.
    pub fn default_src_dirs(&self) -> Result<Vec<PathBuf>, CmodError> {
        Ok(self.default_build()?.source_dirs(&self.root))
    }

    /// Directories to format: the source directories of every context
    /// ([`Manifest::all_contexts_build`]: base and every `[target.*.build]`
    /// block's, matching or not) + tests/ + [format].include_dirs.
    pub fn format_dirs(&self) -> Result<Vec<PathBuf>, CmodError> {
        let mut dirs = self.manifest.all_contexts_build().source_dirs(&self.root);
        let tests_dir = self.root.join("tests");
        if tests_dir.is_dir() && !dirs.contains(&tests_dir) {
            dirs.push(tests_dir);
        }
        if let Some(ref fmt) = self.manifest.format {
            for d in &fmt.include_dirs {
                let p = self.root.join(d);
                if !dirs.contains(&p) {
                    dirs.push(p);
                }
            }
        }
        Ok(dirs)
    }

    /// Exclude patterns for formatting.
    pub fn format_exclude(&self) -> Vec<String> {
        self.manifest
            .format
            .as_ref()
            .map(|f| f.exclude.clone())
            .unwrap_or_default()
    }

    /// Directories to lint: the source directories of every context
    /// ([`Manifest::all_contexts_build`]) + tests/ + [lint].include_dirs.
    pub fn lint_dirs(&self) -> Result<Vec<PathBuf>, CmodError> {
        let mut dirs = self.manifest.all_contexts_build().source_dirs(&self.root);
        let tests_dir = self.root.join("tests");
        if tests_dir.is_dir() && !dirs.contains(&tests_dir) {
            dirs.push(tests_dir);
        }
        if let Some(ref lint) = self.manifest.lint {
            for d in &lint.include_dirs {
                let p = self.root.join(d);
                if !dirs.contains(&p) {
                    dirs.push(p);
                }
            }
        }
        Ok(dirs)
    }

    /// Exclude patterns for linting.
    pub fn lint_exclude(&self) -> Vec<String> {
        self.manifest
            .lint
            .as_ref()
            .map(|l| l.exclude.clone())
            .unwrap_or_default()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup_project() -> TempDir {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test_project"
version = "0.1.0"
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        tmp
    }

    #[test]
    fn test_config_load() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.manifest.package.name, "test_project");
        assert_eq!(config.root, tmp.path());
        assert_eq!(config.lockfile_path, tmp.path().join("cmod.lock"));
        assert_eq!(config.profile, Profile::Debug);
        assert!(!config.locked);
        assert!(!config.offline);
        assert_eq!(config.verbosity, Verbosity::Normal);
    }

    #[test]
    fn test_config_load_not_found() {
        let tmp = TempDir::new().unwrap();
        let result = Config::load(tmp.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_config_load_from_subdirectory() {
        let tmp = setup_project();
        let subdir = tmp.path().join("src").join("deep");
        std::fs::create_dir_all(&subdir).unwrap();

        let config = Config::load(&subdir).unwrap();
        assert_eq!(config.manifest.package.name, "test_project");
        assert_eq!(config.root, tmp.path());
    }

    /// A dependency's package is the one in its directory, never one
    /// above it.
    #[test]
    fn test_config_load_package_reads_only_its_directory() {
        let tmp = setup_project();
        let config = Config::load_package(tmp.path()).unwrap();
        assert_eq!(config.manifest.package.name, "test_project");
        assert_eq!(config.root, tmp.path());

        let subdir = tmp.path().join("sub");
        std::fs::create_dir_all(&subdir).unwrap();
        assert!(matches!(
            Config::load_package(&subdir),
            Err(CmodError::ManifestNotFound { .. })
        ));
        assert!(matches!(
            Config::load_package(&tmp.path().join("missing")),
            Err(CmodError::ManifestNotFound { .. })
        ));
    }

    #[test]
    fn test_build_dir() {
        let tmp = setup_project();
        let mut config = Config::load(tmp.path()).unwrap();

        assert_eq!(config.build_dir(), tmp.path().join("build/debug"));

        config.profile = Profile::Release;
        assert_eq!(config.build_dir(), tmp.path().join("build/release"));
        assert_eq!(
            config.generated_include_dir(),
            crate::manifest::generated_include_dir(tmp.path(), Profile::Release)
        );

        // A coverage build has a directory of its own, and shares the
        // generated headers and the documented report directory.
        config.coverage = true;
        assert_eq!(
            config.build_dir(),
            tmp.path().join("build/release-coverage")
        );
        assert_eq!(
            config.generated_include_dir(),
            crate::manifest::generated_include_dir(tmp.path(), Profile::Release)
        );
        assert_eq!(
            config.coverage_report_dir(None),
            tmp.path().join("build/release/coverage")
        );
        assert_eq!(
            config.coverage_report_dir(Some("core")),
            tmp.path().join("build/release/core/coverage")
        );
        config.coverage = false;

        // A host build (ADR 0006) writes under build/host/, whatever the
        // profile, and so do its generated headers.
        config.host = Some("aarch64-apple-darwin-clang".into());
        let host = tmp.path().join("build/host/aarch64-apple-darwin-clang");
        assert_eq!(config.build_dir(), host);
        config.profile = Profile::Debug;
        assert_eq!(config.build_dir(), host);
        assert_eq!(config.generated_include_dir(), host.join("gen/include"));

        // A fetched package's host build is elsewhere, outside its tree.
        let outside = PathBuf::from("/root/build/host/aarch64-apple-darwin-clang/p-0123456789ab");
        config.host_dir = Some(outside.clone());
        assert_eq!(config.build_dir(), outside);
        assert_eq!(config.generated_include_dir(), outside.join("gen/include"));
    }

    #[test]
    fn test_deps_dir() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.deps_dir(), tmp.path().join("build/deps"));
    }

    #[test]
    fn test_src_dir() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.src_dir(), tmp.path().join("src"));
    }

    #[test]
    fn test_src_dirs_default() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.default_src_dirs().unwrap();
        assert_eq!(dirs, vec![tmp.path().join("src")]);
    }

    #[test]
    fn test_src_dirs_custom() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[build]
sources = ["Jolt/", "extra/"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.default_src_dirs().unwrap();
        assert_eq!(
            dirs,
            vec![tmp.path().join("Jolt/"), tmp.path().join("extra/")]
        );
    }

    #[test]
    fn test_exclude_patterns_default() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert!(config.default_build().unwrap().exclude.is_empty());
    }

    #[test]
    fn test_exclude_patterns_custom() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[build]
exclude = ["*_test.cc", "test/**"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let patterns = config.default_build().unwrap().exclude;
        assert_eq!(patterns, vec!["*_test.cc", "test/**"]);
    }

    #[test]
    fn test_config_custom_cache_dir() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[cache]
local_path = "/custom/cache"
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();

        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.cache_dir(), PathBuf::from("/custom/cache"));
    }

    #[test]
    fn test_format_dirs_default() {
        let tmp = setup_project();
        // Create tests/ dir so it gets included
        std::fs::create_dir_all(tmp.path().join("tests")).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.format_dirs().unwrap();
        assert!(dirs.contains(&tmp.path().join("src")));
        assert!(dirs.contains(&tmp.path().join("tests")));
    }

    #[test]
    fn test_format_dirs_no_tests_dir() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.format_dirs().unwrap();
        assert!(dirs.contains(&tmp.path().join("src")));
        // tests/ doesn't exist, so it shouldn't be included
        assert!(!dirs.contains(&tmp.path().join("tests")));
    }

    #[test]
    fn test_format_dirs_with_include_dirs() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[format]
include_dirs = ["benchmarks"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.format_dirs().unwrap();
        assert!(dirs.contains(&tmp.path().join("src")));
        assert!(dirs.contains(&tmp.path().join("benchmarks")));
    }

    #[test]
    fn test_lint_dirs_default() {
        let tmp = setup_project();
        std::fs::create_dir_all(tmp.path().join("tests")).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.lint_dirs().unwrap();
        assert!(dirs.contains(&tmp.path().join("src")));
        assert!(dirs.contains(&tmp.path().join("tests")));
    }

    #[test]
    fn test_lint_dirs_with_include_dirs() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[lint]
include_dirs = ["examples"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        let dirs = config.lint_dirs().unwrap();
        assert!(dirs.contains(&tmp.path().join("src")));
        assert!(dirs.contains(&tmp.path().join("examples")));
    }

    #[test]
    fn test_format_exclude() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[format]
exclude = ["generated/**", "vendor/**"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.format_exclude(), vec!["generated/**", "vendor/**"]);
    }

    #[test]
    fn test_lint_exclude() {
        let tmp = TempDir::new().unwrap();
        let toml = r#"
[package]
name = "test"
version = "0.1.0"

[lint]
exclude = ["third_party/**"]
"#;
        std::fs::write(tmp.path().join("cmod.toml"), toml).unwrap();
        let config = Config::load(tmp.path()).unwrap();
        assert_eq!(config.lint_exclude(), vec!["third_party/**"]);
    }

    #[test]
    fn test_format_exclude_default_empty() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert!(config.format_exclude().is_empty());
    }

    #[test]
    fn test_lint_exclude_default_empty() {
        let tmp = setup_project();
        let config = Config::load(tmp.path()).unwrap();
        assert!(config.lint_exclude().is_empty());
    }

    /// ADR 0006 section 9: the root's `[security] build_tools` entries are
    /// checked when it is loaded, the error naming the entry; a
    /// dependency's are never read, so a bad one does not break its
    /// consumers.
    #[test]
    fn build_tools_entries_are_checked_for_the_root_only() {
        let tmp = TempDir::new().unwrap();
        let manifest = |entry: &str| {
            format!(
                "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n\
                 [security]\nbuild_tools = [\"{entry}\"]\n"
            )
        };
        for entry in [
            "github.com/org/repo",
            "https://GitHub.com/org/repo.git",
            "git@github.com:org/repo",
            "file:///srv/repos/mkinc",
        ] {
            std::fs::write(tmp.path().join("cmod.toml"), manifest(entry)).unwrap();
            let config = Config::load(tmp.path()).unwrap();
            assert_eq!(config.manifest.security.unwrap().build_tools, [entry]);
        }
        for (entry, why) in [
            ("github.com/*", "is a pattern"),
            ("github.com/org/*", "is a pattern"),
            (
                "https://github.com/org/../evil/x",
                "is not a repository URL",
            ),
            ("ftp://github.com/org/repo", "is not a repository URL"),
            ("", "is empty"),
        ] {
            std::fs::write(tmp.path().join("cmod.toml"), manifest(entry)).unwrap();
            let err = match Config::load(tmp.path()) {
                Ok(_) => panic!("{entry}: loaded"),
                Err(e) => e.to_string(),
            };
            assert!(
                err.contains(&format!("build_tools entry '{entry}' {why}"))
                    && err.contains("cmod.toml"),
                "{entry}: {err}"
            );
            // As a dependency, loaded as a package: not read.
            assert!(Config::load_package(tmp.path()).is_ok(), "{entry}");
        }
    }
}
