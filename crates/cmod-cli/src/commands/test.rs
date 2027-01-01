use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cmod_build::compiler::{make_backend, BackendConfig, CompilerBackend, TestBinary};
use cmod_build::incremental::{CommandState, HeaderState};
use cmod_cache::key::{hash_bytes, hash_file};
use cmod_core::config::Config;
use cmod_core::error::CmodError;
use cmod_core::manifest::Build;
use cmod_core::shell::{Shell, Verbosity};

use super::common::{DepArtifacts, PackageCfg};
use cmod_core::types::{Compiler, Profile};
use cmod_workspace::WorkspaceManager;

// ---------------------------------------------------------------------------
// Test result model
// ---------------------------------------------------------------------------

struct CompiledTest {
    name: String,
    source: PathBuf,
    binary_path: PathBuf,
    /// With `--coverage`, where the test writes its profile
    /// (`LLVM_PROFILE_FILE`).
    profile: Option<PathBuf>,
}

struct TestResult {
    name: String,
    status: TestStatus,
    duration: Duration,
    stdout: String,
    stderr: String,
    source: PathBuf,
}

#[allow(dead_code)]
enum TestStatus {
    Passed,
    Failed { exit_code: Option<i32> },
    TimedOut,
    CompileFailed { reason: String },
    Skipped,
}

struct TestSummary {
    passed: usize,
    failed: usize,
    skipped: usize,
    timed_out: usize,
    total_duration: Duration,
    results: Vec<TestResult>,
}

impl TestSummary {
    fn new() -> Self {
        Self {
            passed: 0,
            failed: 0,
            skipped: 0,
            timed_out: 0,
            total_duration: Duration::ZERO,
            results: Vec::new(),
        }
    }

    fn merge(&mut self, other: TestSummary) {
        self.passed += other.passed;
        self.failed += other.failed;
        self.skipped += other.skipped;
        self.timed_out += other.timed_out;
        self.total_duration += other.total_duration;
        self.results.extend(other.results);
    }

    fn is_success(&self) -> bool {
        self.failed == 0 && self.timed_out == 0
    }

    fn total(&self) -> usize {
        self.passed + self.failed + self.skipped + self.timed_out
    }
}

// ---------------------------------------------------------------------------
// CLI options struct (to avoid too many parameters)
// ---------------------------------------------------------------------------

struct TestOptions {
    release: bool,
    locked: bool,
    offline: bool,
    target: Option<String>,
    no_cache: bool,
    /// `--features` and `--no-default-features`, for the build and for
    /// the context its `[target.*]` blocks are evaluated in.
    features: Vec<String>,
    no_default_features: bool,
    name: Option<String>,
    filter: Option<String>,
    jobs: usize,
    no_fail_fast: bool,
    timeout: u64,
    package: Option<String>,
    coverage: bool,
    sanitize: Vec<String>,
    format: Option<String>,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run `cmod test` — build and run tests.
#[allow(clippy::too_many_arguments)]
pub fn run(
    release: bool,
    locked: bool,
    offline: bool,
    shell: &Shell,
    target: Option<String>,
    no_cache: bool,
    features: &[String],
    no_default_features: bool,
    name: Option<String>,
    filter: Option<String>,
    jobs: usize,
    no_fail_fast: bool,
    timeout: u64,
    package: Option<String>,
    coverage: bool,
    sanitize: Vec<String>,
    format: Option<String>,
) -> Result<(), CmodError> {
    let opts = TestOptions {
        release,
        locked,
        offline,
        target,
        no_cache,
        features: features.to_vec(),
        no_default_features,
        name,
        filter,
        jobs,
        no_fail_fast,
        timeout,
        package,
        coverage,
        sanitize,
        format,
    };

    // Build the project first
    super::build::run(
        opts.release,
        opts.locked,
        opts.offline,
        shell,
        opts.target.clone(),
        0,
        false,
        None,
        false,
        false,
        false,
        &opts.features,
        opts.no_default_features,
        opts.no_cache,
        false,
        vec![],
        None,
        opts.coverage,
    )?;

    let cwd = std::env::current_dir()?;
    let mut config = super::common::load_config(&cwd, shell)?;
    config.profile = if opts.release {
        Profile::Release
    } else {
        Profile::Debug
    };
    config.coverage = opts.coverage;
    if let Some(ref t) = opts.target {
        config.target = Some(t.clone());
    }

    // The context the blocks are evaluated in, as the build above made it
    // (its `--verbose` notes were printed there).
    let root = super::build::root_package(
        &config,
        &opts.features,
        opts.no_default_features,
        &Shell::new(Verbosity::Quiet),
    )?;

    // Workspace support
    if config.manifest.is_workspace() {
        return test_workspace(&config, &root, shell, &opts);
    }

    let built = Built {
        dir: config.build_dir(),
        coverage: config.coverage_report_dir(None),
        deps: (&config, &root),
        members: BTreeSet::new(),
        upstream: DepArtifacts::default(),
        built_packages: None,
    };
    let summary = test_single_project(&config, &root, &built, shell, &opts)?;

    format_results(&summary, shell, &opts);

    if summary.is_success() {
        Ok(())
    } else {
        Err(CmodError::TestsFailed {
            count: summary.failed + summary.timed_out,
        })
    }
}

// ---------------------------------------------------------------------------
// Single-project testing
// ---------------------------------------------------------------------------

/// Where a package's tests find what `cmod build` made.
struct Built<'a> {
    /// Its build directory: `build/<profile>` (`build/<profile>-coverage`
    /// with `--coverage`, #303), or for a workspace member the directory
    /// `<member>` in the workspace root's (#247).
    dir: PathBuf,
    /// Where `--coverage` puts its profiles
    /// ([`Config::coverage_report_dir`]).
    coverage: PathBuf,
    /// The package whose lockfile, `vendor/` and `build/deps/` hold the git
    /// dependencies, with its context: the workspace root, for a member.
    deps: (&'a Config, &'a PackageCfg),
    /// For a workspace member, the directories of the workspace's members
    /// (see [`super::common::collect_path_dep_artifacts`])...
    members: BTreeSet<PathBuf>,
    /// ...and the BMIs and objects of those it depends on, from the
    /// workspace's build directory ([`upstream_members`]).
    upstream: DepArtifacts,
    /// For a workspace member, the git packages the workspace's build made
    /// for any member: its tests' dev-dependencies are not built again
    /// (and so not rebuilt in a sibling's place, with other features).
    /// Otherwise those of `deps`.
    built_packages: Option<BTreeSet<String>>,
}

fn test_single_project(
    config: &Config,
    pkg: &PackageCfg,
    built: &Built<'_>,
    shell: &Shell,
    opts: &TestOptions,
) -> Result<TestSummary, CmodError> {
    shell.status("Testing", "running tests...");

    // Run pre-test hook
    super::build::run_hook(
        config,
        "pre-test",
        config
            .manifest
            .hooks
            .as_ref()
            .and_then(|h| h.pre_test.as_deref()),
        shell,
    )?;

    // Discover and filter test files
    let test_sources = discover_and_filter_tests(config, opts)?;

    if test_sources.is_empty() {
        shell.warn("No tests found, skipping");
        return Ok(TestSummary::new());
    }

    // Compile all tests. Compile failures count as failed tests, so a run
    // where some or all tests did not build cannot report success.
    let (mut compiled, compile_failures) =
        compile_tests(config, pkg, built, &test_sources, shell, opts)?;

    // With --coverage, each test writes its profiles into a directory of
    // their own, emptied first, so no test overwrites another's and no
    // earlier run's are merged (#260). `%p` keeps the profiles of tests
    // that start themselves apart.
    let profiles = built.coverage.join("profiles");
    if opts.coverage {
        let _ = std::fs::remove_dir_all(&profiles);
        let _ = std::fs::remove_file(built.coverage.join("merged.profdata"));
        std::fs::create_dir_all(&profiles)?;
        for test in &mut compiled {
            // The whole name, less `.exe`: `test_check.v2` keeps its `.v2`.
            let binary = test
                .binary_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let binary = binary
                .strip_suffix(std::env::consts::EXE_SUFFIX)
                .filter(|_| !std::env::consts::EXE_SUFFIX.is_empty())
                .map(str::to_string)
                .unwrap_or(binary);
            test.profile = Some(profiles.join(format!("{binary}-%p.profraw")));
        }
    }

    let mut summary = TestSummary::new();
    for failure in compile_failures {
        update_summary(&mut summary, failure);
    }

    if compiled.is_empty() {
        shell.warn("no tests compiled successfully");
        return Ok(summary);
    }

    // Execute tests (parallel or sequential)
    summary.merge(execute_tests(&compiled, opts, config, shell)?);

    // Run post-test hook
    super::build::run_hook(
        config,
        "post-test",
        config
            .manifest
            .hooks
            .as_ref()
            .and_then(|h| h.post_test.as_deref()),
        shell,
    )?;

    // Coverage report (after all tests)
    if opts.coverage {
        generate_coverage_report(config, &built.coverage, &profiles, &compiled, shell);
    }

    Ok(summary)
}

// ---------------------------------------------------------------------------
// Test discovery and filtering
// ---------------------------------------------------------------------------

fn discover_and_filter_tests(
    config: &Config,
    opts: &TestOptions,
) -> Result<Vec<PathBuf>, CmodError> {
    let (test_patterns, exclude_patterns) = match config.manifest.test.as_ref() {
        Some(test_cfg) => (
            test_cfg.test_patterns.clone(),
            test_cfg.exclude_patterns.clone(),
        ),
        None => (vec![], vec![]),
    };

    let test_dir = config.root.join("tests");
    if !test_dir.exists() {
        return Ok(vec![]);
    }

    let test_sources = cmod_build::runner::discover_sources(&test_dir)?;
    if test_sources.is_empty() {
        return Ok(vec![]);
    }

    let filtered: Vec<_> = test_sources
        .into_iter()
        .filter(|src| matches_test_patterns(src, &config.root, &test_patterns, &exclude_patterns))
        .filter(|src| matches_cli_filter(src, &opts.name, &opts.filter))
        .collect();

    Ok(filtered)
}

/// Check if a test source matches the configured patterns using glob.
/// Patterns containing glob metacharacters (`*`, `?`, `[`) are treated as globs.
/// Plain strings without metacharacters are treated as substring matches.
/// Globs are matched against the filename, the project-root-relative path
/// (so manifest patterns like `tests/**/*.cpp` work), and the absolute path.
fn matches_test_patterns(
    source: &Path,
    root: &Path,
    test_patterns: &[String],
    exclude_patterns: &[String],
) -> bool {
    let source_str = source.to_string_lossy();
    let relative = source.strip_prefix(root).unwrap_or(source);
    let relative_str = relative.to_string_lossy();
    let filename = source.file_name().and_then(|s| s.to_str()).unwrap_or("");

    // Check exclude patterns first
    for pattern in exclude_patterns {
        if pattern_matches(pattern, filename, &relative_str, &source_str) {
            return false;
        }
    }

    // If no include patterns, match everything
    if test_patterns.is_empty() {
        return true;
    }

    // Must match at least one include pattern
    test_patterns
        .iter()
        .any(|pattern| pattern_matches(pattern, filename, &relative_str, &source_str))
}

/// Match a pattern against a filename/path. Uses glob if the pattern contains
/// metacharacters (`*`, `?`, `[`), otherwise uses substring matching.
fn pattern_matches(pattern: &str, filename: &str, relative_str: &str, source_str: &str) -> bool {
    if is_glob_pattern(pattern) {
        if let Ok(glob_pat) = glob::Pattern::new(pattern) {
            return glob_pat.matches(filename)
                || glob_pat.matches(relative_str)
                || glob_pat.matches(source_str);
        }
    }
    // Substring fallback
    filename.contains(pattern) || source_str.contains(pattern)
}

fn is_glob_pattern(s: &str) -> bool {
    s.contains('*') || s.contains('?') || s.contains('[')
}

/// Apply CLI name/filter arguments as an additional filter layer.
fn matches_cli_filter(source: &Path, name: &Option<String>, filter: &Option<String>) -> bool {
    let filename = source.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("");

    // Positional name: substring match on stem
    if let Some(ref n) = name {
        if !stem.contains(n.as_str()) {
            return false;
        }
    }

    // --filter: glob if metacharacters present, else substring
    if let Some(ref f) = filter {
        if is_glob_pattern(f) {
            if let Ok(glob_pat) = glob::Pattern::new(f) {
                if !glob_pat.matches(filename) && !glob_pat.matches(stem) {
                    return false;
                }
            } else if !filename.contains(f.as_str()) && !stem.contains(f.as_str()) {
                return false;
            }
        } else if !filename.contains(f.as_str()) && !stem.contains(f.as_str()) {
            return false;
        }
    }

    true
}

// ---------------------------------------------------------------------------
// Test compilation
// ---------------------------------------------------------------------------

fn compile_tests(
    config: &Config,
    pkg: &PackageCfg,
    built: &Built<'_>,
    test_sources: &[PathBuf],
    shell: &Shell,
    opts: &TestOptions,
) -> Result<(Vec<CompiledTest>, Vec<TestResult>), CmodError> {
    let build_dir = built.dir.clone();
    let pcm_dir = build_dir.join("pcm");
    let obj_dir = build_dir.join("obj");

    let backend = test_backend(config)?;

    // The flags the build instrumented the package with
    let coverage_flags: Vec<String> = if opts.coverage {
        super::build::coverage_flags(&backend.kind())?
    } else {
        vec![]
    };

    // Collect BMIs and object files from the build
    let mut bmis = collect_bmis(config, &pkg.build, &pcm_dir, backend.bmi_extension());
    let mut obj_files = collect_obj_files(config, &pkg.build, &obj_dir);

    // The standard library module, when a test imports it or the build
    // compiled it (ADR 0009): its BMIs, and its objects, linked once
    let test_imports: Vec<String> = test_sources
        .iter()
        .filter_map(|t| std::fs::read_to_string(t).ok())
        .flat_map(|text| super::std_module::std_imports(&text))
        .collect();
    let (std_cfg, std_compiler, _) = super::build::setup_compiler(config, &pkg.build, &[]);
    pkg.std.ensure(
        &config.manifest.package.name,
        &test_imports,
        &std_cfg,
        &std_compiler,
        shell,
    )?;
    if let Some(std) = pkg
        .std
        .current()
        .or_else(|| pkg.std.persisted(&std_cfg, &std_compiler))
    {
        bmis.extend(std.bmis);
        obj_files.extend(std.objs);
    }

    // Collect dependency artifacts (PCMs, objects, include dirs), after
    // the package's own generated headers, which the build just wrote
    let mut dep_include_flags: Vec<String> =
        super::common::generated_include(&config.root, &config.manifest, config.profile)
            .map(|gen| format!("-I{}", gen.display()))
            .into_iter()
            .collect();

    // The package's system libraries and frameworks, then its
    // dependencies' (ADR 0007)
    let mut link = super::common::link_libs(&pkg.build);
    // And its public defines and flags, then theirs (ADR 0008)
    let mut public = super::common::public_flags(config, &pkg.build);

    // Path dependencies
    let path_dep_artifacts = super::common::collect_path_dep_artifacts(
        config,
        pkg,
        backend.bmi_extension(),
        &built.members,
    )?;
    link.merge(&path_dep_artifacts.link);
    super::common::add_flags(&mut public, &path_dep_artifacts.compile_flags);
    for (mod_name, pcm_path) in &path_dep_artifacts.pcms {
        bmis.push((mod_name.clone(), pcm_path.clone()));
    }
    for obj in &path_dep_artifacts.objs {
        obj_files.push(obj.clone());
    }
    for inc_dir in &path_dep_artifacts.include_dirs {
        dep_include_flags.push(format!("-I{}", inc_dir.display()));
    }

    // The workspace members it depends on, as the workspace build made them
    for (mod_name, pcm_path) in &built.upstream.pcms {
        bmis.push((mod_name.clone(), pcm_path.clone()));
    }
    for obj in &built.upstream.objs {
        if !obj_files.contains(obj) {
            obj_files.push(obj.clone());
        }
    }

    // Git dependencies (from lockfile)
    let (deps_config, deps_pkg) = built.deps;
    let mut prebuilt = super::build::Prebuilt {
        artifacts: super::common::DepArtifacts::default(),
        names: Default::default(),
    };
    if let Some(lockfile) =
        cmod_core::lockfile::Lockfile::load_existing(&deps_config.lockfile_path)?
    {
        let dep_artifacts = super::common::collect_dep_artifacts(
            deps_config,
            deps_pkg,
            &lockfile,
            backend.bmi_extension(),
        )?;
        prebuilt.names = match &built.built_packages {
            Some(names) => names.clone(),
            None => deps_pkg
                .packages
                .packages(&lockfile)
                .into_iter()
                .map(|p| p.name.clone())
                .collect(),
        };
        prebuilt.artifacts = dep_artifacts.clone();
        link.merge(&dep_artifacts.link);
        super::common::add_flags(&mut public, &dep_artifacts.compile_flags);

        for (mod_name, pcm_path) in &dep_artifacts.pcms {
            bmis.push((mod_name.clone(), pcm_path.clone()));
        }

        for obj in &dep_artifacts.objs {
            obj_files.push(obj.clone());
        }

        for inc_dir in &dep_artifacts.include_dirs {
            dep_include_flags.push(format!("-I{}", inc_dir.display()));
        }
    }

    // Its `[dev-dependencies]`, built for its tests only (#256)
    let dev = super::build::build_dev_dependencies(
        config,
        &prebuilt,
        &opts.features,
        opts.no_default_features,
        opts.locked,
        opts.offline,
        opts.no_cache,
        shell,
    )?;
    link.merge(&dev.link);
    super::common::add_flags(&mut public, &dev.compile_flags);
    for (mod_name, pcm_path) in &dev.pcms {
        if !bmis.iter().any(|(name, _)| name == mod_name) {
            bmis.push((mod_name.clone(), pcm_path.clone()));
        }
    }
    for obj in &dev.objs {
        if !obj_files.contains(obj) {
            obj_files.push(obj.clone());
        }
    }
    for inc_dir in &dev.include_dirs {
        let flag = format!("-I{}", inc_dir.display());
        if !dep_include_flags.contains(&flag) {
            dep_include_flags.push(flag);
        }
    }

    // Framework flags
    let framework = config
        .manifest
        .test
        .as_ref()
        .and_then(|t| t.framework.clone());
    let framework_flags = build_framework_flags(&framework, config, &dep_include_flags);

    // Extra test flags from manifest
    let extra_flags: Vec<String> = config
        .manifest
        .test
        .as_ref()
        .map(|t| t.extra_flags.clone())
        .unwrap_or_default();

    // Sanitizer flags
    let sanitizer_flags = build_sanitizer_flags(&opts.sanitize);

    let flags: Vec<String> = dep_include_flags
        .into_iter()
        .chain(public)
        .chain(framework_flags)
        .chain(extra_flags)
        .chain(sanitizer_flags)
        .chain(coverage_flags)
        .collect();

    // Build every command first, then compile the tests whose inputs
    // changed since their binary was built, `jobs` at a time.
    let state_path = build_dir.join(TEST_STATE_FILE);
    let mut state = CommandState::load(&state_path);
    let compiler_version = backend.version();
    let mut jobs = Vec::new();
    let names = test_names(&config.root, test_sources);
    let target = super::build::build_triple(config);
    // Every test names the same BMIs and objects: hash each once
    let mut hashes = FileHashes::default();
    for (test_source, (test_name, binary_name)) in test_sources.iter().zip(names) {
        let test_binary = build_dir.join(cmod_build::plan::binary_file_name(&binary_name, &target));
        let test = TestBinary {
            source: test_source,
            output: &test_binary,
            bmis: &bmis,
            flags: &flags,
            objects: &obj_files,
            libs: &link,
        };
        let cmd = backend.test_binary_command(&test)?;
        let key = test_binary_key(&cmd, &compiler_version, &test, &mut hashes);
        let fresh = key
            .as_ref()
            .is_some_and(|key| state.is_fresh(&test_binary, key));
        jobs.push(TestCompile {
            name: test_name,
            source: test_source.clone(),
            binary: test_binary,
            cmd: std::sync::Mutex::new(cmd),
            key,
            fresh,
        });
    }

    let pending: Vec<usize> = (0..jobs.len()).filter(|&i| !jobs[i].fresh).collect();
    let workers = if opts.jobs == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        opts.jobs
    }
    .clamp(1, pending.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    // By position: two tests in different directories can share a name.
    let outcomes: Vec<std::sync::Mutex<Option<CompileOutcome>>> =
        jobs.iter().map(|_| Default::default()).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(&i) = pending.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let job = &jobs[i];
                    shell.verbose("Compiling", format!("test: {}", job.name));
                    let started = epoch_millis();
                    let start = Instant::now();
                    let output = job.cmd.lock().unwrap_or_else(|e| e.into_inner()).output();
                    let outcome = CompileOutcome {
                        output,
                        started,
                        duration: start.elapsed(),
                    };
                    *outcomes[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
                }
            });
        }
    });
    let mut compiled = Vec::new();
    let mut compile_failures = Vec::new();
    for (job, outcome) in jobs.into_iter().zip(outcomes) {
        let test = CompiledTest {
            name: job.name.clone(),
            source: job.source.clone(),
            binary_path: job.binary.clone(),
            profile: None,
        };
        if job.fresh {
            shell.verbose("Fresh", format!("test: {}", job.name));
            compiled.push(test);
            continue;
        }
        let Some(outcome) = outcome.into_inner().unwrap_or_else(|e| e.into_inner()) else {
            continue;
        };
        let output = outcome.output.map_err(|e| CmodError::TestFailed {
            reason: format!("failed to compile test '{}': {}", job.name, e),
        })?;

        if output.status.success() {
            let headers = test_headers(backend.as_ref(), &job, outcome.started);
            if let Some(key) = job.key {
                state.record(&job.binary, key, headers, Vec::new());
            }
            compiled.push(test);
        } else {
            state.record(&job.binary, String::new(), None, Vec::new());
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            shell.error(format!("compilation failed: {}", job.name));
            if !stderr.is_empty() {
                shell.error(&stderr);
            }
            compile_failures.push(TestResult {
                name: job.name,
                status: TestStatus::CompileFailed {
                    reason: "compilation failed".to_string(),
                },
                duration: outcome.duration,
                stdout: String::new(),
                stderr,
                source: job.source,
            });
        }
    }
    if let Err(e) = state.save(&state_path) {
        shell.warn(format!("failed to save {}: {}", state_path.display(), e));
    }

    if !compile_failures.is_empty() {
        shell.warn(format!(
            "{} test(s) failed to compile: {}",
            compile_failures.len(),
            compile_failures
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    Ok((compiled, compile_failures))
}

/// Records which test binaries are up to date, in the build directory.
const TEST_STATE_FILE: &str = ".cmod-test-state.json";

/// One test binary to build.
struct TestCompile {
    name: String,
    source: PathBuf,
    binary: PathBuf,
    cmd: std::sync::Mutex<std::process::Command>,
    /// `None` when an input could not be read: the binary is always built.
    key: Option<String>,
    /// Built from the same inputs already: skip the compile.
    fresh: bool,
}

struct CompileOutcome {
    output: std::io::Result<std::process::Output>,
    /// When the compile started, in epoch milliseconds.
    started: u64,
    duration: Duration,
}

/// Each test's name and binary file name. A test is named after its file
/// stem, and built as `test_<stem>`. Tests whose stems clash (`a/foo.cpp`
/// and `b/foo.cpp`) are named by their path relative to `root` instead, and
/// their binaries get a hash of that path, so no two tests share a binary.
/// Tests whose paths differ only by extension (`check.cpp` and `check.cc`)
/// keep the extension in their name and hash (#261).
fn test_names(root: &Path, test_sources: &[PathBuf]) -> Vec<(String, String)> {
    let stem = |source: &Path| {
        source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("test")
            .to_string()
    };
    let relative = |source: &Path, extension: bool| {
        let path = source.strip_prefix(root).unwrap_or(source);
        let path = if extension {
            path.to_path_buf()
        } else {
            path.with_extension("")
        };
        path.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    };
    let mut stem_counts: HashMap<String, usize> = HashMap::new();
    let mut path_counts: HashMap<String, usize> = HashMap::new();
    for source in test_sources {
        *stem_counts.entry(stem(source)).or_default() += 1;
        *path_counts.entry(relative(source, false)).or_default() += 1;
    }
    test_sources
        .iter()
        .map(|source| {
            let stem = stem(source);
            if stem_counts[&stem] == 1 {
                return (stem.clone(), format!("test_{}", stem));
            }
            let mut name = relative(source, false);
            if path_counts[&name] > 1 {
                name = relative(source, true);
            }
            let hash = hash_bytes(name.as_bytes());
            (name, format!("test_{}-{}", stem, &hash[..8]))
        })
        .collect()
}

/// The content hashes of files, each read once: every test binary of a
/// package names the same BMIs and objects, which for a library of many
/// modules are hundreds of megabytes.
#[derive(Default)]
struct FileHashes(HashMap<PathBuf, Option<String>>);

impl FileHashes {
    fn get(&mut self, file: &Path) -> Option<String> {
        self.0
            .entry(file.to_path_buf())
            .or_insert_with(|| hash_file(file).ok())
            .clone()
    }
}

/// What a test binary is built from: the command line, the compiler's
/// version, and the content of the source, BMIs and objects it names.
/// Headers are checked separately (see [`CommandState::is_fresh`]). `None`
/// when one of the files cannot be read.
fn test_binary_key(
    cmd: &std::process::Command,
    compiler_version: &str,
    test: &TestBinary<'_>,
    hashes: &mut FileHashes,
) -> Option<String> {
    let mut inputs = cmd.get_program().to_string_lossy().into_owned();
    for arg in cmd.get_args() {
        inputs.push('\0');
        inputs.push_str(&arg.to_string_lossy());
    }
    inputs.push('\0');
    inputs.push_str(compiler_version);
    let files = std::iter::once(test.source)
        .chain(test.bmis.iter().map(|(_, path)| path.as_path()))
        .chain(test.objects.iter().map(PathBuf::as_path));
    for file in files {
        inputs.push('\0');
        inputs.push_str(&hashes.get(file)?);
    }
    Some(hash_bytes(inputs.as_bytes()))
}

/// The headers a successful test compile read, from its dependency file.
/// `None` (unknown, so the test is compiled again next time) when there is
/// none, or when a header changed after the compile started: the compiler
/// may have read the old content.
fn test_headers(
    backend: &dyn CompilerBackend,
    job: &TestCompile,
    started: u64,
) -> Option<Vec<HeaderState>> {
    backend
        .included_headers(&job.source, &job.binary)?
        .iter()
        .map(|path| HeaderState::observe(path).filter(|h| h.mtime.is_some_and(|m| m < started)))
        .collect()
}

fn epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The compiler backend that builds test binaries: `[toolchain] compiler`,
/// the C++ standard, the standard library, the sysroot, the profile and the
/// target triple, as the package is built with. Nothing from `[build]`
/// reaches test compiles, as before tests went through the backend.
fn test_backend(config: &Config) -> Result<Box<dyn CompilerBackend>, CmodError> {
    let toolchain = config.manifest.toolchain.as_ref();
    let compiler = toolchain
        .and_then(|tc| tc.compiler.clone())
        .unwrap_or(Compiler::Clang);
    let backend_cfg = BackendConfig {
        cxx_standard: toolchain
            .and_then(|tc| tc.cxx_standard.clone())
            .unwrap_or_else(|| "20".to_string()),
        profile: config.profile,
        target: Some(super::build::build_triple(config)),
        stdlib: toolchain.and_then(|tc| tc.stdlib.clone()),
        sysroot: toolchain.and_then(|tc| tc.sysroot.clone()),
        ..Default::default()
    };
    make_backend(compiler, &backend_cfg)
}

/// BMIs the build left in `pcm_dir` (files ending in `.<bmi_ext>`), as
/// `(module name, path)`.
fn collect_bmis(
    config: &Config,
    build: &Build,
    pcm_dir: &Path,
    bmi_ext: &str,
) -> Vec<(String, PathBuf)> {
    let mut bmis = Vec::new();
    if !pcm_dir.exists() {
        return bmis;
    }

    let mut name_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let Ok(sources) = cmod_build::runner::discover_build_sources(&config.root, build) {
        for source in &sources {
            if let Ok(Some(mod_name)) = cmod_build::runner::extract_module_name(source) {
                let sanitized = cmod_build::plan::sanitize_name(&mod_name);
                name_map.insert(sanitized, mod_name);
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(pcm_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some(bmi_ext) {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let module_name = name_map
                        .get(stem)
                        .cloned()
                        .unwrap_or_else(|| stem.to_string());
                    bmis.push((module_name, path));
                }
            }
        }
    }

    // Sorted: the order reaches the test command line, and its key.
    bmis.sort();
    bmis
}

fn collect_obj_files(config: &Config, build: &Build, obj_dir: &Path) -> Vec<PathBuf> {
    let mut obj_files = Vec::new();
    if !obj_dir.exists() {
        return obj_files;
    }

    // Identify main object stems to skip
    let mut main_obj_stems: std::collections::HashSet<String> = std::collections::HashSet::new();
    main_obj_stems.insert("main".to_string());

    if let Ok(sources) = cmod_build::runner::discover_build_sources(&config.root, build) {
        for source in &sources {
            let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if stem == "main" {
                let sanitized = cmod_build::plan::source_stem(source);
                main_obj_stems.insert(sanitized);
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(obj_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("o") {
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if main_obj_stems.contains(stem) {
                    continue;
                }
                obj_files.push(path);
            }
        }
    }

    obj_files.sort();
    obj_files
}

// ---------------------------------------------------------------------------
// Framework support
// ---------------------------------------------------------------------------

/// The flags a `[test] framework` hint adds. `dep_include_flags` are the
/// `-I` flags of the packages the tests use: a GoogleTest among them is a
/// package cmod builds and links, so the hint adds nothing for it.
fn build_framework_flags(
    framework: &Option<String>,
    config: &Config,
    dep_include_flags: &[String],
) -> Vec<String> {
    let mut flags = Vec::new();
    let fw = match framework {
        Some(f) => f.to_lowercase(),
        None => return flags,
    };

    let deps_dir = config.deps_dir();

    match fw.as_str() {
        "catch2" => {
            // Look for Catch2 in dev-dependencies checkout
            if let Some(catch2_path) = find_framework_dir(&deps_dir, "catch2") {
                // Catch2 v3
                let v3_include = catch2_path.join("src");
                if v3_include.exists() {
                    flags.push(format!("-isystem{}", v3_include.display()));
                }
                // Catch2 v2 fallback
                let v2_include = catch2_path.join("single_include");
                if v2_include.exists() {
                    flags.push(format!("-isystem{}", v2_include.display()));
                }
            }
        }
        "gtest" | "googletest" => {
            // A GoogleTest among the tests' packages (the cmod-ecosystem
            // port, checked out or vendored) brings its own headers and
            // library; `-lgtest` would name a system GoogleTest the link
            // may not find (#265)
            let built = dep_include_flags.iter().any(|flag| {
                flag.strip_prefix("-I").is_some_and(|dir| {
                    Path::new(dir).components().any(|c| {
                        c.as_os_str()
                            .to_string_lossy()
                            .to_lowercase()
                            .contains("googletest")
                    })
                })
            });
            if built {
                return flags;
            }
            if let Some(gtest_path) = find_framework_dir(&deps_dir, "googletest") {
                let include = gtest_path.join("googletest").join("include");
                if include.exists() {
                    flags.push(format!("-isystem{}", include.display()));
                }
                flags.extend([
                    "-lgtest".to_string(),
                    "-lgtest_main".to_string(),
                    "-lpthread".to_string(),
                ]);
            }
        }
        _ => {} // "custom" or unknown — only extra_flags from manifest
    }

    flags
}

fn find_framework_dir(deps_dir: &Path, name: &str) -> Option<PathBuf> {
    if !deps_dir.exists() {
        return None;
    }
    let name_lower = name.to_lowercase();
    if let Ok(entries) = std::fs::read_dir(deps_dir) {
        for entry in entries.flatten() {
            let entry_name = entry.file_name().to_string_lossy().to_lowercase();
            if entry_name.contains(&name_lower) && entry.path().is_dir() {
                return Some(entry.path());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Sanitizer support
// ---------------------------------------------------------------------------

fn build_sanitizer_flags(sanitizers: &[String]) -> Vec<String> {
    let mut flags = Vec::new();
    for san in sanitizers {
        match san.as_str() {
            "address" | "undefined" | "thread" | "memory" => {
                flags.push(format!("-fsanitize={}", san));
            }
            other => {
                // Pass through unknown sanitizer names
                flags.push(format!("-fsanitize={}", other));
            }
        }
    }
    flags
}

fn sanitizer_env_vars(sanitizers: &[String]) -> Vec<(String, String)> {
    let mut env_vars = Vec::new();
    for san in sanitizers {
        match san.as_str() {
            "address" => {
                env_vars.push((
                    "ASAN_OPTIONS".to_string(),
                    "detect_leaks=1:print_stacktrace=1".to_string(),
                ));
            }
            "undefined" => {
                env_vars.push((
                    "UBSAN_OPTIONS".to_string(),
                    "print_stacktrace=1:halt_on_error=1".to_string(),
                ));
            }
            "thread" => {
                env_vars.push((
                    "TSAN_OPTIONS".to_string(),
                    "second_deadlock_stack=1".to_string(),
                ));
            }
            "memory" => {
                env_vars.push(("MSAN_OPTIONS".to_string(), "print_stacktrace=1".to_string()));
            }
            _ => {}
        }
    }
    env_vars
}

// ---------------------------------------------------------------------------
// Test execution (parallel)
// ---------------------------------------------------------------------------

fn execute_tests(
    tests: &[CompiledTest],
    opts: &TestOptions,
    config: &Config,
    shell: &Shell,
) -> Result<TestSummary, CmodError> {
    let timeout_secs = if opts.timeout > 0 {
        opts.timeout
    } else {
        config
            .manifest
            .test
            .as_ref()
            .and_then(|t| t.timeout)
            .unwrap_or(0)
    };

    let custom_runner = test_runner(config)?;

    let san_env = sanitizer_env_vars(&opts.sanitize);

    let effective_jobs = if opts.jobs == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        opts.jobs
    };

    // Sequential path for jobs == 1 or single test
    if effective_jobs == 1 || tests.len() == 1 {
        return Ok(execute_tests_sequential(
            tests,
            timeout_secs,
            opts.no_fail_fast,
            &custom_runner,
            &san_env,
            shell,
        ));
    }

    Ok(execute_tests_parallel(
        tests,
        effective_jobs,
        timeout_secs,
        opts.no_fail_fast,
        &custom_runner,
        &san_env,
        shell,
    ))
}

/// `[test] runner`'s program and arguments, empty to run each test
/// directly (#252). A string with spaces that names a file, or a program on
/// `PATH`, stays one program, as it was before arrays were accepted.
fn test_runner(config: &Config) -> Result<Vec<String>, CmodError> {
    let Some(runner) = config
        .manifest
        .test
        .as_ref()
        .and_then(|t| t.runner.as_ref())
    else {
        return Ok(Vec::new());
    };
    let words = runner.words(|program| {
        Path::new(program).is_file()
            || (cfg!(windows) && Path::new(&format!("{program}.exe")).is_file())
            || std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|dir| {
                    dir.join(program).is_file()
                        || (cfg!(windows) && dir.join(format!("{program}.exe")).is_file())
                })
            })
    });
    words.map_err(|reason| CmodError::InvalidManifest { reason })
}

fn execute_tests_sequential(
    tests: &[CompiledTest],
    timeout_secs: u64,
    no_fail_fast: bool,
    custom_runner: &[String],
    san_env: &[(String, String)],
    shell: &Shell,
) -> TestSummary {
    let mut summary = TestSummary::new();
    let start = Instant::now();

    for test in tests {
        let result = execute_single_test(test, timeout_secs, custom_runner, san_env);
        print_test_result_line(&result, shell);
        update_summary(&mut summary, result);

        if !no_fail_fast && !summary.is_success() {
            break;
        }
    }

    summary.total_duration = start.elapsed();
    summary
}

fn execute_tests_parallel(
    tests: &[CompiledTest],
    jobs: usize,
    timeout_secs: u64,
    no_fail_fast: bool,
    custom_runner: &[String],
    san_env: &[(String, String)],
    shell: &Shell,
) -> TestSummary {
    let num_workers = jobs.min(tests.len());
    let (sender, receiver) = crossbeam_channel::bounded::<usize>(tests.len());
    let failed_flag = AtomicBool::new(false);
    let start = Instant::now();

    // Enqueue all test indices
    for i in 0..tests.len() {
        let _ = sender.send(i);
    }
    drop(sender);

    let results: std::sync::Mutex<Vec<TestResult>> =
        std::sync::Mutex::new(Vec::with_capacity(tests.len()));

    std::thread::scope(|scope| {
        for _ in 0..num_workers {
            let receiver = &receiver;
            let failed_flag = &failed_flag;
            let results = &results;

            scope.spawn(move || {
                while let Ok(idx) = receiver.recv() {
                    if !no_fail_fast && failed_flag.load(Ordering::Relaxed) {
                        break;
                    }

                    let result =
                        execute_single_test(&tests[idx], timeout_secs, custom_runner, san_env);

                    match result.status {
                        TestStatus::Failed { .. } | TestStatus::TimedOut => {
                            failed_flag.store(true, Ordering::Relaxed);
                        }
                        _ => {}
                    }

                    results.lock().unwrap().push(result);
                }
            });
        }
    });

    let collected = results.into_inner().unwrap();
    let mut summary = TestSummary::new();
    for result in collected {
        print_test_result_line(&result, shell);
        update_summary(&mut summary, result);
    }
    summary.total_duration = start.elapsed();
    summary
}

fn execute_single_test(
    test: &CompiledTest,
    timeout_secs: u64,
    runner: &[String],
    san_env: &[(String, String)],
) -> TestResult {
    let start = Instant::now();

    let mut cmd = match runner.split_first() {
        Some((program, args)) => {
            let mut c = std::process::Command::new(program);
            c.args(args).arg(&test.binary_path);
            c
        }
        None => std::process::Command::new(&test.binary_path),
    };

    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // Set sanitizer environment variables
    for (key, value) in san_env {
        cmd.env(key, value);
    }
    if let Some(profile) = &test.profile {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return TestResult {
                name: test.name.clone(),
                status: TestStatus::CompileFailed {
                    reason: format!("failed to execute: {}", e),
                },
                duration: start.elapsed(),
                stdout: String::new(),
                stderr: e.to_string(),
                source: test.source.clone(),
            };
        }
    };

    // Both pipes are read while the test runs: a test that writes more
    // than a pipe holds would otherwise wait for a reader until its
    // timeout
    let stdout = read_pipe(child.stdout.take());
    let stderr = read_pipe(child.stderr.take());

    let waited = if timeout_secs > 0 {
        use wait_timeout::ChildExt;
        child.wait_timeout(Duration::from_secs(timeout_secs))
    } else {
        child.wait().map(Some)
    };
    let (status, stdout, stderr) = match waited {
        Ok(Some(status)) => {
            let test_status = if status.success() {
                TestStatus::Passed
            } else {
                TestStatus::Failed {
                    exit_code: status.code(),
                }
            };
            // A process the test left running may hold its pipes open;
            // what was written by then is kept, and the rest is not waited
            // for
            let deadline = Instant::now() + Duration::from_secs(5);
            (test_status, stdout.take(deadline), stderr.take(deadline))
        }
        Ok(None) => {
            // Timed out: the test and every process it started, so a
            // runner that does not `exec` the test leaves nothing running
            // (#259). What they wrote is kept, unless a process that
            // escaped still holds a pipe.
            kill_tree(&mut child);
            let _ = child.wait();
            let deadline = Instant::now() + Duration::from_secs(1);
            (
                TestStatus::TimedOut,
                stdout.take(deadline),
                stderr.take(deadline),
            )
        }
        Err(e) => (
            TestStatus::Failed { exit_code: None },
            String::new(),
            e.to_string(),
        ),
    };
    TestResult {
        name: test.name.clone(),
        status,
        duration: start.elapsed(),
        stdout,
        stderr,
        source: test.source.clone(),
    }
}

/// What a test writes to a pipe, read on a thread of its own as it comes.
struct PipeReader {
    read: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    done: std::sync::mpsc::Receiver<()>,
}

impl PipeReader {
    /// What was read, once the pipe closes or `deadline` has passed.
    fn take(self, deadline: Instant) -> String {
        let _ = self
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let bytes = std::mem::take(&mut *self.read.lock().unwrap());
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

fn read_pipe(pipe: Option<impl std::io::Read + Send + 'static>) -> PipeReader {
    let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (sender, done) = std::sync::mpsc::channel();
    let buffer = std::sync::Arc::clone(&read);
    std::thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buffer.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        }
        let _ = sender.send(());
    });
    PipeReader { read, done }
}

/// Kills `child` and every process it started. The tree is stopped first,
/// until no new process appears in it, and then killed, so none is left
/// that forked in between.
#[cfg(unix)]
fn kill_tree(child: &mut std::process::Child) {
    let signal = |name: &str, pids: &[u32]| {
        let _ = std::process::Command::new("kill")
            .arg(format!("-{name}"))
            .args(pids.iter().map(u32::to_string))
            .stderr(std::process::Stdio::null())
            .status();
    };
    let mut tree = vec![child.id()];
    for _ in 0..5 {
        signal("STOP", &tree);
        let found = process_tree(child.id());
        if found.iter().all(|pid| tree.contains(pid)) {
            break;
        }
        for pid in found {
            if !tree.contains(&pid) {
                tree.push(pid);
            }
        }
    }
    signal("KILL", &tree);
    let _ = child.kill();
}

/// On Windows, `taskkill /T` ends the process and the ones it started.
#[cfg(windows)]
fn kill_tree(child: &mut std::process::Child) {
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = child.kill();
}

#[cfg(not(any(unix, windows)))]
fn kill_tree(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// `root` and its descendants, from each process's parent: `/proc` on
/// Linux, `ps` elsewhere.
#[cfg(unix)]
fn process_tree(root: u32) -> Vec<u32> {
    let mut parents: Vec<(u32, u32)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            // `pid (comm) state ppid ...`; comm may hold spaces and `)`
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let ppid = stat
                .rfind(')')
                .and_then(|i| stat[i + 1..].split_whitespace().nth(1))
                .and_then(|p| p.parse().ok());
            if let Some(ppid) = ppid {
                parents.push((pid, ppid));
            }
        }
    }
    if parents.is_empty() {
        if let Ok(output) = std::process::Command::new("ps")
            .args(["-A", "-o", "pid=", "-o", "ppid="])
            .output()
        {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let mut fields = line.split_whitespace().map(str::parse::<u32>);
                if let (Some(Ok(pid)), Some(Ok(ppid))) = (fields.next(), fields.next()) {
                    parents.push((pid, ppid));
                }
            }
        }
    }
    let mut tree = vec![root];
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i];
        for &(pid, ppid) in &parents {
            if ppid == parent && !tree.contains(&pid) {
                tree.push(pid);
            }
        }
        i += 1;
    }
    tree
}

fn update_summary(summary: &mut TestSummary, result: TestResult) {
    match &result.status {
        TestStatus::Passed => summary.passed += 1,
        TestStatus::Failed { .. } => summary.failed += 1,
        TestStatus::TimedOut => summary.timed_out += 1,
        TestStatus::CompileFailed { .. } => summary.failed += 1,
        TestStatus::Skipped => summary.skipped += 1,
    }
    summary.results.push(result);
}

/// The first 20 lines of what a test wrote to stderr.
fn print_stderr_head(result: &TestResult, shell: &Shell) {
    for line in result.stderr.lines().take(20) {
        shell.error(format!("  {}", line));
    }
    let total_lines = result.stderr.lines().count();
    if total_lines > 20 {
        shell.error(format!("  ... ({} more lines)", total_lines - 20));
    }
}

fn print_test_result_line(result: &TestResult, shell: &Shell) {
    let duration_str = format!("{:.2}s", result.duration.as_secs_f64());
    match &result.status {
        TestStatus::Passed => {
            shell.status(
                "Passed",
                format!("test: {} ({})", result.name, duration_str),
            );
        }
        TestStatus::Failed { exit_code } => {
            let code_str = exit_code
                .map(|c| format!(" (exit code {})", c))
                .unwrap_or_default();
            shell.status_with_color(
                "FAILED",
                format!("test: {}{} ({})", result.name, code_str, duration_str),
                &cmod_core::shell::ERROR,
            );
            print_stderr_head(result, shell);
        }
        TestStatus::TimedOut => {
            shell.status_with_color(
                "TIMEOUT",
                format!("test: {} ({})", result.name, duration_str),
                &cmod_core::shell::WARN,
            );
            print_stderr_head(result, shell);
        }
        TestStatus::CompileFailed { reason } => {
            shell.status_with_color(
                "COMPILE",
                format!("test: {} — {}", result.name, reason),
                &cmod_core::shell::ERROR,
            );
        }
        TestStatus::Skipped => {
            shell.status("Skipped", format!("test: {}", result.name));
        }
    }
}

// ---------------------------------------------------------------------------
// Workspace testing
// ---------------------------------------------------------------------------

fn test_workspace(
    config: &Config,
    root: &PackageCfg,
    shell: &Shell,
    opts: &TestOptions,
) -> Result<(), CmodError> {
    let ws = WorkspaceManager::load(&config.root)?;

    // Validate --package if given
    if let Some(ref pkg) = opts.package {
        if !ws.members.iter().any(|m| m.name == *pkg) {
            return Err(CmodError::TestFailed {
                reason: format!(
                    "workspace member '{}' not found. Available members: {}",
                    pkg,
                    ws.members
                        .iter()
                        .map(|m| m.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
    }

    let ordered_members = ws.build_order()?;
    // As path dependencies name them (see `collect_path_dep_artifacts`)
    let members: BTreeSet<PathBuf> = ws
        .members
        .iter()
        .map(|m| super::common::path_dep_dir(&m.path, Path::new(".")))
        .collect();

    let mut overall_summary = TestSummary::new();
    let mut member_summaries: Vec<(String, TestSummary)> = Vec::new();
    let lockfile = cmod_core::lockfile::Lockfile::load_existing(&config.lockfile_path)?;
    // What the workspace's build made, for every member
    let built_packages: BTreeSet<String> = lockfile
        .as_ref()
        .map(|lock| {
            root.packages
                .packages(lock)
                .into_iter()
                .map(|p| p.name.clone())
                .collect()
        })
        .unwrap_or_default();

    for member in &ordered_members {
        // Skip members not matching --package filter
        if let Some(ref pkg) = opts.package {
            if member.name != *pkg {
                continue;
            }
        }

        shell.status("Testing", format!("member: {}", member.name));

        let member_test_dir = member.path.join("tests");
        if !member_test_dir.exists() {
            shell.verbose("Skipping", format!("{} (no tests directory)", member.name));
            continue;
        }

        // Create a member-scoped config
        let member_config = super::util::create_member_config(config, member)?;
        // The member's blocks in the build's context with its own features
        // (its defaults and what the members depending on it ask for), as
        // `cmod build` evaluates them.
        let member_cfg = root.member_cfg(&member.path, &member.manifest);
        // Its git packages are those its own walk reaches (#278); its
        // tests get those its dev-dependencies reach too, of those the
        // workspace's build made, and build the rest
        let member_deps =
            root.for_member(&member.path, &member.manifest, lockfile.as_ref(), false)?;
        let test_deps = root.for_member(&member.path, &member.manifest, lockfile.as_ref(), true)?;
        let member_pkg = PackageCfg {
            build: member_config.manifest.effective_build(&member_cfg)?,
            cfg: member_cfg,
            packages: member_deps.packages.clone(),
            features: root.features.clone(),
            host: root.host.clone(),
            path_deps: root.path_deps.clone(),
            std: root.std.clone(),
            relink: None,
        };

        // Where the workspace build put it and the members it depends on;
        // a failure to find them is this member's
        let tested =
            upstream_members(config, root, &ws, member, &member_config).and_then(|upstream| {
                let built = Built {
                    dir: config.build_dir().join(&member.name),
                    coverage: config.coverage_report_dir(Some(&member.name)),
                    deps: (config, &test_deps),
                    members: members.clone(),
                    upstream,
                    built_packages: Some(built_packages.clone()),
                };
                test_single_project(&member_config, &member_pkg, &built, shell, opts)
            });
        match tested {
            Ok(summary) => {
                member_summaries.push((member.name.clone(), summary));
            }
            Err(CmodError::TestsFailed { count }) => {
                let mut summary = TestSummary::new();
                summary.failed = count;
                member_summaries.push((member.name.clone(), summary));
                if !opts.no_fail_fast {
                    break;
                }
            }
            Err(e) => {
                shell.error(format!("{}: {}", member.name, e));
                if !opts.no_fail_fast {
                    return Err(e);
                }
                // Its tests did not run: count it as failed
                let mut summary = TestSummary::new();
                summary.failed = 1;
                member_summaries.push((member.name.clone(), summary));
            }
        }
    }

    // Print workspace summary
    if !member_summaries.is_empty() {
        shell.status("", "");
        shell.status("Summary", "workspace test results:");
        for (name, summary) in &member_summaries {
            let status_str = if summary.is_success() { "ok" } else { "FAILED" };
            shell.status(
                "",
                format!(
                    "  {}: {} passed, {} failed ({:.2}s) [{}]",
                    name,
                    summary.passed,
                    summary.failed + summary.timed_out,
                    summary.total_duration.as_secs_f64(),
                    status_str,
                ),
            );
        }

        for (_, summary) in member_summaries {
            overall_summary.merge(summary);
        }

        let total_status = if overall_summary.is_success() {
            "ok"
        } else {
            "FAILED"
        };
        shell.status(
            "Total",
            format!(
                "{} passed, {} failed, {} skipped; finished in {:.2}s [{}]",
                overall_summary.passed,
                overall_summary.failed + overall_summary.timed_out,
                overall_summary.skipped,
                overall_summary.total_duration.as_secs_f64(),
                total_status,
            ),
        );
    }

    if overall_summary.is_success() {
        Ok(())
    } else {
        Err(CmodError::TestsFailed {
            count: overall_summary.failed + overall_summary.timed_out,
        })
    }
}

/// The BMIs and objects of the workspace members `member` depends on, from
/// the workspace's build directory, where `cmod build` puts them
/// ([`super::build::member_build`]): those of a member before those of the
/// members it depends on, for the link. An upstream member's own `main`
/// object is left out, as a package's own is ([`collect_obj_files`]).
fn upstream_members(
    config: &Config,
    root: &PackageCfg,
    ws: &WorkspaceManager,
    member: &cmod_workspace::workspace::WorkspaceMember,
    member_config: &Config,
) -> Result<DepArtifacts, CmodError> {
    let mut upstream = DepArtifacts::default();
    let deps = ws.transitive_member_deps(&member.name);
    if deps.is_empty() {
        return Ok(upstream);
    }
    let bmi_ext = test_backend(member_config)?.bmi_extension();
    // `build_order` puts a member after those it depends on: reversed, a
    // member comes before them
    for dep in ws.build_order()?.into_iter().rev() {
        if !deps.contains(&dep.name) {
            continue;
        }
        let dir = config.build_dir().join(&dep.name);
        let dep_config = super::util::create_member_config(config, dep)?;
        let dep_build = dep_config
            .manifest
            .effective_build(&root.member_cfg(&dep.path, &dep.manifest))?;
        let sources =
            cmod_build::runner::discover_build_sources(&dep.path, &dep_build).unwrap_or_default();
        let archives = super::common::files_with_extension(&dir, "a");
        upstream.merge(&DepArtifacts {
            pcms: super::common::collect_module_bmis(&dir.join("pcm"), &sources, bmi_ext),
            objs: if archives.is_empty() {
                collect_obj_files(&dep_config, &dep_build, &dir.join("obj"))
            } else {
                archives
            },
            ..Default::default()
        });
    }
    Ok(upstream)
}

// ---------------------------------------------------------------------------
// Coverage report
// ---------------------------------------------------------------------------

/// A tool of the LLVM release that compiled the tests, since a profile is
/// read only by the `llvm-profdata` of its own release: next to the
/// compiler, named as it is (`clang++-18` → `llvm-profdata-18`), or next to
/// the binary it links to (Debian's `/usr/bin/clang++` →
/// `/usr/lib/llvm-18/bin`); from `PATH` otherwise.
fn llvm_tool(config: &Config, name: &str) -> PathBuf {
    let Ok(backend) = test_backend(config) else {
        return PathBuf::from(name);
    };
    let compiler = backend.compiler_path().to_path_buf();
    let compiler = which_on_path(&compiler).unwrap_or(compiler);
    let stem = compiler
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let suffix = stem
        .strip_prefix("clang++")
        .or_else(|| stem.strip_prefix("clang"))
        .filter(|s| s.starts_with('-'))
        .unwrap_or_default();
    let mut names = Vec::new();
    if !suffix.is_empty() {
        names.push(format!("{name}{suffix}{}", std::env::consts::EXE_SUFFIX));
    }
    names.push(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let dirs = [
        compiler.parent().map(Path::to_path_buf),
        compiler
            .canonicalize()
            .ok()
            .and_then(|real| real.parent().map(Path::to_path_buf)),
    ];
    dirs.into_iter()
        .flatten()
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|tool| tool.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// `program` found on `PATH`, when it is a bare name.
fn which_on_path(program: &Path) -> Option<PathBuf> {
    if program.components().count() != 1 {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        [
            dir.join(program),
            dir.join(format!(
                "{}{}",
                program.display(),
                std::env::consts::EXE_SUFFIX
            )),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    })
}

/// Merge the profiles the tests wrote and report coverage over every test
/// binary (#251).
fn generate_coverage_report(
    config: &Config,
    coverage_dir: &Path,
    profiles: &Path,
    tests: &[CompiledTest],
    shell: &Shell,
) {
    let profraw_files: Vec<PathBuf> = std::fs::read_dir(profiles)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|e| e == "profraw"))
                .collect()
        })
        .unwrap_or_default();

    if profraw_files.is_empty() {
        shell.warn(format!(
            "coverage: the tests wrote no profiles to {}, so there is no report",
            profiles.display()
        ));
        return;
    }

    let merged_profdata = coverage_dir.join("merged.profdata");
    let profdata = llvm_tool(config, "llvm-profdata");
    let mut merge_cmd = std::process::Command::new(&profdata);
    merge_cmd
        .arg("merge")
        .arg("-sparse")
        .arg("-o")
        .arg(&merged_profdata)
        .args(&profraw_files);

    match merge_cmd.status() {
        Ok(s) if s.success() => {
            shell.status("Coverage", "merged profdata");
        }
        _ => {
            shell.warn(format!(
                "coverage: `{}` failed to merge the profiles (is llvm-profdata installed next to the compiler or on PATH?)",
                profdata.display()
            ));
            return;
        }
    }

    // One report over every test binary: the first, then the others as
    // `-object`
    let Some((first, others)) = tests.split_first() else {
        return;
    };
    let cov = llvm_tool(config, "llvm-cov");
    let mut report = std::process::Command::new(&cov);
    report.arg("report").arg(&first.binary_path);
    for test in others {
        report.arg("-object").arg(&test.binary_path);
    }
    report.arg(format!("-instr-profile={}", merged_profdata.display()));
    match report.status() {
        Ok(s) if s.success() => {}
        _ => {
            shell.warn(format!(
                "coverage: `{}` failed to report (is llvm-cov installed next to the compiler or on PATH?)",
                cov.display()
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Output formatting
// ---------------------------------------------------------------------------

fn format_results(summary: &TestSummary, shell: &Shell, opts: &TestOptions) {
    let format = opts.format.as_deref().unwrap_or("human");

    match format {
        "json" => print_json_results(summary),
        "junit" => print_junit_results(summary),
        "tap" => print_tap_results(summary),
        _ => print_human_results(summary, shell),
    }
}

fn print_human_results(summary: &TestSummary, shell: &Shell) {
    let status_word = if summary.is_success() { "ok" } else { "FAILED" };

    shell.status(
        "Result",
        format!(
            "test result: {}. {} passed, {} failed, {} skipped; finished in {:.2}s",
            status_word,
            summary.passed,
            summary.failed + summary.timed_out,
            summary.skipped,
            summary.total_duration.as_secs_f64(),
        ),
    );
}

/// Render the JSON report. `summary.failed` covers assertion and compile
/// failures; timeouts are reported only in `timed_out` so counts never
/// double-count across fields.
fn render_json(summary: &TestSummary) -> serde_json::Value {
    let tests_json: Vec<serde_json::Value> = summary
        .results
        .iter()
        .map(|r| {
            let (status_str, exit_code, reason) = match &r.status {
                TestStatus::Passed => ("passed", None, None),
                TestStatus::Failed { exit_code } => ("failed", *exit_code, None),
                TestStatus::TimedOut => ("timed_out", None, None),
                TestStatus::CompileFailed { reason } => {
                    ("compile_failed", None, Some(reason.clone()))
                }
                TestStatus::Skipped => ("skipped", None, None),
            };

            let mut obj = serde_json::json!({
                "name": r.name,
                "status": status_str,
                "duration_ms": r.duration.as_millis() as u64,
                "file": r.source.display().to_string(),
            });

            if let Some(code) = exit_code {
                obj["exit_code"] = serde_json::json!(code);
            }
            if let Some(reason) = reason {
                obj["reason"] = serde_json::json!(reason);
            }
            if !r.stderr.is_empty() {
                obj["stderr"] = serde_json::json!(r.stderr);
            }
            if !r.stdout.is_empty() {
                obj["stdout"] = serde_json::json!(r.stdout);
            }

            obj
        })
        .collect();

    serde_json::json!({
        "tests": tests_json,
        "summary": {
            "total": summary.total(),
            "passed": summary.passed,
            "failed": summary.failed,
            "timed_out": summary.timed_out,
            "skipped": summary.skipped,
            "success": summary.is_success(),
            "duration_ms": summary.total_duration.as_millis() as u64,
        }
    })
}

fn print_json_results(summary: &TestSummary) {
    println!(
        "{}",
        serde_json::to_string_pretty(&render_json(summary)).unwrap_or_else(|_| "{}".to_string())
    );
}

/// Render the JUnit XML report. Assertion failures map to `<failure>`;
/// abnormal terminations (timeout, compile failure) map to `<error>`, per
/// JUnit convention. Suite-level count attributes are what Jenkins and
/// GitLab parsers read.
fn render_junit(summary: &TestSummary) -> String {
    use std::fmt::Write as _;

    let total = summary.total();
    let failures = summary
        .results
        .iter()
        .filter(|r| matches!(r.status, TestStatus::Failed { .. }))
        .count();
    let errors = summary
        .results
        .iter()
        .filter(|r| {
            matches!(
                r.status,
                TestStatus::TimedOut | TestStatus::CompileFailed { .. }
            )
        })
        .count();
    let skipped = summary.skipped;
    let time = format!("{:.3}", summary.total_duration.as_secs_f64());

    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<testsuites tests="{}" failures="{}" errors="{}" skipped="{}" time="{}">"#,
        total, failures, errors, skipped, time
    );
    let _ = writeln!(
        xml,
        r#"  <testsuite name="cmod" tests="{}" failures="{}" errors="{}" skipped="{}" time="{}">"#,
        total, failures, errors, skipped, time
    );

    for r in &summary.results {
        let test_time = format!("{:.3}", r.duration.as_secs_f64());
        let open = format!(
            r#"    <testcase classname="cmod" name="{}" time="{}""#,
            escape_xml(&r.name),
            test_time
        );
        match &r.status {
            TestStatus::Passed => {
                let _ = writeln!(xml, "{}/>", open);
            }
            TestStatus::Failed { exit_code } => {
                let msg = exit_code
                    .map(|c| format!("exit code {}", c))
                    .unwrap_or_else(|| "failed".to_string());
                let _ = writeln!(xml, "{}>", open);
                let _ = writeln!(
                    xml,
                    r#"      <failure message="{}">{}</failure>"#,
                    escape_xml(&msg),
                    escape_xml(&r.stderr)
                );
                let _ = writeln!(xml, "    </testcase>");
            }
            TestStatus::TimedOut => {
                let _ = writeln!(xml, "{}>", open);
                let _ = writeln!(xml, r#"      <error message="timed out"/>"#);
                let _ = writeln!(xml, "    </testcase>");
            }
            TestStatus::CompileFailed { reason } => {
                let _ = writeln!(xml, "{}>", open);
                let _ = writeln!(
                    xml,
                    r#"      <error message="compilation failed">{}</error>"#,
                    escape_xml(reason)
                );
                let _ = writeln!(xml, "    </testcase>");
            }
            TestStatus::Skipped => {
                let _ = writeln!(xml, "{}>", open);
                let _ = writeln!(xml, "      <skipped/>");
                let _ = writeln!(xml, "    </testcase>");
            }
        }
    }

    let _ = writeln!(xml, "  </testsuite>");
    let _ = writeln!(xml, "</testsuites>");
    xml
}

fn print_junit_results(summary: &TestSummary) {
    print!("{}", render_junit(summary));
}

fn print_tap_results(summary: &TestSummary) {
    println!("TAP version 14");
    println!("1..{}", summary.total());

    for (i, r) in summary.results.iter().enumerate() {
        let num = i + 1;
        let duration_str = format!("{:.2}s", r.duration.as_secs_f64());
        match &r.status {
            TestStatus::Passed => {
                println!("ok {} - {} ({})", num, r.name, duration_str);
            }
            TestStatus::Failed { .. } | TestStatus::CompileFailed { .. } => {
                println!("not ok {} - {} ({})", num, r.name, duration_str);
            }
            TestStatus::TimedOut => {
                println!("not ok {} - {} (timed out)", num, r.name);
            }
            TestStatus::Skipped => {
                println!("ok {} - {} # SKIP", num, r.name);
            }
        }
    }
}

/// Escape XML special characters and strip characters that are invalid in
/// XML 1.0 (e.g. ANSI escape bytes from compiler output). Tab, newline,
/// and carriage return are preserved.
fn escape_xml(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\t' || c == '\n' || c == '\r' || c >= '\u{20}')
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// A file every test binary names is read once per run: the second
    /// lookup answers without the file.
    #[test]
    fn test_file_hashes_read_each_file_once() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bmi = tmp.path().join("big.pcm");
        std::fs::write(&bmi, "module").unwrap();
        let mut hashes = super::FileHashes::default();
        let first = hashes.get(&bmi);
        assert!(first.is_some());
        std::fs::remove_file(&bmi).unwrap();
        assert_eq!(hashes.get(&bmi), first);
        assert!(hashes.get(&tmp.path().join("missing.pcm")).is_none());
    }

    use super::*;

    /// Load a project whose `[toolchain]` uses `compiler` and pins the
    /// target triple, so the expected command line does not depend on the host.
    fn project_with_compiler(tmp: &Path, compiler: &str) -> Config {
        std::fs::write(
            tmp.join("cmod.toml"),
            format!(
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
                 [toolchain]\ncompiler = \"{}\"\ncxx_standard = \"20\"\n\
                 target = \"x86_64-unknown-linux-gnu\"\n",
                compiler
            ),
        )
        .unwrap();
        Config::load(tmp).unwrap()
    }

    fn args_of(cmd: &std::process::Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    // #112: g++ rejects `--target=` and clang's `-fmodule-file=`. With
    // compiler = "gcc" the test command must come from the GCC backend.
    #[test]
    fn test_gcc_test_command_has_no_clang_flags() {
        let tmp = tempfile::TempDir::new().unwrap();
        let config = project_with_compiler(tmp.path(), "gcc");
        let source = tmp.path().join("tests/main.cpp");
        let output = tmp.path().join("build/test_main");
        let gcm = tmp.path().join("build/pcm/local_demo.gcm");
        let obj = tmp.path().join("build/obj/lib.o");

        let cmd = test_backend(&config)
            .unwrap()
            .test_binary_command(&TestBinary {
                source: &source,
                output: &output,
                bmis: &[("local.demo".to_string(), gcm.clone())],
                flags: &["-Iinclude".to_string()],
                objects: std::slice::from_ref(&obj),
                libs: &Default::default(),
            })
            .unwrap();
        let args = args_of(&cmd);

        assert!(
            !args.iter().any(|a| a.starts_with("--target=")),
            "g++ rejects --target=: {:?}",
            args
        );
        assert!(
            !args.iter().any(|a| a.starts_with("-fmodule-file=")),
            "g++ reads BMIs through a module mapper, not -fmodule-file=: {:?}",
            args
        );
        assert!(args.contains(&"-fmodules-ts".to_string()), "{:?}", args);

        let mapper = tmp.path().join("build/test_main.map");
        assert!(
            args.contains(&format!("-fmodule-mapper={}", mapper.display())),
            "{:?}",
            args
        );
        assert_eq!(
            std::fs::read_to_string(&mapper).unwrap(),
            format!("local.demo {}\n", gcm.display())
        );

        let tail: Vec<String> = [&output, &source, &obj]
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        assert_eq!(
            args[args.len() - 4..],
            [
                "-o".to_string(),
                tail[0].clone(),
                tail[1].clone(),
                tail[2].clone()
            ]
        );
    }

    // The clang command line must stay what `cmod test` built by hand
    // before #112, flag for flag.
    #[test]
    fn test_clang_test_command_matches_legacy_command_line() {
        let tmp = tempfile::TempDir::new().unwrap();
        let config = project_with_compiler(tmp.path(), "clang");

        let cmd = test_backend(&config)
            .unwrap()
            .test_binary_command(&TestBinary {
                source: Path::new("/p/tests/main.cpp"),
                output: Path::new("/p/build/test_main"),
                bmis: &[(
                    "local.demo".to_string(),
                    PathBuf::from("/p/build/pcm/local_demo.pcm"),
                )],
                flags: &["-Iinclude".to_string(), "-fsanitize=address".to_string()],
                objects: &[PathBuf::from("/p/build/obj/lib.o")],
                libs: &Default::default(),
            })
            .unwrap();

        assert_eq!(
            args_of(&cmd),
            [
                "-std=c++20",
                "--target=x86_64-unknown-linux-gnu",
                "-fmodule-file=local.demo=/p/build/pcm/local_demo.pcm",
                "-Iinclude",
                "-fsanitize=address",
                "-MD",
                "-MF",
                "/p/build/test_main.d",
                "-o",
                "/p/build/test_main",
                "/p/tests/main.cpp",
                "/p/build/obj/lib.o",
            ]
        );
    }

    // #314: a test links the package's objects and the `std` module, so it
    // is built against the same standard library and sysroot as they are.
    // GCC drives libstdc++ only and takes no `-stdlib=`.
    #[test]
    fn test_command_uses_the_toolchain_stdlib_and_sysroot() {
        for (compiler, takes_stdlib) in [("clang", true), ("gcc", false)] {
            let tmp = tempfile::TempDir::new().unwrap();
            let mut config = project_with_compiler(tmp.path(), compiler);
            let toolchain = config.manifest.toolchain.as_mut().unwrap();
            toolchain.stdlib = Some("libc++".to_string());
            toolchain.sysroot = Some(PathBuf::from("/sdk"));
            let cmd = test_backend(&config)
                .unwrap()
                .test_binary_command(&TestBinary {
                    source: Path::new("/p/tests/main.cpp"),
                    output: &tmp.path().join("test_main"),
                    bmis: &[],
                    flags: &[],
                    objects: &[],
                    libs: &Default::default(),
                })
                .unwrap();
            let args = args_of(&cmd);
            assert_eq!(
                args.contains(&"-stdlib=libc++".to_string()),
                takes_stdlib,
                "{}: {:?}",
                compiler,
                args
            );
            assert!(
                args.contains(&"--sysroot=/sdk".to_string()),
                "{}: {:?}",
                compiler,
                args
            );
        }
    }

    #[test]
    fn test_names_disambiguate_clashing_stems() {
        let root = Path::new("/p");
        let sources = [
            PathBuf::from("/p/tests/a/foo.cpp"),
            PathBuf::from("/p/tests/b/foo.cpp"),
            PathBuf::from("/p/tests/bar.cpp"),
        ];
        let names = test_names(root, &sources);
        assert_eq!(names[0].0, "tests/a/foo");
        assert_eq!(names[1].0, "tests/b/foo");
        assert!(names[0].1.starts_with("test_foo-"), "{:?}", names);
        assert_ne!(names[0].1, names[1].1);
        assert_eq!(names[2], ("bar".to_string(), "test_bar".to_string()));
    }

    #[test]
    fn test_names_disambiguate_sources_that_differ_by_extension() {
        let root = Path::new("/p");
        let sources = [
            PathBuf::from("/p/tests/check.cpp"),
            PathBuf::from("/p/tests/check.cc"),
            PathBuf::from("/p/tests/a/check.cpp"),
        ];
        let names = test_names(root, &sources);
        assert_eq!(names[0].0, "tests/check.cpp");
        assert_eq!(names[1].0, "tests/check.cc");
        // A clash of stems alone keeps the name without its extension
        assert_eq!(names[2].0, "tests/a/check");
        assert_ne!(names[0].1, names[1].1, "{:?}", names);
        assert_ne!(names[0].1, names[2].1, "{:?}", names);
    }

    #[test]
    fn test_coverage_flags_come_from_the_backend() {
        let tmp = tempfile::TempDir::new().unwrap();
        let clang = test_backend(&project_with_compiler(tmp.path(), "clang")).unwrap();
        assert_eq!(
            clang.coverage_flags(),
            Some(vec![
                "-fprofile-instr-generate".to_string(),
                "-fcoverage-mapping".to_string(),
            ])
        );
        let gcc = test_backend(&project_with_compiler(tmp.path(), "gcc")).unwrap();
        assert_eq!(gcc.coverage_flags(), None);
    }

    #[test]
    fn test_matches_test_patterns_glob() {
        let root = Path::new("/project");
        let source = Path::new("/project/tests/test_math.cpp");
        assert!(matches_test_patterns(
            source,
            root,
            &["test_*.cpp".to_string()],
            &[]
        ));
        assert!(!matches_test_patterns(
            source,
            root,
            &["bench_*.cpp".to_string()],
            &[]
        ));
        // Glob exclude
        assert!(!matches_test_patterns(
            source,
            root,
            &[],
            &["test_math*".to_string()]
        ));
    }

    /// Regression test for #39: root-relative glob patterns like
    /// `tests/**/*.cpp` (used by examples/with-tests) must match sources
    /// discovered as absolute paths.
    #[test]
    fn test_matches_test_patterns_root_relative_glob() {
        let root = Path::new("/project");
        let patterns = &["tests/**/*.cpp".to_string()];
        assert!(matches_test_patterns(
            Path::new("/project/tests/test_basic.cpp"),
            root,
            patterns,
            &[]
        ));
        assert!(matches_test_patterns(
            Path::new("/project/tests/unit/test_deep.cpp"),
            root,
            patterns,
            &[]
        ));
        assert!(!matches_test_patterns(
            Path::new("/project/benches/bench.cpp"),
            root,
            patterns,
            &[]
        ));
        // Root-relative exclude patterns must work the same way
        assert!(!matches_test_patterns(
            Path::new("/project/tests/fixtures/data.cpp"),
            root,
            &[],
            &["tests/fixtures/**".to_string()]
        ));
    }

    #[test]
    fn test_matches_test_patterns_substring_fallback() {
        let root = Path::new("/project");
        let source = Path::new("/project/tests/test_math.cpp");
        // Plain string without glob metacharacters uses substring matching
        assert!(matches_test_patterns(
            source,
            root,
            &["math".to_string()],
            &[]
        ));
        assert!(!matches_test_patterns(
            source,
            root,
            &["physics".to_string()],
            &[]
        ));
        // Glob wildcard also works
        assert!(matches_test_patterns(
            source,
            root,
            &["*math*".to_string()],
            &[]
        ));
    }

    #[test]
    fn test_matches_test_patterns_empty() {
        let root = Path::new("/project");
        let source = Path::new("/project/tests/test_basic.cpp");
        // Empty patterns match everything
        assert!(matches_test_patterns(source, root, &[], &[]));
    }

    #[test]
    fn test_matches_test_patterns_exclude_takes_precedence() {
        let root = Path::new("/project");
        let source = Path::new("/project/tests/test_math.cpp");
        // Include matches but exclude also matches — should be excluded
        assert!(!matches_test_patterns(
            source,
            root,
            &["test_*.cpp".to_string()],
            &["*math*".to_string()]
        ));
    }

    #[test]
    fn test_matches_cli_filter_glob() {
        let source = Path::new("/project/tests/test_math.cpp");
        assert!(matches_cli_filter(
            source,
            &None,
            &Some("test_m*".to_string())
        ));
        assert!(!matches_cli_filter(
            source,
            &None,
            &Some("bench_*".to_string())
        ));
    }

    #[test]
    fn test_matches_cli_filter_name_substring() {
        let source = Path::new("/project/tests/test_math.cpp");
        assert!(matches_cli_filter(source, &Some("math".to_string()), &None));
        assert!(!matches_cli_filter(
            source,
            &Some("physics".to_string()),
            &None
        ));
    }

    // --- structured output rendering (#43) ---

    fn make_result(name: &str, status: TestStatus, ms: u64) -> TestResult {
        TestResult {
            name: name.to_string(),
            status,
            duration: Duration::from_millis(ms),
            stdout: String::new(),
            stderr: String::new(),
            source: PathBuf::from(format!("tests/{}.cpp", name)),
        }
    }

    fn mixed_summary() -> TestSummary {
        let mut s = TestSummary::new();
        for r in [
            make_result("t_pass", TestStatus::Passed, 10),
            make_result("t_fail", TestStatus::Failed { exit_code: Some(2) }, 20),
            make_result("t_timeout", TestStatus::TimedOut, 30),
            make_result(
                "t_nocompile",
                TestStatus::CompileFailed {
                    reason: "missing semicolon".to_string(),
                },
                0,
            ),
            make_result("t_skip", TestStatus::Skipped, 0),
        ] {
            update_summary(&mut s, r);
        }
        s.total_duration = Duration::from_millis(60);
        s
    }

    #[test]
    fn test_render_json_summary_counts_do_not_double_count() {
        let v = render_json(&mixed_summary());
        let s = &v["summary"];
        assert_eq!(s["total"], 5);
        assert_eq!(s["passed"], 1);
        // failed = assertion + compile failures; timed_out reported separately
        assert_eq!(s["failed"], 2);
        assert_eq!(s["timed_out"], 1);
        assert_eq!(s["skipped"], 1);
        assert_eq!(s["success"], false);
        assert_eq!(s["duration_ms"], 60);
    }

    #[test]
    fn test_render_json_includes_compile_failure_reason() {
        let v = render_json(&mixed_summary());
        let tests = v["tests"].as_array().unwrap();
        let nocompile = tests
            .iter()
            .find(|t| t["name"] == "t_nocompile")
            .expect("t_nocompile entry");
        assert_eq!(nocompile["status"], "compile_failed");
        assert_eq!(nocompile["reason"], "missing semicolon");
        let fail = tests.iter().find(|t| t["name"] == "t_fail").unwrap();
        assert_eq!(fail["exit_code"], 2);
    }

    #[test]
    fn test_render_junit_suite_attributes() {
        let xml = render_junit(&mixed_summary());
        // Per-suite attributes required by Jenkins/GitLab parsers
        assert!(
            xml.contains(r#"<testsuite name="cmod" tests="5" failures="1" errors="2" skipped="1""#),
            "testsuite attrs missing: {}",
            xml
        );
        assert!(xml.contains(r#"<testsuites tests="5" failures="1" errors="2" skipped="1""#));
    }

    #[test]
    fn test_render_junit_error_vs_failure_elements() {
        let xml = render_junit(&mixed_summary());
        // Assertion failure → <failure>; abnormal termination → <error>
        assert!(xml.contains(r#"<failure message="exit code 2""#));
        assert!(xml.contains(r#"<error message="timed out""#));
        assert!(xml.contains(r#"<error message="compilation failed">missing semicolon</error>"#));
        assert!(xml.contains("<skipped/>"));
    }

    #[test]
    fn test_render_junit_testcase_classname() {
        let xml = render_junit(&mixed_summary());
        assert!(xml.contains(r#"<testcase classname="cmod" name="t_pass""#));
    }

    #[test]
    fn test_escape_xml_strips_control_chars() {
        // ANSI color codes in clang output must not produce invalid XML
        assert_eq!(escape_xml("a\x1b[31mred\x1b[0mb"), "a[31mred[0mb");
        // Tab and newline are valid XML whitespace and must survive
        assert_eq!(escape_xml("a\tb\nc"), "a\tb\nc");
    }

    #[test]
    fn test_summary_merge() {
        let mut a = TestSummary::new();
        a.passed = 3;
        a.failed = 1;
        a.total_duration = Duration::from_millis(100);

        let mut b = TestSummary::new();
        b.passed = 2;
        b.timed_out = 1;
        b.total_duration = Duration::from_millis(200);

        a.merge(b);
        assert_eq!(a.passed, 5);
        assert_eq!(a.failed, 1);
        assert_eq!(a.timed_out, 1);
        assert_eq!(a.total_duration, Duration::from_millis(300));
        assert!(!a.is_success());
    }

    #[test]
    fn test_summary_success() {
        let mut s = TestSummary::new();
        s.passed = 5;
        assert!(s.is_success());
        s.failed = 1;
        assert!(!s.is_success());
    }

    #[test]
    fn test_status_display() {
        // TestStatus variants exist and have expected structure
        let passed = TestStatus::Passed;
        assert!(matches!(passed, TestStatus::Passed));

        let failed = TestStatus::Failed { exit_code: Some(1) };
        assert!(matches!(failed, TestStatus::Failed { exit_code: Some(1) }));

        let timed_out = TestStatus::TimedOut;
        assert!(matches!(timed_out, TestStatus::TimedOut));

        let compile_failed = TestStatus::CompileFailed {
            reason: "error".to_string(),
        };
        assert!(matches!(compile_failed, TestStatus::CompileFailed { .. }));

        let skipped = TestStatus::Skipped;
        assert!(matches!(skipped, TestStatus::Skipped));
    }

    #[test]
    fn test_escape_xml() {
        assert_eq!(escape_xml("a < b"), "a &lt; b");
        assert_eq!(escape_xml("a & b"), "a &amp; b");
        assert_eq!(escape_xml(r#"a "b""#), "a &quot;b&quot;");
    }

    #[test]
    fn test_build_sanitizer_flags() {
        let flags = build_sanitizer_flags(&["address".to_string(), "undefined".to_string()]);
        assert_eq!(flags, vec!["-fsanitize=address", "-fsanitize=undefined"]);
    }

    #[test]
    fn test_sanitizer_env_vars() {
        let env = sanitizer_env_vars(&["address".to_string()]);
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].0, "ASAN_OPTIONS");
        assert!(env[0].1.contains("detect_leaks=1"));
    }
}
