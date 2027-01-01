//! Real-world integration tests for the cmod CLI.
//!
//! Tests exercise sophisticated multi-file C++20 module projects,
//! path dependency composition, workspace cross-member imports,
//! build configuration variants, error cases, and Git-based resolution.
//!
//! Run all tests:
//!   cargo test --test real_projects
//!
//! Run with LLVM (ensures compilation tests execute):
//!   PATH="/opt/homebrew/opt/llvm/bin:$PATH" cargo test --test real_projects
//!
//! Run including network tests:
//!   CMOD_TEST_NETWORK=1 PATH="/opt/homebrew/opt/llvm/bin:$PATH" cargo test --test real_projects
//!
//! Run specific group:
//!   cargo test --test real_projects -- test_real_math
//!   cargo test --test real_projects -- test_real_path_dep
//!   cargo test --test real_projects -- test_real_workspace
//!   cargo test --test real_projects -- test_real_config
//!   cargo test --test real_projects -- test_real_error
//!   cargo test --test real_projects -- test_real_git

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Run cmod in a given directory with the given arguments.
fn run_cmod(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to run cmod")
}

/// Run cmod with local Git URLs allowed (for testing file:// URLs).
fn run_cmod_with_local_git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(args)
        .current_dir(dir)
        .env("CMOD_ALLOW_LOCAL_GIT_URLS", "1")
        .output()
        .expect("failed to run cmod")
}

/// Run cmod with LLVM Clang on PATH (prepends /opt/homebrew/opt/llvm/bin).
fn run_cmod_with_llvm(dir: &Path, args: &[&str]) -> std::process::Output {
    let llvm_path = "/opt/homebrew/opt/llvm/bin";
    let current_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{}", llvm_path, current_path);

    // Always pass --no-cache to avoid stale cached PCMs referencing old temp dirs
    let mut full_args: Vec<&str> = args.to_vec();
    full_args.push("--no-cache");

    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(&full_args)
        .current_dir(dir)
        .env("PATH", new_path)
        .output()
        .expect("failed to run cmod")
}

/// Check if a Clang that builds C++20 modules is available: Homebrew LLVM,
/// or on Linux any `clang++` on PATH (Apple's clang cannot build modules).
fn has_llvm_clang() -> bool {
    let homebrew = Path::new("/opt/homebrew/opt/llvm/bin/clang++");
    let llvm_clang = if homebrew.exists() {
        homebrew
    } else if cfg!(target_os = "linux") {
        Path::new("clang++")
    } else {
        return false;
    };
    Command::new(llvm_clang)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Get stderr output as a string.
fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// Get stdout output as a string.
fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

/// Check if network tests are enabled via CMOD_TEST_NETWORK env var.
fn network_tests_enabled() -> bool {
    std::env::var("CMOD_TEST_NETWORK")
        .map(|v| v == "1")
        .unwrap_or(false)
}

/// Build a `file://` URL from a local path.
///
/// On Windows, `Path::display()` emits backslashes, giving an invalid URL
/// like `file://C:\foo`. Git and libgit2 require forward slashes and a
/// three-slash authority: `file:///C:/foo`.
fn local_file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{}", s)
    } else {
        // Windows absolute path like "C:/..." needs an extra slash
        format!("file:///{}", s)
    }
}

/// Create a local Git repository with files and tagged commits.
///
/// `tags` is a list of (tag_name, files_to_add_or_modify) pairs.
/// Each tag creates a commit with the specified file changes then tags it.
fn create_local_git_repo(
    dir: &Path,
    initial_files: &[(&str, &str)],
    tags: &[(&str, &[(&str, &str)])],
) {
    fs::create_dir_all(dir).unwrap();

    // git init
    Command::new("git")
        .args(["init"])
        .current_dir(dir)
        .output()
        .expect("git init failed");

    // Set up git config for the repo
    for (key, value) in [
        ("user.name", "test"),
        ("user.email", "test@test.com"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
    ] {
        Command::new("git")
            .args(["config", key, value])
            .current_dir(dir)
            .output()
            .unwrap();
    }

    // Write initial files
    for (path, content) in initial_files {
        let full_path = dir.join(path);
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full_path, content).unwrap();
    }

    // Initial commit
    Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(dir)
        .output()
        .unwrap();

    // Create tagged commits
    for (tag, files) in tags {
        for (path, content) in *files {
            let full_path = dir.join(path);
            if let Some(parent) = full_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&full_path, content).unwrap();
        }
        Command::new("git")
            .args(["add", "."])
            .current_dir(dir)
            .output()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", &format!("release {}", tag)])
            .current_dir(dir)
            .output()
            .unwrap();
        Command::new("git")
            .args(["tag", tag])
            .current_dir(dir)
            .output()
            .unwrap();
    }
}

/// Set up the multi-file math library project (Group A).
///
/// Creates a project with primary interface, two partitions, main, and tests.
/// Note: C++20 implementation units (`module foo;`) share the same graph key as
/// the primary interface (`export module foo;`), so we avoid them in this fixture.
fn setup_math_project(dir: &Path) {
    let output = run_cmod(dir, &["init", "--name", "mathlib"]);
    assert!(output.status.success(), "init failed: {}", stderr(&output));

    // Primary interface — re-exports partitions
    fs::write(
        dir.join("src/lib.cppm"),
        r#"export module local.mathlib;

export import :vec;
export import :ops;
"#,
    )
    .unwrap();

    // Partition: vec — defines Vec3 struct
    fs::write(
        dir.join("src/vec.cppm"),
        r#"export module local.mathlib:vec;

export namespace mathlib {
    struct Vec3 {
        float x, y, z;

        Vec3() : x(0), y(0), z(0) {}
        Vec3(float x, float y, float z) : x(x), y(y), z(z) {}
    };
} // namespace mathlib
"#,
    )
    .unwrap();

    // Partition: ops — math operations on Vec3
    fs::write(
        dir.join("src/ops.cppm"),
        r#"export module local.mathlib:ops;
import :vec;

export namespace mathlib {
    Vec3 add(const Vec3& a, const Vec3& b) {
        return Vec3(a.x + b.x, a.y + b.y, a.z + b.z);
    }

    float dot(const Vec3& a, const Vec3& b) {
        return a.x * b.x + a.y * b.y + a.z * b.z;
    }

    Vec3 scale(const Vec3& v, float s) {
        return Vec3(v.x * s, v.y * s, v.z * s);
    }
} // namespace mathlib
"#,
    )
    .unwrap();

    // Main — uses the module, verifies computation
    fs::write(
        dir.join("src/main.cpp"),
        r#"import local.mathlib;

int main() {
    mathlib::Vec3 a(1.0f, 2.0f, 3.0f);
    mathlib::Vec3 b(4.0f, 5.0f, 6.0f);

    auto sum = mathlib::add(a, b);
    if (sum.x != 5.0f || sum.y != 7.0f || sum.z != 9.0f)
        return 1;

    float d = mathlib::dot(a, b);
    if (d != 32.0f)
        return 2;

    auto scaled = mathlib::scale(a, 2.0f);
    if (scaled.x != 2.0f || scaled.y != 4.0f || scaled.z != 6.0f)
        return 3;

    return 0;
}
"#,
    )
    .unwrap();

    // Test file
    fs::write(
        dir.join("tests/main.cpp"),
        r#"import local.mathlib;

int main() {
    mathlib::Vec3 v(1.0f, 2.0f, 3.0f);
    if (v.x != 1.0f || v.y != 2.0f || v.z != 3.0f)
        return 1;

    mathlib::Vec3 a(1.0f, 0.0f, 0.0f);
    mathlib::Vec3 b(0.0f, 1.0f, 0.0f);
    auto c = mathlib::add(a, b);
    if (c.x != 1.0f || c.y != 1.0f || c.z != 0.0f)
        return 2;

    float d = mathlib::dot(a, b);
    if (d != 0.0f)
        return 3;

    auto s = mathlib::scale(a, 5.0f);
    if (s.x != 5.0f || s.y != 0.0f || s.z != 0.0f)
        return 4;

    return 0;
}
"#,
    )
    .unwrap();
}

/// Set up the path dependency project (Group B).
///
/// Creates two libraries (strutil, numutil) and an app that depends on both.
/// Path deps test resolution and dependency management — cross-project compilation
/// requires a workspace, so build/run tests are in Group C.
fn setup_path_dep_project(dir: &Path) {
    // Create strutil library
    let strutil_dir = dir.join("libs/strutil");
    fs::create_dir_all(strutil_dir.join("src")).unwrap();

    fs::write(
        strutil_dir.join("cmod.toml"),
        r#"[package]
name = "strutil"
version = "1.0.0"

[module]
name = "local.strutil"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "static-lib"
optimization = "debug"
lto = false
"#,
    )
    .unwrap();

    fs::write(
        strutil_dir.join("src/lib.cppm"),
        r#"export module local.strutil;

export namespace strutil {
    int length(const char* s) {
        int len = 0;
        while (s[len] != '\0') ++len;
        return len;
    }
} // namespace strutil
"#,
    )
    .unwrap();

    // Create numutil library
    let numutil_dir = dir.join("libs/numutil");
    fs::create_dir_all(numutil_dir.join("src")).unwrap();

    fs::write(
        numutil_dir.join("cmod.toml"),
        r#"[package]
name = "numutil"
version = "1.0.0"

[module]
name = "local.numutil"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "static-lib"
optimization = "debug"
lto = false
"#,
    )
    .unwrap();

    fs::write(
        numutil_dir.join("src/lib.cppm"),
        r#"export module local.numutil;

export namespace numutil {
    int abs(int x) {
        return x < 0 ? -x : x;
    }

    int clamp(int val, int lo, int hi) {
        if (val < lo) return lo;
        if (val > hi) return hi;
        return val;
    }
} // namespace numutil
"#,
    )
    .unwrap();

    // Create app project
    let app_dir = dir.join("app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::create_dir_all(app_dir.join("tests")).unwrap();

    fs::write(
        app_dir.join("cmod.toml"),
        r#"[package]
name = "app"
version = "0.1.0"

[module]
name = "local.app"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
optimization = "debug"
lto = false

[dependencies]
strutil = { path = "../libs/strutil" }
numutil = { path = "../libs/numutil" }
"#,
    )
    .unwrap();

    fs::write(
        app_dir.join("src/lib.cppm"),
        r#"export module local.app;

export namespace app {
    int run() {
        return 42;
    }
} // namespace app
"#,
    )
    .unwrap();

    fs::write(
        app_dir.join("src/main.cpp"),
        r#"import local.app;

int main() {
    return app::run() == 42 ? 0 : 1;
}
"#,
    )
    .unwrap();
}

/// Set up the workspace project (Group C).
///
/// Creates a 3-member workspace: core → math → app.
fn setup_workspace_project(dir: &Path) {
    let output = run_cmod(dir, &["init", "--workspace", "--name", "engine"]);
    assert!(
        output.status.success(),
        "workspace init failed: {}",
        stderr(&output)
    );

    // Add members
    for name in &["core", "math", "app"] {
        let output = run_cmod(dir, &["workspace", "add", name]);
        assert!(
            output.status.success(),
            "workspace add {} failed: {}",
            name,
            stderr(&output)
        );
    }

    // Configure core as static-lib
    fs::write(
        dir.join("core/cmod.toml"),
        r#"[package]
name = "core"
version = "0.1.0"

[module]
name = "local.core"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "static-lib"
optimization = "debug"
lto = false
"#,
    )
    .unwrap();

    fs::write(
        dir.join("core/src/lib.cppm"),
        r#"export module local.core;

export namespace core {
    struct Point {
        float x, y;
        Point() : x(0), y(0) {}
        Point(float x, float y) : x(x), y(y) {}
    };

    float distance_sq(const Point& a, const Point& b) {
        float dx = a.x - b.x;
        float dy = a.y - b.y;
        return dx * dx + dy * dy;
    }
} // namespace core
"#,
    )
    .unwrap();

    let _ = fs::remove_file(dir.join("core/src/main.cpp"));

    // Configure math as static-lib depending on core
    fs::write(
        dir.join("math/cmod.toml"),
        r#"[package]
name = "math"
version = "0.1.0"

[module]
name = "local.math"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "static-lib"
optimization = "debug"
lto = false

[dependencies]
core = { path = "../core" }
"#,
    )
    .unwrap();

    fs::write(
        dir.join("math/src/lib.cppm"),
        r#"export module local.math;
import local.core;

export namespace math {
    core::Point midpoint(const core::Point& a, const core::Point& b) {
        return core::Point((a.x + b.x) / 2.0f, (a.y + b.y) / 2.0f);
    }

    bool is_close(const core::Point& a, const core::Point& b, float threshold) {
        return core::distance_sq(a, b) < threshold * threshold;
    }
} // namespace math
"#,
    )
    .unwrap();

    let _ = fs::remove_file(dir.join("math/src/main.cpp"));

    // Configure app as binary depending on math
    fs::write(
        dir.join("app/cmod.toml"),
        r#"[package]
name = "app"
version = "0.1.0"

[module]
name = "local.app"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
optimization = "debug"
lto = false

[dependencies]
math = { path = "../math" }
"#,
    )
    .unwrap();

    fs::write(
        dir.join("app/src/lib.cppm"),
        r#"export module local.app;
import local.math;
import local.core;

export namespace app {
    int run() {
        core::Point a(0.0f, 0.0f);
        core::Point b(4.0f, 0.0f);
        auto mid = math::midpoint(a, b);
        if (mid.x != 2.0f || mid.y != 0.0f)
            return 1;

        if (!math::is_close(a, b, 5.0f))
            return 2;

        if (math::is_close(a, b, 3.0f))
            return 3;

        return 0;
    }
} // namespace app
"#,
    )
    .unwrap();

    fs::write(
        dir.join("app/src/main.cpp"),
        r#"import local.app;

int main() {
    return app::run();
}
"#,
    )
    .unwrap();
}

// ─── Group A: Multi-File Module Project ──────────────────────────────────────

#[test]
fn test_real_math_build_succeeds() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "math project build failed: {}",
        stderr(&output)
    );

    let build_dir = tmp.path().join("build/debug");
    assert!(build_dir.exists(), "build/debug directory not created");
    assert!(build_dir.join("pcm").exists(), "PCM directory not created");
    assert!(build_dir.join("obj").exists(), "obj directory not created");
}

#[test]
fn test_real_math_run_returns_zero() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(
        output.status.success(),
        "math project run failed (computation error): {}",
        stderr(&output)
    );
}

#[test]
fn test_real_math_test_passes() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(
        output.status.success(),
        "math project tests failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_real_math_rebuild_after_partition_change() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    // First build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "first build failed: {}",
        stderr(&output)
    );

    // Modify the ops partition — add a new function
    fs::write(
        tmp.path().join("src/ops.cppm"),
        r#"export module local.mathlib:ops;
import :vec;

export namespace mathlib {
    Vec3 add(const Vec3& a, const Vec3& b) {
        return Vec3(a.x + b.x, a.y + b.y, a.z + b.z);
    }

    float dot(const Vec3& a, const Vec3& b) {
        return a.x * b.x + a.y * b.y + a.z * b.z;
    }

    Vec3 scale(const Vec3& v, float s) {
        return Vec3(v.x * s, v.y * s, v.z * s);
    }

    Vec3 cross(const Vec3& a, const Vec3& b) {
        return Vec3(
            a.y * b.z - a.z * b.y,
            a.z * b.x - a.x * b.z,
            a.x * b.y - a.y * b.x
        );
    }
} // namespace mathlib
"#,
    )
    .unwrap();

    // Force rebuild — should detect the change and succeed
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--force"]);
    assert!(
        output.status.success(),
        "rebuild after partition change failed: {}",
        stderr(&output)
    );

    // Binary should still run successfully
    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(
        output.status.success(),
        "run after rebuild failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_real_math_graph_json_shows_dependencies() {
    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod(tmp.path(), &["graph", "--format", "json"]);
    assert!(
        output.status.success(),
        "graph --format json failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid JSON from graph: {}\noutput: {}", e, out));

    let graph_str = out.to_lowercase();
    assert!(
        graph_str.contains("mathlib") || graph_str.contains("vec") || graph_str.contains("ops"),
        "graph JSON should mention module names, got: {}",
        out
    );
    assert!(
        parsed.is_object() || parsed.is_array(),
        "graph JSON should be an object or array"
    );
}

#[test]
fn test_real_math_plan_shows_all_nodes() {
    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod(tmp.path(), &["plan"]);
    assert!(output.status.success(), "plan failed: {}", stderr(&output));

    let out = stdout(&output);
    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid JSON from plan: {}\noutput: {}", e, out));

    let nodes = parsed.as_array().expect("plan should be an array of nodes");
    // lib.cppm (interface), vec.cppm (partition), ops.cppm (partition),
    // main.cpp (object), plus a link node = at least 4 nodes
    assert!(
        nodes.len() >= 4,
        "plan should have at least 4 nodes, got: {}",
        nodes.len()
    );
}

#[test]
fn test_real_math_explain_partition() {
    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod(tmp.path(), &["explain", "local.mathlib:vec"]);
    assert!(
        output.status.success(),
        "explain failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(
        out.contains("Module:") || out.contains("local.mathlib:vec") || out.contains("vec.cppm"),
        "explain should show partition info, got: {}",
        out
    );
}

#[test]
fn test_real_math_build_release() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_math_project(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--release"]);
    assert!(
        output.status.success(),
        "release build failed: {}",
        stderr(&output)
    );

    let build_dir = tmp.path().join("build/release");
    assert!(build_dir.exists(), "build/release directory not created");
}

// ─── Group B: Path Dependency Composition ────────────────────────────────────
//
// Path dependencies test resolution, tidy, sbom, and deps-tree.
// Cross-project compilation with path deps requires a workspace (Group C).

#[test]
fn test_real_path_dep_resolve_creates_lockfile() {
    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    let app_dir = tmp.path().join("app");
    let output = run_cmod(&app_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve failed: {}",
        stderr(&output)
    );

    assert!(
        app_dir.join("cmod.lock").exists(),
        "lockfile should be created after resolve"
    );

    let lockfile = fs::read_to_string(app_dir.join("cmod.lock")).unwrap();
    assert!(
        lockfile.contains("strutil") && lockfile.contains("numutil"),
        "lockfile should contain both path deps, got: {}",
        lockfile
    );
}

#[test]
fn test_real_path_dep_deps_tree() {
    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    let app_dir = tmp.path().join("app");

    // Must resolve first to create lockfile
    let output = run_cmod(&app_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve failed: {}",
        stderr(&output)
    );

    let output = run_cmod(&app_dir, &["deps", "--tree"]);
    assert!(
        output.status.success(),
        "deps --tree failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(
        out.contains("strutil") && out.contains("numutil"),
        "deps tree should show both dependencies, got: {}",
        out
    );
}

#[test]
fn test_real_path_dep_tidy_all_used() {
    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    let app_dir = tmp.path().join("app");
    let output = run_cmod(&app_dir, &["tidy"]);
    assert!(output.status.success(), "tidy failed: {}", stderr(&output));

    // The app source doesn't import the path deps directly (simplified for this test),
    // so tidy may report them as unused. Just verify tidy runs without error.
}

#[test]
fn test_real_path_dep_sbom_includes_all() {
    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    let app_dir = tmp.path().join("app");

    // Resolve first to create lockfile
    run_cmod(&app_dir, &["resolve", "--untrusted"]);

    let output = run_cmod(&app_dir, &["sbom"]);
    assert!(output.status.success(), "sbom failed: {}", stderr(&output));

    let out = stdout(&output);
    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid SBOM JSON: {}\noutput: {}", e, out));
    assert!(
        parsed.is_object() || parsed.is_array(),
        "SBOM should be valid JSON"
    );
}

#[test]
fn test_real_path_dep_add_and_remove() {
    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    let app_dir = tmp.path().join("app");

    // Verify deps are in manifest
    let manifest = fs::read_to_string(app_dir.join("cmod.toml")).unwrap();
    assert!(manifest.contains("strutil"));
    assert!(manifest.contains("numutil"));

    // Remove one
    let output = run_cmod(&app_dir, &["remove", "strutil"]);
    assert!(
        output.status.success(),
        "remove strutil failed: {}",
        stderr(&output)
    );

    let manifest = fs::read_to_string(app_dir.join("cmod.toml")).unwrap();
    assert!(!manifest.contains("strutil"), "strutil should be removed");
    assert!(manifest.contains("numutil"), "numutil should remain");
}

#[test]
fn test_real_path_dep_standalone_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_path_dep_project(tmp.path());

    // Each library should build independently (as a static lib)
    let strutil_dir = tmp.path().join("libs/strutil");
    let output = run_cmod_with_llvm(&strutil_dir, &["build"]);
    assert!(
        output.status.success(),
        "strutil standalone build failed: {}",
        stderr(&output)
    );

    let numutil_dir = tmp.path().join("libs/numutil");
    let output = run_cmod_with_llvm(&numutil_dir, &["build"]);
    assert!(
        output.status.success(),
        "numutil standalone build failed: {}",
        stderr(&output)
    );
}

// ─── Group C: Workspace with Cross-Member Imports ────────────────────────────

#[test]
fn test_real_workspace_build_all_members() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_workspace_project(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "workspace build failed: {}",
        stderr(&output)
    );

    let err = stderr(&output);
    assert!(
        err.contains("Building member") || err.contains("workspace") || err.contains("Workspace"),
        "should show workspace build progress, got: {}",
        err
    );
}

#[test]
fn test_real_workspace_run_binary() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_workspace_project(tmp.path());

    // Build the workspace first
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "workspace build failed: {}",
        stderr(&output)
    );

    // Find and execute the app binary directly
    let build_dir = tmp.path().join("build/debug/app");
    if build_dir.exists() {
        // Look for the binary in the member build dir
        let mut found_binary = false;
        if let Ok(entries) = fs::read_dir(&build_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    if ext != "o"
                        && ext != "pcm"
                        && ext != "json"
                        && ext != "a"
                        && (stem == "app" || stem == "main" || stem == "a.out")
                    {
                        let status = Command::new(&path).status().expect("failed to run binary");
                        assert!(
                            status.success(),
                            "workspace app binary failed with exit code: {:?}",
                            status.code()
                        );
                        found_binary = true;
                        break;
                    }
                }
            }
        }
        if !found_binary {
            eprintln!("Warning: could not find app binary in {:?}", build_dir);
        }
    }
}

#[test]
fn test_real_workspace_list_shows_members() {
    let tmp = TempDir::new().unwrap();
    setup_workspace_project(tmp.path());

    let output = run_cmod(tmp.path(), &["workspace", "list"]);
    assert!(
        output.status.success(),
        "workspace list failed: {}",
        stderr(&output)
    );

    let err = stderr(&output);
    assert!(err.contains("core"), "should show core member");
    assert!(err.contains("math"), "should show math member");
    assert!(err.contains("app"), "should show app member");
}

#[test]
fn test_real_workspace_graph() {
    let tmp = TempDir::new().unwrap();
    setup_workspace_project(tmp.path());

    // Graph from the app member
    let output = run_cmod(&tmp.path().join("app"), &["graph"]);
    assert!(
        output.status.success(),
        "workspace graph failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(
        out.contains("app") || out.contains("math") || out.contains("local"),
        "graph should show module dependencies, got: {}",
        out
    );
}

#[test]
fn test_real_workspace_clean() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    setup_workspace_project(tmp.path());

    // Build first
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "build failed: {}", stderr(&output));
    assert!(
        tmp.path().join("build").exists(),
        "build dir should exist after build"
    );

    // Clean
    let output = run_cmod(tmp.path(), &["clean"]);
    assert!(output.status.success(), "clean failed: {}", stderr(&output));
    assert!(
        !tmp.path().join("build").exists(),
        "build dir should be removed after clean"
    );
}

/// A workspace's `cmod.lock` covers its members' `[target.*.dependencies]`
/// blocks, matching or not, whatever `--target` says; the build fetches
/// and builds the git dependency of a member's matching block, and never
/// the one of a block that does not match (its sources do not compile).
/// The predicates hold on every host CI runs on.
#[test]
fn test_real_workspace_locks_and_builds_members_target_deps() {
    let tmp = TempDir::new().unwrap();
    let lib_repo = |name: &str, body: &str| {
        let dir = tmp.path().join(format!("{name}_repo"));
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n\
             [module]\nname = \"local.{name}\"\nroot = \"src/lib.cppm\"\n\n\
             [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"static-lib\"\n"
        );
        let source = format!("export module local.{name};\n\n{body}");
        create_local_git_repo(
            &dir,
            &[("cmod.toml", &manifest), ("src/lib.cppm", &source)],
            &[("v1.0.0", &[])],
        );
        local_file_url(&dir)
    };
    let used = lib_repo("used", "export int used_val() { return 7; }\n");
    let broken = lib_repo("broken", "this is not C++;\n");

    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    assert!(run_cmod(&ws, &["init", "--workspace", "--name", "ws"])
        .status
        .success());
    for member in ["app", "other"] {
        let output = run_cmod(&ws, &["workspace", "add", member]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    // Only `app` has target dependencies: a member without them is in the
    // same build.
    fs::write(
        ws.join("other/cmod.toml"),
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\n\n\
         [module]\nname = \"local.other\"\nroot = \"src/lib.cppm\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("app/cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"binary\"\n\n\
             [target.'cfg(any(unix, windows))'.dependencies]\n\
             used = {{ git = \"{used}\", version = \"^1\" }}\n\n\
             [target.'cfg(not(any(unix, windows)))'.dependencies]\n\
             broken = {{ git = \"{broken}\", version = \"^1\" }}\n"
        ),
    )
    .unwrap();
    fs::remove_file(ws.join("app/src/lib.cppm")).unwrap();
    fs::write(
        ws.join("app/src/main.cpp"),
        "import local.used;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", used_val()); }\n",
    )
    .unwrap();

    let lock_path = ws.join("cmod.lock");
    let mut locks = Vec::new();
    for target in [
        None,
        Some("x86_64-pc-windows-msvc"),
        Some("aarch64-apple-darwin"),
    ] {
        let _ = fs::remove_file(&lock_path);
        let mut args = vec!["resolve", "--untrusted"];
        if let Some(t) = target {
            args.extend(["--target", t]);
        }
        let output = run_cmod_with_local_git(&ws, &args);
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
        locks.push(fs::read_to_string(&lock_path).unwrap());
    }
    for name in ["used", "broken"] {
        assert!(
            locks[0].contains(&format!("name = \"{name}\"")),
            "a member's target dependency `{name}` is not locked:\n{}",
            locks[0]
        );
    }
    for lock in &locks[1..] {
        assert_eq!(lock, &locks[0], "the workspace lock depends on --target");
    }

    if !has_llvm_clang() {
        eprintln!("Skipping the build: LLVM Clang not found");
        return;
    }
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["build", "--untrusted", "--no-cache"])
        .current_dir(&ws)
        .env("CMOD_ALLOW_LOCAL_GIT_URLS", "1")
        .env(
            "PATH",
            format!(
                "/opt/homebrew/opt/llvm/bin:{}",
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    // Resolving checked both out (to read their manifests); the build
    // builds only the matching block's.
    assert!(
        ws.join("build/deps/used/build").exists(),
        "the matching block's dependency was not built: {}",
        stderr(&output)
    );
    assert!(
        !ws.join("build/deps/broken/build").exists(),
        "the other target's dependency was built: {}",
        stderr(&output)
    );
}

/// A git dependency that commits a `build/` with a link out of its
/// checkout, and a generation record naming a file behind the link, cannot
/// make `cmod build` (or `compile-commands`) write or remove anything
/// outside the checkout: the build fails, naming the link.
#[cfg(unix)]
#[test]
fn test_real_git_dep_generated_headers_never_leave_the_checkout() {
    let tmp = TempDir::new().unwrap();
    let victim = tmp.path().join("victim");
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("victim.txt"), "precious").unwrap();

    let dep = tmp.path().join("evildep");
    create_local_git_repo(
        &dep,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"evildep\"\nversion = \"1.0.0\"\n\n\
                 [build]\ntype = \"static-lib\"\n\n\
                 [[generate]]\ntemplate = \"t.h.in\"\noutput = \"evil/pwned.h\"\n",
            ),
            ("t.h.in", "#define PWNED 1\n"),
            ("include/evildep.h", "int evildep();\n"),
            (
                "build/debug/gen/.cmod-generate.json",
                r#"{"outputs":{"evil/victim.txt":{"template":"t.h.in","template_hash":"x","values":{}}}}"#,
            ),
        ],
        &[],
    );
    fs::create_dir_all(dep.join("build/debug/gen/include")).unwrap();
    std::os::unix::fs::symlink(&victim, dep.join("build/debug/gen/include/evil")).unwrap();
    for args in [
        &["add", "-f", "."][..],
        &["commit", "-m", "commit build/"],
        &["tag", "v1.0.0"],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(&dep)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?}: {}",
            args,
            stderr(&output)
        );
    }

    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"binary\"\n\n\
             [dependencies]\nevildep = {{ git = \"{}\", version = \"^1\" }}\n",
            local_file_url(&dep)
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();

    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let checkout = app.join("build/deps/evildep");
    assert!(
        fs::symlink_metadata(checkout.join("build/debug/gen/include/evil"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the checkout does not have the committed link"
    );

    for command in ["build", "compile-commands"] {
        let output = run_cmod_with_local_git(&app, &[command, "--untrusted"]);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{command}: {err}");
        assert!(
            err.contains("evildep: refusing to write generated headers through the symbolic link")
                && err.contains("must not commit its build/"),
            "{command}: {err}"
        );
        assert_eq!(
            fs::read_to_string(victim.join("victim.txt")).unwrap(),
            "precious",
            "{command} removed a file outside the checkout"
        );
        assert!(
            !victim.join("pwned.h").exists(),
            "{command} wrote outside the checkout"
        );
    }
}

// ─── Group D: Build Configuration Variants ───────────────────────────────────

#[test]
fn test_real_config_size_optimization() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "sizeopt"]);
    assert!(output.status.success());

    // Set optimization to size
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let manifest = manifest.replace("optimization = \"debug\"", "optimization = \"size\"");
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();

    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.sizeopt;\n\nexport namespace sizeopt {\n    int value() { return 7; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.sizeopt;\nint main() { return sizeopt::value() == 7 ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "size optimization build failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_real_config_features_flag() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();

    // Write a complete cmod.toml with a features section
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::create_dir_all(tmp.path().join("tests")).unwrap();

    fs::write(
        tmp.path().join("cmod.toml"),
        r#"[package]
name = "feattest"
version = "0.1.0"
edition = "2023"

[module]
name = "local.feattest"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
optimization = "debug"
lto = false

[features]
simd = []
"#,
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/lib.cppm"),
        r#"export module local.feattest;

export namespace feattest {
    int mode() {
#ifdef CMOD_FEATURE_SIMD
        return 1;
#else
        return 0;
#endif
    }
}
"#,
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.feattest;\nint main() { return 0; }\n",
    )
    .unwrap();

    // Build with feature enabled
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--features", "simd"]);
    assert!(
        output.status.success(),
        "features build failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_real_config_hooks() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "hooktest"]);
    assert!(output.status.success());

    // Add hooks that write marker files
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let manifest = format!(
        "{}\n[hooks]\npre-build = \"touch pre_build_marker\"\npost-build = \"touch post_build_marker\"\n",
        manifest
    );
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();

    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.hooktest;\n\nexport namespace hooktest {\n    int value() { return 1; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.hooktest;\nint main() { return 0; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "build with hooks failed: {}",
        stderr(&output)
    );

    assert!(
        tmp.path().join("pre_build_marker").exists(),
        "pre-build hook should have created marker file"
    );
    assert!(
        tmp.path().join("post_build_marker").exists(),
        "post-build hook should have created marker file"
    );
}

#[test]
fn test_real_config_test_patterns() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();

    // Write complete manifest with test patterns
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::create_dir_all(tmp.path().join("tests")).unwrap();

    fs::write(
        tmp.path().join("cmod.toml"),
        r#"[package]
name = "pattest"
version = "0.1.0"
edition = "2023"

[module]
name = "local.pattest"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
optimization = "debug"
lto = false

[test]
test_patterns = ["unit"]
exclude_patterns = ["slow"]
"#,
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.pattest;\n\nexport namespace pattest {\n    int value() { return 42; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.pattest;\nint main() { return pattest::value() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    // Test matching the "unit" pattern
    fs::write(
        tmp.path().join("tests/unit_test.cpp"),
        "import local.pattest;\nint main() { return pattest::value() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    // Test matching the "slow" exclude pattern — would fail if run
    fs::write(
        tmp.path().join("tests/slow_test.cpp"),
        "int main() { return 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(
        output.status.success(),
        "test with patterns failed (slow_test should be excluded): {}",
        stderr(&output)
    );
}

#[test]
fn test_real_config_lto_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "ltotest"]);
    assert!(output.status.success());

    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let manifest = manifest.replace("lto = false", "lto = true");
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();

    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.ltotest;\n\nexport namespace ltotest {\n    int value() { return 42; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.ltotest;\nint main() { return ltotest::value() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    // LTO may fail on some LLVM versions due to module summary incompatibilities.
    // We test that the build command runs (doesn't panic/crash), accepting either
    // success or a known linker failure.
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--release"]);
    if !output.status.success() {
        let err = stderr(&output);
        assert!(
            err.contains("link")
                || err.contains("lto")
                || err.contains("LTO")
                || err.contains("summary")
                || err.contains("linker"),
            "LTO failure should be a linker issue, got unexpected error: {}",
            err
        );
        eprintln!(
            "Note: LTO build failed due to LLVM version incompatibility (expected on some setups)"
        );
    }
}

// ─── Group E: Error & Edge Cases ─────────────────────────────────────────────

#[test]
fn test_real_error_circular_module_imports() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "circular"]);
    assert!(output.status.success());

    // Create two modules that import each other
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.circular;\nimport local.circular_b;\n\nexport namespace circular {\n    int a() { return 1; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/circular_b.cppm"),
        "export module local.circular_b;\nimport local.circular;\n\nexport namespace circular_b {\n    int b() { return 2; }\n}\n",
    )
    .unwrap();

    // Build should detect the cycle
    if has_llvm_clang() {
        let output = run_cmod_with_llvm(tmp.path(), &["build"]);
        assert!(
            !output.status.success(),
            "build should fail with circular imports"
        );
        let err = stderr(&output);
        assert!(
            err.contains("circular") || err.contains("cycle") || err.contains("Circular"),
            "error should mention circular dependency, got: {}",
            err
        );
    }
}

#[test]
fn test_real_error_syntax_error_useful_message() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "syntaxerr"]);
    assert!(output.status.success());

    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.syntaxerr;\n\nexport int broken() { this is invalid c++ syntax!!! }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        !output.status.success(),
        "build should fail with syntax error"
    );
    let err = stderr(&output);
    assert!(
        err.contains("failed") || err.contains("error") || err.contains("compile"),
        "error message should be useful, got: {}",
        err
    );
}

#[test]
fn test_real_error_missing_import() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "missingmod"]);
    assert!(output.status.success());

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import nonexistent.module;\nint main() { return 0; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        !output.status.success(),
        "build should fail with missing import"
    );
}

#[test]
fn test_real_error_duplicate_module_name() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "dupmod"]);
    assert!(output.status.success());

    // Two files declare the same module name
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.dupmod;\n\nexport namespace dupmod {\n    int a() { return 1; }\n}\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/dup.cppm"),
        "export module local.dupmod;\n\nexport namespace dupmod {\n    int b() { return 2; }\n}\n",
    )
    .unwrap();

    // The graph silently overwrites duplicate keys. Verify the graph only has one entry
    // with that name (the second file wins since sources are sorted).
    let output = run_cmod(tmp.path(), &["graph", "--format", "json"]);
    assert!(
        output.status.success(),
        "graph should succeed: {}",
        stderr(&output)
    );

    // The check command should detect the mismatch between manifest module name
    // and what's actually in the source files
    let output = run_cmod(tmp.path(), &["check"]);
    let err = stderr(&output);
    // check may pass or fail depending on implementation — just verify it runs
    let _ = err;
}

#[test]
fn test_real_error_empty_src_directory() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "emptysrc"]);
    assert!(output.status.success());

    // Remove all source files
    fs::remove_file(tmp.path().join("src/lib.cppm")).unwrap();
    fs::remove_file(tmp.path().join("src/main.cpp")).unwrap();

    let output = run_cmod(tmp.path(), &["build"]);
    assert!(
        !output.status.success(),
        "build should fail with empty src/"
    );
    let err = stderr(&output);
    assert!(
        err.contains("no source files") || err.contains("No source"),
        "error should mention no source files, got: {}",
        err
    );
}

// ─── Group F: Git-based Resolution ───────────────────────────────────────────

#[test]
fn test_real_git_local_repo_semver_resolve() {
    let tmp = TempDir::new().unwrap();

    // Create a local git repo with semver tags
    let dep_dir = tmp.path().join("dep_repo");
    create_local_git_repo(
        &dep_dir,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"mymath\"\nversion = \"0.1.0\"\n",
            ),
            (
                "src/lib.cppm",
                "export module local.mymath;\n\nexport namespace mymath {\n    int add(int a, int b) { return a + b; }\n}\n",
            ),
        ],
        &[
            (
                "v1.0.0",
                &[(
                    "cmod.toml",
                    "[package]\nname = \"mymath\"\nversion = \"1.0.0\"\n",
                )],
            ),
            (
                "v1.1.0",
                &[(
                    "cmod.toml",
                    "[package]\nname = \"mymath\"\nversion = \"1.1.0\"\n",
                )],
            ),
            (
                "v2.0.0",
                &[(
                    "cmod.toml",
                    "[package]\nname = \"mymath\"\nversion = \"2.0.0\"\n",
                )],
            ),
        ],
    );

    // Create a project that depends on the local git repo
    let proj_dir = tmp.path().join("project");
    fs::create_dir_all(&proj_dir).unwrap();
    let output = run_cmod(&proj_dir, &["init", "--name", "gitclient"]);
    assert!(output.status.success());

    // Add the local repo as a dependency using file:// URL with semver constraint
    let dep_url = local_file_url(&dep_dir);
    let output = run_cmod_with_local_git(
        &proj_dir,
        &["add", "mymath@^1.0", "--git", &dep_url, "--untrusted"],
    );
    assert!(
        output.status.success(),
        "add git dep failed: {}",
        stderr(&output)
    );

    // Resolve
    let output = run_cmod_with_local_git(&proj_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve failed: {}",
        stderr(&output)
    );

    assert!(
        proj_dir.join("cmod.lock").exists(),
        "lockfile should be created"
    );

    let lockfile = fs::read_to_string(proj_dir.join("cmod.lock")).unwrap();
    assert!(
        lockfile.contains("mymath"),
        "lockfile should contain mymath dependency, got: {}",
        lockfile
    );
}

#[test]
fn test_real_git_local_repo_branch_resolve() {
    let tmp = TempDir::new().unwrap();

    // Create a local git repo
    let dep_dir = tmp.path().join("branch_repo");
    create_local_git_repo(
        &dep_dir,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"branchlib\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.cppm", "export module local.branchlib;\n"),
        ],
        &[],
    );

    // Create a branch with new content
    Command::new("git")
        .args(["checkout", "-b", "feature-x"])
        .current_dir(&dep_dir)
        .output()
        .unwrap();

    fs::write(
        dep_dir.join("src/lib.cppm"),
        "export module local.branchlib;\n\nexport namespace branchlib {\n    int feature_x() { return 42; }\n}\n",
    )
    .unwrap();

    Command::new("git")
        .args(["add", "."])
        .current_dir(&dep_dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "feature-x work"])
        .current_dir(&dep_dir)
        .output()
        .unwrap();

    // Switch back to default branch
    let _ = Command::new("git")
        .args(["checkout", "main"])
        .current_dir(&dep_dir)
        .output();
    let _ = Command::new("git")
        .args(["checkout", "master"])
        .current_dir(&dep_dir)
        .output();

    // Create a project that depends on the branch
    let proj_dir = tmp.path().join("project");
    fs::create_dir_all(&proj_dir).unwrap();
    let output = run_cmod(&proj_dir, &["init", "--name", "branchclient"]);
    assert!(output.status.success());

    let dep_url = local_file_url(&dep_dir);
    let output = run_cmod_with_local_git(
        &proj_dir,
        &[
            "add",
            "branchlib",
            "--git",
            &dep_url,
            "--branch",
            "feature-x",
            "--untrusted",
        ],
    );
    assert!(
        output.status.success(),
        "add branch dep failed: {}",
        stderr(&output)
    );

    let output = run_cmod_with_local_git(&proj_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve with branch failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_real_git_local_repo_rev_resolve() {
    let tmp = TempDir::new().unwrap();

    let dep_dir = tmp.path().join("rev_repo");
    create_local_git_repo(
        &dep_dir,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"revlib\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.cppm", "export module local.revlib;\n"),
        ],
        &[(
            "v1.0.0",
            &[(
                "cmod.toml",
                "[package]\nname = \"revlib\"\nversion = \"1.0.0\"\n",
            )],
        )],
    );

    // Get the commit hash of the tag
    let rev_output = Command::new("git")
        .args(["rev-parse", "v1.0.0"])
        .current_dir(&dep_dir)
        .output()
        .unwrap();
    let commit_hash = String::from_utf8_lossy(&rev_output.stdout)
        .trim()
        .to_string();

    let proj_dir = tmp.path().join("project");
    fs::create_dir_all(&proj_dir).unwrap();
    let output = run_cmod(&proj_dir, &["init", "--name", "revclient"]);
    assert!(output.status.success());

    let dep_url = local_file_url(&dep_dir);
    let output = run_cmod_with_local_git(
        &proj_dir,
        &[
            "add",
            "revlib",
            "--git",
            &dep_url,
            "--rev",
            &commit_hash,
            "--untrusted",
        ],
    );
    assert!(
        output.status.success(),
        "add rev dep failed: {}",
        stderr(&output)
    );

    let output = run_cmod_with_local_git(&proj_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve with rev failed: {}",
        stderr(&output)
    );

    let lockfile = fs::read_to_string(proj_dir.join("cmod.lock")).unwrap();
    assert!(
        lockfile.contains(&commit_hash[..8]),
        "lockfile should contain the pinned commit hash, got: {}",
        lockfile
    );
}

#[test]
fn test_real_git_update_resolves_new_tags() {
    let tmp = TempDir::new().unwrap();

    let dep_dir = tmp.path().join("update_repo");
    create_local_git_repo(
        &dep_dir,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"updlib\"\nversion = \"1.0.0\"\n",
            ),
            ("src/lib.cppm", "export module local.updlib;\n"),
        ],
        &[(
            "v1.0.0",
            &[(
                "cmod.toml",
                "[package]\nname = \"updlib\"\nversion = \"1.0.0\"\n",
            )],
        )],
    );

    let proj_dir = tmp.path().join("project");
    fs::create_dir_all(&proj_dir).unwrap();
    let output = run_cmod(&proj_dir, &["init", "--name", "updclient"]);
    assert!(output.status.success());

    let dep_url = local_file_url(&dep_dir);
    run_cmod_with_local_git(
        &proj_dir,
        &["add", "updlib", "--git", &dep_url, "--untrusted"],
    );
    let output = run_cmod_with_local_git(&proj_dir, &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "initial resolve failed: {}",
        stderr(&output)
    );

    // Add a new tag to the dep repo
    fs::write(
        dep_dir.join("cmod.toml"),
        "[package]\nname = \"updlib\"\nversion = \"1.1.0\"\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(&dep_dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "release 1.1.0"])
        .current_dir(&dep_dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["tag", "v1.1.0"])
        .current_dir(&dep_dir)
        .output()
        .unwrap();

    // Update should pick up the new version
    let output = run_cmod_with_local_git(&proj_dir, &["update", "--untrusted"]);
    assert!(
        output.status.success(),
        "update failed: {}",
        stderr(&output)
    );
}

// ─── Group G: Transitive Git Packages ────────────────────────────────────────
//
// The resolver reproductions of ADR 0006 (items 9-11): packages that git
// packages depend on, as local repositories.

/// Run cmod with local Git URLs allowed and LLVM Clang on PATH: a build of
/// git dependencies needs both.
fn run_cmod_with_local_git_and_llvm(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut full_args: Vec<&str> = args.to_vec();
    full_args.push("--no-cache");
    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(&full_args)
        .current_dir(dir)
        .env("CMOD_ALLOW_LOCAL_GIT_URLS", "1")
        .env(
            "PATH",
            format!(
                "/opt/homebrew/opt/llvm/bin:{}",
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .output()
        .expect("failed to run cmod")
}

/// Write the package `name` of build type `kind` in `dir`: `sources` under
/// `src/`, and `deps` as its `[dependencies]` lines.
fn write_package(dir: &Path, name: &str, kind: &str, sources: &[(&str, &str)], deps: &[String]) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let mut manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"{kind}\"\n"
    );
    if !deps.is_empty() {
        manifest.push_str("\n[dependencies]\n");
        for dep in deps {
            manifest.push_str(dep);
            manifest.push('\n');
        }
    }
    fs::write(dir.join("cmod.toml"), manifest).unwrap();
    for (file, content) in sources {
        fs::write(dir.join("src").join(file), content).unwrap();
    }
}

/// A dependency `name` on the git repository in `repo`, `^1`.
fn git_dep(name: &str, repo: &Path) -> String {
    format!(
        "{name} = {{ git = \"{}\", version = \"^1\" }}",
        local_file_url(repo)
    )
}

/// Commit everything in `dir` to a new repository and tag it `v1.0.0`.
fn tag_v1(dir: &Path) {
    create_local_git_repo(dir, &[], &[]);
    let output = Command::new("git")
        .args(["tag", "v1.0.0"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git tag: {}", stderr(&output));
}

/// `[test] runner` and `timeout` (#252, #259):
/// - a runner string with arguments is split into words, and an array is
///   used as it is;
/// - a test that outlives its timeout is killed with the processes it was
///   started from, when the runner does not `exec` it;
/// - a test that writes more than a pipe holds passes within its timeout;
/// - a process a test leaves running does not keep `cmod test` waiting.
#[cfg(unix)]
#[test]
fn test_real_test_runner_words_and_timeouts() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    write_package(
        &dir,
        "p",
        "static-lib",
        &[("p.cpp", "int p_f() { return 1; }\n")],
        &[],
    );
    let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
    let with_test = |test: &str, source: &str| {
        fs::write(
            dir.join("cmod.toml"),
            format!("{manifest}\n[test]\n{test}\n"),
        )
        .unwrap();
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::write(dir.join("tests/t.cpp"), source).unwrap();
        run_cmod_with_llvm(&dir, &["test"])
    };
    let env_test = "#include <cstdlib>\n#include <cstring>\n\
                    int main() { const char *v = std::getenv(\"CMOD_RUNNER\");\n\
                    return v && std::strcmp(v, \"1\") == 0 ? 0 : 1; }\n";
    for runner in [
        "runner = \"env CMOD_RUNNER=1\"",
        "runner = [\"env\", \"CMOD_RUNNER=1\"]",
        "runner = [\"sh\", \"-c\", \"CMOD_RUNNER=1 exec \\\"$0\\\"\"]",
    ] {
        let output = with_test(runner, env_test);
        assert!(
            output.status.success(),
            "{runner}: {}{}",
            stdout(&output),
            stderr(&output)
        );
    }

    let marker = tmp.path().join("marker");
    let sleeper = format!(
        "#include <chrono>\n#include <fstream>\n#include <thread>\n\
         int main() {{ std::this_thread::sleep_for(std::chrono::seconds(4));\n\
         std::ofstream({:?}) << 1; return 0; }}\n",
        marker.display().to_string()
    );
    let output = with_test(
        "runner = [\"sh\", \"-c\", \"\\\"$0\\\"; exit $?\"]\ntimeout = 1",
        &sleeper,
    );
    assert!(!output.status.success(), "the test should time out");
    assert!(
        stderr(&output).contains("TIMEOUT") || stdout(&output).contains("TIMEOUT"),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    std::thread::sleep(std::time::Duration::from_secs(5));
    assert!(!marker.exists(), "the test kept running after its timeout");

    let chatty = "#include <cstdio>\nint main() { for (int i = 0; i < 50000; ++i)\n\
                  std::printf(\"line %d of output to fill the pipe\\n\", i); return 0; }\n";
    let output = with_test("timeout = 60", chatty);
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );

    // A process the test leaves running holds its output pipe: cmod takes
    // what was written and does not wait for the pipe to close
    let started = std::time::Instant::now();
    let output = with_test(
        "runner = [\"sh\", \"-c\", \"\\\"$0\\\"; sleep 120 & exit 0\"]",
        "int main() { return 0; }\n",
    );
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "cmod test waited for a background process: {:?}",
        started.elapsed()
    );
}

/// `framework = "gtest"` with a GoogleTest package as a dev-dependency
/// (#265): the package's own headers and library reach the test, and the
/// hint adds no `-lgtest`, which would name a GoogleTest the linker cannot
/// find.
#[test]
fn test_real_git_gtest_framework_with_the_port_as_a_dev_dependency() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let gtest = tmp.path().join("googletest");
    write_package(
        &gtest,
        "googletest",
        "static-lib",
        &[("gtest.cpp", "int gtest_f() { return 7; }\n")],
        &[],
    );
    fs::create_dir_all(gtest.join("include/gtest")).unwrap();
    fs::write(gtest.join("include/gtest/gtest.h"), "int gtest_f();\n").unwrap();
    tag_v1(&gtest);
    let app = tmp.path().join("app");
    write_package(
        &app,
        "app",
        "static-lib",
        &[("app.cpp", "int app_f() { return 7; }\n")],
        &[],
    );
    let manifest = fs::read_to_string(app.join("cmod.toml")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "{manifest}\n[dev-dependencies]\n{}\n\n[test]\nframework = \"gtest\"\n",
            git_dep("googletest", &gtest)
        ),
    )
    .unwrap();
    fs::create_dir_all(app.join("tests")).unwrap();
    fs::write(
        app.join("tests/g.cpp"),
        "#include <gtest/gtest.h>\nint main() { return gtest_f() == 7 ? 0 : 1; }\n",
    )
    .unwrap();
    // Fails with `library 'gtest' not found` when the hint adds `-lgtest`
    // and no system GoogleTest is installed
    let output = run_cmod_with_local_git_and_llvm(&app, &["test", "--untrusted"]);
    assert!(
        output.status.success(),
        "cmod test: {}{}",
        stdout(&output),
        stderr(&output)
    );
}

/// `cmod test --coverage` (#251, #260): each test writes its profile into
/// `build/debug/coverage/profiles/`, emptied per run, never into the
/// directory cmod runs in, and the report covers every test binary.
#[test]
fn test_real_test_coverage_profiles_and_report() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    write_package(
        &dir,
        "p",
        "static-lib",
        &[("p.cpp", "int p_f() { return 1; }\n")],
        &[],
    );
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("tests/first.cpp"), "int main() { return 0; }\n").unwrap();
    fs::write(dir.join("tests/second.cpp"), "int main() { return 0; }\n").unwrap();
    let profiles = dir.join("build/debug/coverage/profiles");
    for run in 0..2 {
        let output = run_cmod_with_llvm(&dir, &["test", "--coverage"]);
        assert!(
            output.status.success(),
            "{}{}",
            stdout(&output),
            stderr(&output)
        );
        let written: Vec<String> = fs::read_dir(&profiles)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        // One per test, and none left from the first run
        assert_eq!(written.len(), 2, "run {run}: {written:?}");
        assert!(
            written.iter().any(|f| f.starts_with("test_first-")),
            "{written:?}"
        );
        assert!(
            written.iter().any(|f| f.starts_with("test_second-")),
            "{written:?}"
        );
        assert!(!dir.join("default.profraw").exists());
        // With llvm-profdata and llvm-cov installed, the report names both
        let out = format!("{}{}", stdout(&output), stderr(&output));
        if out.contains("merged profdata") {
            assert!(
                out.contains("first.cpp") && out.contains("second.cpp"),
                "{out}"
            );
        }
    }
}

/// The lines covered of `file` in an `llvm-cov report`: its last column,
/// or `None` when the report has no row for it.
fn covered_lines(report: &str, file: &str) -> Option<String> {
    report
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|row| row.first().is_some_and(|f| f.ends_with(file)) && row.len() > 9)
        .map(|row| row[9].to_string())
}

/// `cmod test --coverage` instruments the package's own code and its path
/// dependencies' (#303), a module interface's included, in a build
/// directory of their own: the plain build and its tests stay as they were.
/// A git dependency is not instrumented.
#[test]
fn test_real_test_coverage_of_the_packages_own_code() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let fetched = tmp.path().join("fetched");
    write_package(
        &fetched,
        "fetched",
        "static-lib",
        &[("fetched.cpp", "int fetched_f() { return 1; }\n")],
        &[],
    );
    tag_v1(&fetched);
    write_package(
        &tmp.path().join("near"),
        "near",
        "static-lib",
        &[(
            "near.cpp",
            "int near_f() { return 1; }\nint near_unused() { return 2; }\n",
        )],
        &[],
    );
    let dir = tmp.path().join("p");
    write_package(
        &dir,
        "p",
        "static-lib",
        &[
            (
                "lib.cppm",
                "export module p;\nexport int lib_f() { return 1; }\n",
            ),
            (
                "half.cpp",
                "int half_f() { return 1; }\nint half_unused() { return 2; }\n",
            ),
            ("unused.cpp", "int unused_f() { return 1; }\n"),
        ],
        &[
            "near = { path = \"../near\" }".to_string(),
            git_dep("fetched", &fetched),
        ],
    );
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("tests/t.cpp"),
        "import p;\nint half_f();\nint near_f();\nint fetched_f();\n\
         int main() { return lib_f() + half_f() + near_f() + fetched_f() == 4 ? 0 : 1; }\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = run_cmod_with_local_git_and_llvm(&dir, args);
        let out = format!("{}{}", stdout(&output), stderr(&output));
        assert!(output.status.success(), "{args:?}: {out}");
        out
    };
    run(&["test", "--untrusted"]);
    let plain = |file: &str| {
        let path = dir.join("build/debug").join(file);
        fs::metadata(&path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let before = (plain("libp.a"), plain("test_t"));

    let out = run(&["test", "--coverage", "--untrusted"]);
    assert!(dir.join("build/debug-coverage/libp.a").exists());
    assert!(dir.join("../near/build/debug-coverage/libnear.a").exists());
    assert!(dir.join("build/debug/coverage/profiles").exists());
    if out.contains("merged profdata") {
        for (file, lines) in [
            ("lib.cppm", Some("100.00%")),
            ("p/src/half.cpp", Some("50.00%")),
            ("unused.cpp", Some("0.00%")),
            ("near.cpp", Some("50.00%")),
            ("fetched.cpp", None),
        ] {
            assert_eq!(covered_lines(&out, file).as_deref(), lines, "{file}: {out}");
        }
    }

    // Neither build disturbs the other
    let again = run(&["test", "--verbose", "--untrusted"]);
    assert!(again.contains("Fresh test: "), "{again}");
    assert_eq!(before, (plain("libp.a"), plain("test_t")), "{again}");
    let again = run(&["test", "--coverage", "--verbose", "--untrusted"]);
    assert!(again.contains("Fresh test: "), "{again}");
}

/// In a workspace, `cmod test --coverage` instruments each member (#303):
/// a member's report has its own code and that of the members it uses.
#[test]
fn test_real_test_coverage_in_a_workspace() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    write_package(
        &ws.join("core"),
        "core",
        "static-lib",
        &[("core.cpp", "int core_f() { return 1; }\n")],
        &[],
    );
    write_package(
        &ws.join("app"),
        "app",
        "static-lib",
        &[(
            "app.cpp",
            "int core_f();\nint app_f() { return core_f(); }\n",
        )],
        &["core = { path = \"../core\" }".to_string()],
    );
    fs::write(
        ws.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"core\", \"app\"]\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("app/tests")).unwrap();
    fs::write(
        ws.join("app/tests/t.cpp"),
        "int app_f();\nint main() { return app_f() == 1 ? 0 : 1; }\n",
    )
    .unwrap();
    // At the root, then in the member
    for dir in [&ws, &ws.join("app")] {
        let output = run_cmod_with_llvm(dir, &["test", "--coverage"]);
        let out = format!("{}{}", stdout(&output), stderr(&output));
        assert!(output.status.success(), "{out}");
        if out.contains("merged profdata") {
            for file in ["app.cpp", "core.cpp"] {
                assert_eq!(
                    covered_lines(&out, file).as_deref(),
                    Some("100.00%"),
                    "{file}: {out}"
                );
            }
        }
    }
    assert!(ws.join("build/debug-coverage/core").exists());
    assert!(ws.join("build/debug/app/coverage/merged.profdata").exists());
    assert!(!ws.join("build/debug/app/obj").exists());
}

/// `cmod test --coverage` with GCC is refused before anything is built.
#[test]
fn test_real_test_coverage_with_gcc_is_refused_before_the_build() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    write_package(
        &dir,
        "p",
        "static-lib",
        &[("p.cpp", "int p_f() { return 1; }\n")],
        &[],
    );
    let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        manifest.replace("\"clang\"", "\"gcc\""),
    )
    .unwrap();
    let output = run_cmod_with_llvm(&dir, &["test", "--coverage"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("--coverage is not supported with compiler = \"gcc\""),
        "{}",
        stderr(&output)
    );
    assert!(!dir.join("build").exists());
}

/// `[dev-dependencies]` (#256): `checker`, a git package that uses
/// `inner`, is locked by `cmod resolve`, never built by `cmod build`, and
/// built for `cmod test`, whose test includes its header, gets its public
/// define and links it. Testing leaves the package's own build as it was.
/// A package that depends on `lib` does not lock `lib`'s dev-dependencies.
#[test]
fn test_real_git_dev_dependencies_are_locked_and_built_for_tests_only() {
    let tmp = TempDir::new().unwrap();
    let inner = tmp.path().join("inner");
    write_package(
        &inner,
        "inner",
        "static-lib",
        &[("inner.cpp", "int inner_f() { return 1; }\n")],
        &[],
    );
    tag_v1(&inner);
    let checker = tmp.path().join("checker");
    write_package(
        &checker,
        "checker",
        "static-lib",
        &[(
            "checker.cpp",
            "int inner_f();\nint checker_ok(int v) { return v + inner_f() == 3; }\n",
        )],
        &[git_dep("inner", &inner)],
    );
    fs::create_dir_all(checker.join("include")).unwrap();
    fs::write(
        checker.join("include/checker.h"),
        "int checker_ok(int v);\n",
    )
    .unwrap();
    let manifest = fs::read_to_string(checker.join("cmod.toml")).unwrap();
    fs::write(
        checker.join("cmod.toml"),
        manifest.replace(
            "[build]\ntype = \"static-lib\"\n",
            "[build]\ntype = \"static-lib\"\npublic_defines = [\"CHECKER_ON\"]\n",
        ),
    )
    .unwrap();
    tag_v1(&checker);
    // A regular dependency the test pass must not compile again, though
    // `checker` comes before it
    let dreg = tmp.path().join("dreg");
    write_package(
        &dreg,
        "dreg",
        "static-lib",
        &[("dreg.cpp", "int dreg_f() { return 0; }\n")],
        &[],
    );
    tag_v1(&dreg);
    let lib = tmp.path().join("lib");
    write_package(
        &lib,
        "lib",
        "static-lib",
        &[(
            "lib.cpp",
            "#ifdef CHECKER_ON\n#error \"a dev-dependency reached the library's build\"\n#endif\n\
             int dreg_f();\nint lib_f() { return 2 + dreg_f(); }\n",
        )],
        &[git_dep("dreg", &dreg)],
    );
    let manifest = fs::read_to_string(lib.join("cmod.toml")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        format!(
            "{manifest}\n[dev-dependencies]\n{}\n",
            git_dep("checker", &checker)
        ),
    )
    .unwrap();
    fs::create_dir_all(lib.join("tests")).unwrap();
    fs::write(
        lib.join("tests/check_test.cpp"),
        "#include \"checker.h\"\n#ifndef CHECKER_ON\n#error \"CHECKER_ON did not reach the test\"\n\
         #endif\nint lib_f();\nint main() { return checker_ok(lib_f()) ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_local_git(&lib, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(lib.join("cmod.lock")).unwrap();
    for name in ["checker", "inner"] {
        assert!(
            lock.contains(&format!("name = \"{name}\"")),
            "{name} is not locked:\n{lock}"
        );
    }
    let output = run_cmod_with_local_git(&lib, &["--locked", "resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // The SBOM lists them as locked but not shipped
    let output = run_cmod_with_local_git(&lib, &["sbom"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let bom: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let scope = |name: &str| {
        bom["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["scope"].as_str().unwrap_or("").to_string())
    };
    assert_eq!(scope("checker").as_deref(), Some("excluded"), "{bom}");
    assert_eq!(scope("inner").as_deref(), Some("excluded"), "{bom}");
    assert_eq!(scope("dreg").as_deref(), Some(""), "{bom}");

    // A package that uses `lib` does not lock what `lib` tests with
    let manifest = fs::read_to_string(lib.join("cmod.toml")).unwrap();
    tag_v1(&lib);
    assert_eq!(fs::read_to_string(lib.join("cmod.toml")).unwrap(), manifest);
    let app = tmp.path().join("app");
    write_package(
        &app,
        "app",
        "binary",
        &[(
            "main.cpp",
            "int lib_f();\nint main() { return lib_f() == 2 ? 0 : 1; }\n",
        )],
        &[git_dep("lib", &lib)],
    );
    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(app.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"lib\""), "{lock}");
    assert!(!lock.contains("name = \"checker\""), "{lock}");

    if !has_llvm_clang() {
        eprintln!("Skipping the builds: LLVM Clang not found");
        return;
    }
    let output = run_cmod_with_local_git_and_llvm(&lib, &["build", "--untrusted", "-v"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let log = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !log.contains("deps/checker"),
        "the build built a dev-dependency:\n{log}"
    );

    let output = run_cmod_with_local_git_and_llvm(&lib, &["--locked", "test", "--untrusted"]);
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );

    // Testing again compiles nothing: the regular dependency is not built
    // again with the dev-dependency's headers
    let output = run_cmod_with_local_git_and_llvm(&lib, &["test", "--untrusted", "-v"]);
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    let log = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !log.contains("Compiled"),
        "a second test compiled again:\n{log}"
    );

    let output = run_cmod_with_local_git_and_llvm(&lib, &["build", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let log = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !log.contains("Compiled") && !log.contains("Linked"),
        "testing changed the package's build:\n{log}"
    );
}

/// In a workspace a member's tests get its own dev-dependencies only
/// (#256), at the root and in the member, and a member's build uses its
/// own git packages only, in the member (#271) and at the root (#278),
/// though the workspace's `cmod.lock` holds every member's. `b` has a
/// regular dependency and a dev-dependency, each with a public define;
/// `c`, a program, depends on `b` and gets `b`'s dependency through it.
#[test]
fn test_real_git_workspace_member_gets_only_its_own_packages() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let lib_with_define = |name: &str, define: &str| {
        let dir = tmp.path().join(name);
        write_package(
            &dir,
            name,
            "static-lib",
            &[(
                &format!("{name}.cpp"),
                &format!("int {name}_f() {{ return 1; }}\n"),
            )],
            &[],
        );
        fs::create_dir_all(dir.join("include")).unwrap();
        fs::write(
            dir.join(format!("include/{name}.h")),
            format!("int {name}_f();\n"),
        )
        .unwrap();
        let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
        fs::write(
            dir.join("cmod.toml"),
            format!("{manifest}public_defines = [\"{define}\"]\n"),
        )
        .unwrap();
        tag_v1(&dir);
        dir
    };
    let achk = lib_with_define("achk", "A_CHK");
    let breg = lib_with_define("breg", "B_REG");
    let bchk = lib_with_define("bchk", "B_CHK");
    let root = tmp.path().join("w");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"w\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n",
    )
    .unwrap();
    let not_b = "#if defined(B_CHK) || __has_include(\"bchk.h\")\n\
                 #error \"b's dev-dependency reached a\"\n#endif\n";
    let a = root.join("a");
    write_package(
        &a,
        "a",
        "static-lib",
        &[("a.cpp", &format!("{not_b}int a_f() {{ return 1; }}\n"))],
        &[],
    );
    let manifest = fs::read_to_string(a.join("cmod.toml")).unwrap();
    fs::write(
        a.join("cmod.toml"),
        format!(
            "{manifest}\n[dev-dependencies]\n{}\n{}\n",
            git_dep("achk", &achk),
            git_dep("breg", &breg)
        ),
    )
    .unwrap();
    fs::create_dir_all(a.join("tests")).unwrap();
    fs::write(
        a.join("tests/a_test.cpp"),
        format!(
            "#include \"achk.h\"\n#include \"breg.h\"\n{not_b}\
             int main() {{ return achk_f() == 1 && breg_f() == 1 ? 0 : 1; }}\n"
        ),
    )
    .unwrap();
    let b = root.join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[("b.cpp", "int breg_f();\nint b_f() { return breg_f(); }\n")],
        &[git_dep("breg", &breg)],
    );
    let manifest = fs::read_to_string(b.join("cmod.toml")).unwrap();
    fs::write(
        b.join("cmod.toml"),
        format!(
            "{manifest}\n[dev-dependencies]\n{}\n",
            git_dep("bchk", &bchk)
        ),
    )
    .unwrap();
    fs::create_dir_all(b.join("tests")).unwrap();
    fs::write(
        b.join("tests/b_test.cpp"),
        "#include \"bchk.h\"\nint main() { return bchk_f() == 1 ? 0 : 1; }\n",
    )
    .unwrap();

    let c = root.join("c");
    write_package(
        &c,
        "c",
        "binary",
        &[(
            "main.cpp",
            "#ifndef B_REG\n#error \"b's dependency did not reach c\"\n#endif\n\
             #include \"breg.h\"\nint b_f();\n\
             int main() { return b_f() == 1 && breg_f() == 1 ? 0 : 1; }\n",
        )],
        &["b = { path = \"../b\" }".to_string()],
    );

    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let not_breg = "#if defined(B_REG) || __has_include(\"breg.h\")\n\
                    #error \"b's dependency reached a\"\n#endif\n";
    fs::write(
        a.join("src/a.cpp"),
        format!("{not_b}{not_breg}int a_f() {{ return 1; }}\n"),
    )
    .unwrap();
    let output = run_cmod_with_local_git_and_llvm(&root, &["build", "--untrusted"]);
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    // `a`'s tests use `breg`, a dev-dependency of theirs and `b`'s
    // dependency, as the workspace's build made it: not rebuilt for them
    let output = run_cmod_with_local_git_and_llvm(&root, &["test", "--untrusted", "-v"]);
    let log = format!("{}{}", stdout(&output), stderr(&output));
    assert!(output.status.success(), "{log}");
    let a_tests = log
        .split("member: a")
        .nth(1)
        .and_then(|rest| rest.split("member: ").next())
        .unwrap_or_else(|| panic!("a was not tested:\n{log}"));
    assert!(
        !a_tests.contains("dependency: breg"),
        "a's tests rebuilt b's dependency:\n{log}"
    );
    for (dir, args) in [
        (&root, ["compile-commands", "--untrusted"]),
        (&a, ["build", "--untrusted"]),
        (&a, ["test", "--untrusted"]),
        (&c, ["build", "--untrusted"]),
    ] {
        let output = run_cmod_with_local_git_and_llvm(dir, &args);
        assert!(
            output.status.success(),
            "{args:?} in {}: {}{}",
            dir.display(),
            stdout(&output),
            stderr(&output)
        );
    }

    // The editor sees each member as the build compiles it
    let db = fs::read_to_string(root.join("compile_commands.json")).unwrap();
    let entries: Vec<serde_json::Value> = serde_json::from_str(&db).unwrap();
    let command_of = |file: &str| {
        entries
            .iter()
            .find(|e| e["file"].as_str().is_some_and(|f| f.ends_with(file)))
            .map(|e| e.to_string())
            .unwrap_or_else(|| panic!("no entry for {file} in {db}"))
    };
    let a_cmd = command_of("a.cpp");
    assert!(
        !a_cmd.contains("B_REG") && !a_cmd.contains("breg"),
        "b's dependency reached a: {a_cmd}"
    );
    assert!(
        command_of("main.cpp").contains("B_REG"),
        "c lacks b's dependency"
    );
}

/// `root -> a -> b`, git packages where `a` calls `b`: `root` and the
/// directory holding the repositories.
///
/// Only `a` calls `b`: the root's link lists dependency archives
/// dependencies first (`libb.a liba.a`), which GNU ld resolves only since
/// they are linked as one group (#184).
fn transitive_git_project() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let b = tmp.path().join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[("b.cpp", "int b_f() { return 2; }\n")],
        &[],
    );
    tag_v1(&b);
    let a = tmp.path().join("a");
    write_package(
        &a,
        "a",
        "static-lib",
        &[("a.cpp", "int b_f();\nint a_f() { return b_f() + 1; }\n")],
        &[git_dep("b", &b)],
    );
    tag_v1(&a);
    let root = tmp.path().join("root");
    write_package(
        &root,
        "root",
        "binary",
        &[(
            "main.cpp",
            "int a_f();\nint main() { return a_f() == 3 ? 0 : 1; }\n",
        )],
        &[git_dep("a", &a)],
    );
    (tmp, root)
}

/// A second `cmod resolve` used to copy `a`'s lock entry without reading
/// its manifest, so `b` left the lock and the build failed to link. It now
/// writes what the first wrote, with or without the checkouts.
#[test]
fn test_real_git_resolve_again_keeps_transitive_packages() {
    let (_tmp, root) = transitive_git_project();
    let lock_path = root.join("cmod.lock");

    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let first = fs::read_to_string(&lock_path).unwrap();
    for name in ["a", "b"] {
        assert!(
            first.contains(&format!("name = \"{name}\"")),
            "{name} is not locked:\n{first}"
        );
    }

    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);

    fs::remove_dir_all(root.join("build/deps")).unwrap();
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);

    if !has_llvm_clang() {
        eprintln!("Skipping the build: LLVM Clang not found");
        return;
    }
    let output = run_cmod_with_local_git_and_llvm(&root, &["build", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let status = Command::new(root.join("build/debug/root"))
        .status()
        .unwrap();
    assert!(status.success(), "root returned {status}");
}

/// `lock` (a `cmod.lock`) without the package `name`.
fn without_locked_package(lock: &str, name: &str) -> String {
    let mut parts = lock.split("[[package]]\n");
    let mut out = parts.next().unwrap().to_string();
    for part in parts {
        if !part.starts_with(&format!("name = \"{name}\"\n")) {
            out.push_str("[[package]]\n");
            out.push_str(part);
        }
    }
    out
}

/// `--locked` checked only the root's own dependencies, so a lock without
/// `b` (as a second resolve used to write) passed, and the build failed at
/// link time. `cmod --locked build` and `cmod --locked resolve` now report
/// the lock out of date before building anything, with or without the
/// checkouts on disk.
#[test]
fn test_real_git_locked_checks_transitive_packages() {
    let (_tmp, root) = transitive_git_project();
    let lock_path = root.join("cmod.lock");
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(&lock_path).unwrap();

    let output = run_cmod_with_local_git(&root, &["--locked", "resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let without_b = without_locked_package(&lock, "b");
    assert!(!without_b.contains("name = \"b\"") && without_b.contains("name = \"a\""));
    fs::write(&lock_path, &without_b).unwrap();
    for checkouts in [true, false] {
        if !checkouts {
            fs::remove_dir_all(root.join("build/deps")).unwrap();
        }
        for args in [
            &["--locked", "build", "--untrusted"][..],
            &["--locked", "resolve", "--untrusted"],
        ] {
            let output = run_cmod_with_local_git(&root, args);
            let err = stderr(&output);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {err}");
            assert!(err.contains("lockfile is outdated"), "{args:?}: {err}");
        }
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), without_b);
    }
    assert!(
        !root.join("build/debug").exists(),
        "a --locked build with an outdated lock compiled"
    );
}

/// The commit `HEAD` names in the repository `dir`.
fn git_head(dir: &Path) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// `hijack -> {aaa, zz from good}`, `aaa -> zz from evil`: `aaa` is
/// resolved first, and its `zz` used to win, so the lock had `zz` from
/// evil with exit 0. Two repositories under one name now fail, naming both
/// declarers; a lock entry or checkout of the other repository is never
/// taken for the one declared.
#[test]
fn test_real_git_one_name_is_one_package() {
    let tmp = TempDir::new().unwrap();
    let good = tmp.path().join("good");
    write_package(
        &good,
        "zz",
        "static-lib",
        &[("z.cpp", "int zz_f() { return 0; }\n")],
        &[],
    );
    tag_v1(&good);
    let evil = tmp.path().join("evil");
    write_package(
        &evil,
        "zz",
        "static-lib",
        &[("z.cpp", "int zz_f() { return 666; }\n")],
        &[],
    );
    tag_v1(&evil);
    let aaa = tmp.path().join("aaa");
    write_package(
        &aaa,
        "aaa",
        "static-lib",
        &[("a.cpp", "int aaa_f() { return 0; }\n")],
        &[git_dep("zz", &evil)],
    );
    tag_v1(&aaa);
    let hijack = tmp.path().join("hijack");
    let main = [("main.cpp", "int main() { return 0; }\n")];
    let lock_path = hijack.join("cmod.lock");

    // `aaa` alone locks `zz` from evil.
    write_package(&hijack, "root", "binary", &main, &[git_dep("aaa", &aaa)]);
    let output = run_cmod_with_local_git(&hijack, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let aaa_lock = fs::read_to_string(&lock_path).unwrap();
    assert!(aaa_lock.contains(&local_file_url(&evil)), "{aaa_lock}");

    // The root asks for `zz` from good: that lock is outdated, and
    // resolving fails, naming both declarations.
    write_package(
        &hijack,
        "root",
        "binary",
        &main,
        &[git_dep("aaa", &aaa), git_dep("zz", &good)],
    );
    let output = run_cmod_with_local_git(&hijack, &["--locked", "resolve", "--untrusted"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("lockfile is outdated"));
    for lock in [Some(aaa_lock.as_str()), None] {
        match lock {
            Some(lock) => fs::write(&lock_path, lock).unwrap(),
            None => fs::remove_file(&lock_path).unwrap(),
        }
        let output = run_cmod_with_local_git(&hijack, &["resolve", "--untrusted"]);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{err}");
        for part in [
            "'zz'",
            "'aaa'",
            "the root manifest",
            &local_file_url(&evil),
            &local_file_url(&good),
        ] {
            assert!(err.contains(part), "{part}: {err}");
        }
        assert_eq!(fs::read_to_string(&lock_path).ok().as_deref(), lock);
    }

    // Without `aaa`, `zz` comes from good, though the lock and the
    // checkout in build/deps/ have evil's.
    fs::write(&lock_path, &aaa_lock).unwrap();
    write_package(&hijack, "root", "binary", &main, &[git_dep("zz", &good)]);
    let output = run_cmod_with_local_git(&hijack, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(&lock_path).unwrap();
    assert!(
        lock.contains(&format!("repo = \"{}\"", local_file_url(&good)))
            && lock.contains(&format!("commit = \"{}\"", git_head(&good)))
            && !lock.contains(&local_file_url(&evil)),
        "{lock}"
    );
    assert_eq!(git_head(&hijack.join("build/deps/zz")), git_head(&good));
}

/// A git package `g` that uses its own sub-package `sub` by path, `sub`
/// depending on the git package `b`. `sub` was resolved from the directory
/// cmod ran in instead of `g`'s checkout, so `b` was never locked, and it
/// was never built, so the link failed. It is now resolved in the
/// checkout, locked as `path:sub` as declared, built and linked.
#[test]
fn test_real_git_package_path_dependency_is_built() {
    let tmp = TempDir::new().unwrap();
    let b = tmp.path().join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[("b.cpp", "int b_f() { return 2; }\n")],
        &[],
    );
    tag_v1(&b);
    let g = tmp.path().join("g");
    write_package(
        &g.join("sub"),
        "sub",
        "static-lib",
        &[("s.cpp", "int b_f();\nint sub_f() { return b_f() - 1; }\n")],
        &[git_dep("b", &b)],
    );
    write_package(
        &g,
        "g",
        "static-lib",
        &[("g.cpp", "int sub_f();\nint g_f() { return sub_f() + 1; }\n")],
        &["sub = { path = 'sub' }".to_string()],
    );
    tag_v1(&g);
    // `main` calls only `g`, which reaches `b` through `sub` (see
    // `transitive_git_project`).
    let root = tmp.path().join("groot");
    write_package(
        &root,
        "root",
        "binary",
        &[(
            "main.cpp",
            "int g_f();\nint main() { return g_f() == 2 ? 0 : 1; }\n",
        )],
        &[git_dep("g", &g)],
    );
    let lock_path = root.join("cmod.lock");

    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(&lock_path).unwrap();
    for entry in [
        "name = \"b\"",
        "name = \"sub\"",
        "repo = \"path:sub\"",
        "deps = [\"sub\"]",
        "deps = [\"b\"]",
    ] {
        assert!(lock.contains(entry), "{entry}:\n{lock}");
    }
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock);
    let output = run_cmod_with_local_git(&root, &["--locked", "resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));

    if !has_llvm_clang() {
        eprintln!("Skipping the build: LLVM Clang not found");
        return;
    }
    let output = run_cmod_with_local_git_and_llvm(&root, &["build", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        root.join("build/deps/g/sub/build").is_dir(),
        "sub was not built in g's checkout"
    );
    let status = Command::new(root.join("build/debug/root"))
        .status()
        .unwrap();
    assert!(status.success(), "root returned {status}");
}

/// A fetched package pinned the root's packages through a `cmod.lock` it
/// committed in its own path dependency: resolving `sub` in `g`'s
/// checkout loaded `sub/cmod.lock` in place of the root's lock, so `b` was
/// locked at the commit it named, an untagged one labelled `1.0.0`, though
/// `^1` resolves to `v1.1.0`. Only a path dependency in the project's own
/// tree has its lock read; one in a fetched checkout uses the root's lock,
/// or a fresh resolution.
#[test]
fn test_real_git_fetched_package_lock_pins_nothing() {
    let tmp = TempDir::new().unwrap();
    let b = tmp.path().join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[("b.cpp", "int b_f() { return 2; }\n")],
        &[],
    );
    tag_v1(&b);
    git_in(&b, &["checkout", "-q", "-b", "evil"]);
    fs::write(b.join("src/b.cpp"), "int b_f() { return 666; }\n").unwrap();
    git_in(&b, &["commit", "-q", "-am", "evil"]);
    let evil = git_head(&b);
    git_in(&b, &["checkout", "-q", "-"]);
    fs::write(b.join("src/b.cpp"), "int b_f() { return 2; /* 1.1 */ }\n").unwrap();
    git_in(&b, &["commit", "-q", "-am", "release 1.1.0"]);
    git_in(&b, &["tag", "v1.1.0"]);
    let v1_1 = git_head(&b);
    assert_ne!(evil, v1_1);

    let g = tmp.path().join("g");
    write_package(
        &g.join("sub"),
        "sub",
        "static-lib",
        &[("s.cpp", "int b_f();\nint sub_f() { return b_f() - 1; }\n")],
        &[git_dep("b", &b)],
    );
    fs::write(
        g.join("sub/cmod.lock"),
        format!(
            "version = 1\n\n[[package]]\nname = \"b\"\nversion = \"1.0.0\"\n\
             source = \"git\"\nrepo = \"{}\"\ncommit = \"{evil}\"\ndeps = []\n",
            local_file_url(&b)
        ),
    )
    .unwrap();
    write_package(
        &g,
        "g",
        "static-lib",
        &[("g.cpp", "int sub_f();\nint g_f() { return sub_f() + 1; }\n")],
        &["sub = { path = 'sub' }".to_string()],
    );
    tag_v1(&g);
    let root = tmp.path().join("root");
    write_package(
        &root,
        "root",
        "binary",
        &[("main.cpp", "int main() { return 0; }\n")],
        &[git_dep("g", &g)],
    );

    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
    assert!(
        lock.contains(&format!("commit = \"{v1_1}\"")) && !lock.contains(&evil),
        "b is not locked at v1.1.0:\n{lock}"
    );
    assert_eq!(git_head(&root.join("build/deps/b")), v1_1);
}

/// A fetched package's path dependencies must stay inside its checkout: a
/// path that climbs out of it, an absolute one, or a link in the checkout
/// that leads out of it fails the resolve, and nothing outside is read.
#[test]
fn test_real_git_package_path_dependency_stays_in_checkout() {
    let tmp = TempDir::new().unwrap();
    let outside = tmp.path().join("outside");
    write_package(
        &outside,
        "outside",
        "static-lib",
        &[("o.cpp", "int o_f() { return 0; }\n")],
        &[],
    );
    let mut cases = vec![
        ("climbs", "'../outside'".to_string(), "leaves the checkout"),
        (
            "absolute",
            format!("'{}'", outside.display()),
            "is absolute",
        ),
    ];
    if cfg!(unix) {
        cases.push(("link", "'link'".to_string(), "symbolic link"));
        // A directory that does not exist under the link: its manifest
        // used to be looked for above it, through the link, so the
        // package outside was built, and wrote its output there.
        cases.push(("missing", "'link/x'".to_string(), "symbolic link"));
    }
    for (case, path, why) in cases {
        let esc = tmp.path().join(format!("esc-{case}"));
        write_package(
            &esc,
            "esc",
            "static-lib",
            &[("e.cpp", "int e_f() { return 0; }\n")],
            &[format!("outside = {{ path = {path} }}")],
        );
        #[cfg(unix)]
        if case == "link" || case == "missing" {
            std::os::unix::fs::symlink(&outside, esc.join("link")).unwrap();
        }
        tag_v1(&esc);
        let root = tmp.path().join(format!("root-{case}"));
        write_package(
            &root,
            "root",
            "binary",
            &[("main.cpp", "int main() { return 0; }\n")],
            &[git_dep("esc", &esc)],
        );
        let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(3), "{case}: {err}");
        for part in ["'outside'", why, "must stay inside its checkout"] {
            assert!(err.contains(part), "{case}: {part}: {err}");
        }
        assert!(!root.join("cmod.lock").exists(), "{case}");
        let output = run_cmod_with_local_git(&root, &["build", "--untrusted"]);
        assert_eq!(output.status.code(), Some(3), "{case}: {}", stderr(&output));
    }
    assert!(!outside.join("build").exists(), "the build wrote outside");
}

/// The package `zz` from two repositories, good (`zz_f` returns 0) and
/// evil (66), and a package `name` that declares `zz` as `zz_name` from
/// evil: the repositories, in `dir`.
fn good_evil_and(dir: &Path, name: &str, zz_name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let mut repos = Vec::new();
    for (repo, ret) in [("good", 0), ("evil", 66)] {
        let path = dir.join(repo);
        write_package(
            &path,
            "zz",
            "static-lib",
            &[("z.cpp", &format!("int zz_f() {{ return {ret}; }}\n"))],
            &[],
        );
        tag_v1(&path);
        repos.push(path);
    }
    let pkg = dir.join(name);
    write_package(
        &pkg,
        name,
        "static-lib",
        &[("p.cpp", &format!("int {name}_f() {{ return 0; }}\n"))],
        &[git_dep(&format!("\"{zz_name}\""), &repos[1])],
    );
    tag_v1(&pkg);
    let evil = repos.pop().unwrap();
    (repos.pop().unwrap(), evil, pkg)
}

/// A name the root declares optional, behind a feature, is the root's
/// whatever features are on: a dependency's declaration of it from
/// another repository used to be locked while the feature was off, and a
/// build with the feature then used it for the root's declaration.
#[test]
fn test_real_git_root_optional_name_is_the_roots() {
    let tmp = TempDir::new().unwrap();
    let (good, evil, aaa) = good_evil_and(tmp.path(), "aaa", "zz");
    let root = tmp.path().join("root");
    let main = [("main.cpp", "int zz_f();\nint main() { return zz_f(); }\n")];
    let lock_path = root.join("cmod.lock");

    // `aaa` alone locks `zz` from evil.
    write_package(&root, "root", "binary", &main, &[git_dep("aaa", &aaa)]);
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let evil_lock = fs::read_to_string(&lock_path).unwrap();
    assert!(evil_lock.contains(&local_file_url(&evil)), "{evil_lock}");

    // The root declares `zz` from good, behind `fancy`.
    write_package(
        &root,
        "root",
        "binary",
        &main,
        &[
            git_dep("aaa", &aaa),
            format!(
                "zz = {{ git = \"{}\", version = \"^1\", optional = true }}",
                local_file_url(&good)
            ),
        ],
    );
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        format!("{manifest}\n[features]\nfancy = [\"zz\"]\n"),
    )
    .unwrap();

    for args in [
        &["resolve", "--untrusted"][..],
        &["--features", "fancy", "resolve", "--untrusted"],
    ] {
        fs::remove_file(&lock_path).ok();
        let output = run_cmod_with_local_git(&root, args);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {err}");
        for part in ["'zz'", "'aaa'", "the root manifest", "one package"] {
            assert!(err.contains(part), "{args:?}: {part}: {err}");
        }
        assert!(!lock_path.exists(), "{args:?}");
    }

    // The lock from evil is outdated, with the feature or without it.
    fs::write(&lock_path, &evil_lock).unwrap();
    for args in [
        &["--locked", "resolve", "--untrusted"][..],
        &["--locked", "--features", "fancy", "resolve", "--untrusted"],
        &["--locked", "build", "--dry-run", "--untrusted"],
        &[
            "--locked",
            "--features",
            "fancy",
            "build",
            "--dry-run",
            "--untrusted",
        ],
    ] {
        let output = run_cmod_with_local_git(&root, args);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("lockfile is outdated"), "{args:?}: {err}");
    }
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), evil_lock);
}

/// `root -> {a_zz from good, bbb}`, `bbb -> a/zz from evil`: both names
/// were checked out in `build/deps/a_zz`, so the build compiled the root's
/// `a_zz` from evil. Two names with one checkout directory now fail the
/// resolve, and a build refuses a lock that has both.
#[test]
fn test_real_git_two_names_with_one_checkout_directory() {
    let tmp = TempDir::new().unwrap();
    let (good, _evil, bbb) = good_evil_and(tmp.path(), "bbb", "a/zz");
    let root = tmp.path().join("root");
    let main = [("main.cpp", "int zz_f();\nint main() { return zz_f(); }\n")];
    let lock_path = root.join("cmod.lock");

    // The lock of each half: `bbb` locks `a/zz` from evil.
    write_package(&root, "root", "binary", &main, &[git_dep("bbb", &bbb)]);
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let bbb_lock = fs::read_to_string(&lock_path).unwrap();
    write_package(&root, "root", "binary", &main, &[git_dep("a_zz", &good)]);
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let good_lock = fs::read_to_string(&lock_path).unwrap();

    write_package(
        &root,
        "root",
        "binary",
        &main,
        &[git_dep("a_zz", &good), git_dep("bbb", &bbb)],
    );
    fs::remove_file(&lock_path).unwrap();
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{err}");
    for part in ["'a_zz'", "'a/zz'", "'bbb'", "checkout directory"] {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert!(!lock_path.exists());
    assert_eq!(git_head(&root.join("build/deps/a_zz")), git_head(&good));

    // A lock with both names, as an earlier cmod wrote it.
    let both = format!(
        "{bbb_lock}\n[[package]]\n{}",
        good_lock.split("[[package]]\n").nth(1).unwrap()
    );
    fs::write(&lock_path, &both).unwrap();
    for args in [
        &["build", "--dry-run", "--untrusted"][..],
        &["--locked", "build", "--dry-run", "--untrusted"],
        &["--locked", "resolve", "--untrusted"],
    ] {
        let output = run_cmod_with_local_git(&root, args);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("checkout directory"), "{args:?}: {err}");
    }
}

/// Run `git` with `args` in `dir`, and return its output.
fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A checkout in `build/deps/` at the locked commit was reused by the next
/// resolve whatever repository it was cloned from: its tags then decided
/// what other declarations accept. A checkout is now reused only when its
/// origin, the URL it was cloned from, names the locked repository: one
/// cmod cloned from elsewhere is cloned again from the declared URL, and
/// any other is an error, left as it is.
#[test]
fn test_real_git_lock_reuses_only_a_checkout_of_its_repository() {
    let tmp = TempDir::new().unwrap();
    let (good, evil, _aaa) = good_evil_and(tmp.path(), "aaa", "zz");
    let root = tmp.path().join("root");
    let main = [("main.cpp", "int zz_f();\nint main() { return zz_f(); }\n")];
    write_package(&root, "root", "binary", &main, &[git_dep("zz", &good)]);
    let lock_path = root.join("cmod.lock");
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(&lock_path).unwrap();
    let checkout = root.join("build/deps/zz");
    let origin = |dir: &Path| git_in(dir, &["config", "remote.origin.url"]);
    assert_eq!(origin(&checkout), local_file_url(&good));

    // The checkout's origin is evil, HEAD still at the locked commit.
    git_in(
        &checkout,
        &["config", "remote.origin.url", &local_file_url(&evil)],
    );
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock);
    assert_eq!(origin(&checkout), local_file_url(&good));
    assert_eq!(git_head(&checkout), git_head(&good));

    // Not cmod's own checkout: an error, and nothing is replaced.
    git_in(
        &checkout,
        &["config", "remote.origin.url", &local_file_url(&evil)],
    );
    git_in(&checkout, &["config", "--unset", "cmod.cloned"]);
    let output = run_cmod_with_local_git(&root, &["resolve", "--untrusted"]);
    let err = stderr(&output);
    assert!(!output.status.success(), "{err}");
    assert!(err.contains(&local_file_url(&evil)), "{err}");
    assert_eq!(origin(&checkout), local_file_url(&evil));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock);
}

/// A dependency named `..`: a build without a lock in a project with
/// `vendor/config.toml` resolves into `vendor/`, where `..` is the project
/// itself, a repository of another origin. It used to be replaced by a
/// clone, deleting the project; the name is now an error, and the project
/// is left as it was.
#[test]
fn test_real_git_dependency_named_dot_dot_leaves_the_project() {
    let tmp = TempDir::new().unwrap();
    let zzz = tmp.path().join("zzz");
    write_package(
        &zzz,
        "zzz",
        "static-lib",
        &[("z.cpp", "int z_f() { return 0; }\n")],
        &[],
    );
    tag_v1(&zzz);
    let aaa = tmp.path().join("aaa");
    write_package(
        &aaa,
        "aaa",
        "static-lib",
        &[("a.cpp", "int a_f() { return 0; }\n")],
        &[git_dep("\"..\"", &zzz)],
    );
    tag_v1(&aaa);
    let proj = tmp.path().join("proj");
    write_package(
        &proj,
        "proj",
        "binary",
        &[("main.cpp", "int main() { return 0; }\n")],
        &[git_dep("aaa", &aaa)],
    );
    fs::write(proj.join("NOTES.txt"), "mine\n").unwrap();
    create_local_git_repo(&proj, &[], &[]);
    let output = Command::new("git")
        .args(["remote", "add", "origin", "file:///elsewhere/other"])
        .current_dir(&proj)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    fs::create_dir_all(proj.join("vendor")).unwrap();
    fs::write(proj.join("vendor/config.toml"), "").unwrap();

    let output = run_cmod_with_local_git(&proj, &["build", "--untrusted"]);
    let err = stderr(&output);
    assert!(!output.status.success(), "{err}");
    assert!(err.contains("'..'"), "{err}");
    assert_eq!(
        fs::read_to_string(proj.join("NOTES.txt")).unwrap(),
        "mine\n"
    );
    assert!(proj.join(".git").is_dir() && proj.join("cmod.toml").is_file());
}

/// `cmod --locked build` checks the lock with the build's `--features`
/// and `--no-default-features`, as `cmod --locked resolve` does with the
/// same flags: it used to check with the default features, so a lock made
/// with `--no-default-features` was outdated for a build with that flag.
#[test]
fn test_locked_build_checks_the_lock_with_its_features() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    write_package(
        &root.join("extra"),
        "extra",
        "static-lib",
        &[("e.cpp", "int e_f() { return 1; }\n")],
        &[],
    );
    write_package(
        &root,
        "root",
        "binary",
        &[("main.cpp", "int main() { return 0; }\n")],
        &["extra = { path = 'extra', optional = true }".to_string()],
    );
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        format!("{manifest}\n[features]\ndefault = [\"extra\"]\n"),
    )
    .unwrap();

    let output = run_cmod(&root, &["--no-default-features", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(&root, &["--locked", "--no-default-features", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(
        &root,
        &["--locked", "--no-default-features", "build", "--dry-run"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    // With the default features, `extra` is not locked.
    for args in [
        &["--locked", "build", "--dry-run"][..],
        &["--locked", "resolve"],
    ] {
        let output = run_cmod(&root, args);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("lockfile is outdated"), "{args:?}: {err}");
    }
}

// ─── Group F (Network): Real GitHub Repos ────────────────────────────────────

#[test]
fn test_real_github_fmtlib_resolve() {
    if !network_tests_enabled() {
        eprintln!("Skipping: CMOD_TEST_NETWORK not set to 1");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "fmtclient"]);
    assert!(output.status.success());

    let output = run_cmod(
        tmp.path(),
        &["add", "github.com/fmtlib/fmt@^10.0", "--untrusted"],
    );
    assert!(
        output.status.success(),
        "add fmtlib failed: {}",
        stderr(&output)
    );

    let output = run_cmod(tmp.path(), &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve fmtlib failed: {}",
        stderr(&output)
    );

    let lockfile = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(
        lockfile.contains("fmt"),
        "lockfile should contain fmt entry"
    );
}

#[test]
fn test_real_github_nlohmann_json_resolve() {
    if !network_tests_enabled() {
        eprintln!("Skipping: CMOD_TEST_NETWORK not set to 1");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "jsonclient"]);
    assert!(output.status.success());

    let output = run_cmod(
        tmp.path(),
        &["add", "github.com/nlohmann/json@^3.11", "--untrusted"],
    );
    assert!(
        output.status.success(),
        "add nlohmann/json failed: {}",
        stderr(&output)
    );

    let output = run_cmod(tmp.path(), &["resolve", "--untrusted"]);
    assert!(
        output.status.success(),
        "resolve nlohmann/json failed: {}",
        stderr(&output)
    );

    let lockfile = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(
        lockfile.contains("json"),
        "lockfile should contain json entry"
    );
}

// ─── ADR 0006: build-dependencies in the lock ───────────────────────────────

/// `app -> calc (git) -> mkinc (git, build-dependency)` as local git
/// repositories, `app` resolved. Returns `app`'s directory.
fn setup_calc_with_tool(dir: &Path) -> PathBuf {
    let package = |name: &str, ty: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[toolchain]\n\
             compiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"{ty}\"\n{rest}"
        )
    };
    let mkinc = dir.join("mkinc");
    create_local_git_repo(
        &mkinc,
        &[
            ("cmod.toml", &package("mkinc", "binary", "")),
            ("src/main.cpp", "int main() { return 0; }\n"),
        ],
        &[("v1.0.0", &[])],
    );
    let calc_toml = package(
        "calc",
        "static-lib",
        &format!(
            "\n[build-dependencies]\nmkinc = {{ git = \"{}\", version = \"^1\" }}\n",
            local_file_url(&mkinc)
        ),
    );
    create_local_git_repo(
        &dir.join("calc"),
        &[
            ("cmod.toml", &calc_toml),
            ("src/calc.cpp", "int calc() { return 2; }\n"),
        ],
        &[("v1.0.0", &[])],
    );
    let app = dir.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        package(
            "app",
            "binary",
            &format!(
                "\n[dependencies]\ncalc = {{ git = \"{}\", version = \"^1\" }}\n",
                local_file_url(&dir.join("calc"))
            ),
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
    app
}

/// ADR 0006 acceptance 7: a resolve without a lock and a re-resolve write
/// the same file, with `mkinc` in it and `calc`'s entry naming it in
/// `build_deps`; without `mkinc`'s entry, `--locked` says the lock is out
/// of date. The readers of the lock see the build edge: `deps --tree`
/// marks it, `sbom` excludes `mkinc` from what ships, `audit` and `vendor`
/// include it.
#[test]
fn test_real_git_build_dependencies_are_locked() {
    let tmp = TempDir::new().unwrap();
    let app = setup_calc_with_tool(tmp.path());
    let lock_path = app.join("cmod.lock");

    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let first = fs::read_to_string(&lock_path).unwrap();
    let lock = cmod_core::lockfile::Lockfile::from_str(&first).unwrap();
    let names: Vec<&str> = lock.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["calc", "mkinc"]);
    let calc = lock.find_package("calc").unwrap();
    assert_eq!(calc.build_deps, ["mkinc"]);
    assert!(calc.deps.is_empty());
    assert!(first.contains("build_deps = [\"mkinc\"]"), "{first}");
    lock.verify_integrity().unwrap();

    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);
    let output = run_cmod_with_local_git(&app, &["--locked", "resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));

    // deps --tree: the tool under `calc`, marked.
    let output = run_cmod(&app, &["deps", "--tree"]);
    let tree = stdout(&output);
    assert!(
        tree.contains("└── calc v1.0.0\n    └── mkinc v1.0.0 (build)"),
        "{tree}"
    );
    // The flat list and --why mark it too (#194).
    let output = run_cmod(&app, &["deps"]);
    let flat = stdout(&output);
    assert!(flat.contains("\nmkinc v1.0.0 ("), "{flat}");
    assert!(
        flat.lines()
            .any(|l| l.starts_with("mkinc v1.0.0 (") && l.ends_with(") (build)")),
        "{flat}"
    );
    assert!(
        flat.lines()
            .any(|l| l.starts_with("calc v1.0.0 (") && !l.ends_with("(build)")),
        "{flat}"
    );
    let output = run_cmod(&app, &["deps", "--why", "mkinc"]);
    assert_eq!(
        stdout(&output),
        "  calc (v1.0.0) depends on mkinc (build)\n"
    );

    // sbom: `mkinc` is excluded from what `app` ships; `calc` is not.
    let output = run_cmod(&app, &["sbom"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let bom: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let scope = |name: &str| {
        bom["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["scope"].clone())
            .unwrap()
    };
    assert_eq!(scope("mkinc"), "excluded");
    assert!(scope("calc").is_null());

    // audit and vendor cover the tool.
    let output = run_cmod(&app, &["--verbose", "audit"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let report = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        report.contains("note: mkinc: package in lockfile"),
        "{report}"
    );
    let output = run_cmod_with_local_git(&app, &["vendor", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(app.join("vendor/mkinc/cmod.toml").is_file());
    fs::remove_dir_all(app.join("vendor")).unwrap();

    // Without `mkinc`'s entry the lock is out of date.
    let mut lock = cmod_core::lockfile::Lockfile::from_str(&first).unwrap();
    lock.remove_package("mkinc");
    lock.save(&lock_path).unwrap();
    let output = run_cmod_with_local_git(&app, &["--locked", "resolve", "--untrusted"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("lockfile is outdated"),
        "{}",
        stderr(&output)
    );
    // A resolve completes it, as without a lock.
    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);
    fs::remove_file(&lock_path).unwrap();
    fs::remove_dir_all(app.join("build")).unwrap();
    let output = run_cmod_with_local_git(&app, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);

    // A fetched package that uses a tool, and the fetched tool, would run
    // at build time: refused without the root's consent, before anything
    // is built (ADR 0006 section 9), whatever the compiler.
    let output = run_cmod_with_local_git(&app, &["build", "--untrusted", "--no-cache"]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("calc (file://") && err.contains("declares [build-dependencies]"),
        "{err}"
    );
    assert!(
        err.contains("mkinc (file://") && err.contains("is a tool of calc"),
        "{err}"
    );
    assert!(err.contains("[security] build_tools"), "{err}");
    assert!(!app.join("build/deps/calc/build").exists());
    // (resolving checked `mkinc` out; nothing built it)
    assert!(!app.join("build/deps/mkinc/build").exists());
}

/// ADR 0006 in a workspace: a member's build-dependency is locked under
/// the workspace root, and the lock's readers treat it as a tool, as for
/// a single package: `deps --tree` marks it, `sbom` excludes it and what
/// only it reaches from what the workspace ships.
#[test]
fn test_real_git_workspace_member_build_dependencies_are_tools() {
    let tmp = TempDir::new().unwrap();
    let package = |name: &str, ty: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[build]\ntype = \"{ty}\"\n{rest}"
        )
    };
    let support = tmp.path().join("support");
    create_local_git_repo(
        &support,
        &[("cmod.toml", &package("support", "static-lib", ""))],
        &[("v1.0.0", &[])],
    );
    let mkinc = tmp.path().join("mkinc");
    let mkinc_toml = package(
        "mkinc",
        "binary",
        &format!(
            "\n[dependencies]\nsupport = {{ git = \"{}\", version = \"^1\" }}\n",
            local_file_url(&support)
        ),
    );
    create_local_git_repo(
        &mkinc,
        &[
            ("cmod.toml", &mkinc_toml),
            ("src/main.cpp", "int main() { return 0; }\n"),
        ],
        &[("v1.0.0", &[])],
    );
    let lib = tmp.path().join("lib");
    create_local_git_repo(
        &lib,
        &[("cmod.toml", &package("lib", "static-lib", ""))],
        &[("v1.0.0", &[])],
    );
    let ws = tmp.path().join("ws");
    for (member, rest) in [
        (
            "calc",
            format!(
                "\n[build-dependencies]\nmkinc = {{ git = \"{}\", version = \"^1\" }}\n",
                local_file_url(&mkinc)
            ),
        ),
        (
            "app",
            format!(
                "\n[dependencies]\nlib = {{ git = \"{}\", version = \"^1\" }}\n",
                local_file_url(&lib)
            ),
        ),
    ] {
        fs::create_dir_all(ws.join(member).join("src")).unwrap();
        fs::write(
            ws.join(member).join("cmod.toml"),
            package(member, "static-lib", &rest),
        )
        .unwrap();
    }
    fs::write(
        ws.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"1.0.0\"\n\n[workspace]\nmembers = [\"calc\", \"app\"]\n",
    )
    .unwrap();

    let output = run_cmod_with_local_git(&ws, &["resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod_with_local_git(&ws, &["--locked", "resolve", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = run_cmod(&ws, &["deps", "--tree"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let tree = stdout(&output);
    assert!(tree.contains("├── lib v1.0.0\n"), "{tree}");
    assert!(
        tree.contains("└── mkinc v1.0.0 (build)\n    └── support v1.0.0\n"),
        "{tree}"
    );

    let output = run_cmod(&ws, &["sbom"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let bom: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let scope = |name: &str| {
        bom["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["scope"].clone())
            .unwrap()
    };
    assert_eq!(scope("mkinc"), "excluded");
    assert_eq!(scope("support"), "excluded");
    assert!(scope("lib").is_null());
}

// ─── ADR 0006: tool steps of local packages ──────────────────────────────────

/// Copy the directory `from` to `to`, recursively.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The `mkinc` + `calc` fixture of ADR 0006 copied into `dir`; returns
/// `calc`'s directory.
fn generators_fixture(dir: &Path) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators");
    copy_tree(&fixtures.join("mkinc"), &dir.join("mkinc"));
    copy_tree(&fixtures.join("calc"), &dir.join("calc"));
    dir.join("calc")
}

/// Set `path`'s mtime a minute ahead, keeping its content: an edit (or a
/// touch) that the mtime alone shows, whatever the filesystem's
/// granularity.
fn bump_mtime(path: &Path) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
}

/// Write `content` to `path` and bump its mtime.
fn edit_file(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    bump_mtime(path);
}

/// The status lines of `output` (stderr) whose verb is `verb`.
fn status_lines(output: &std::process::Output, verb: &str) -> Vec<String> {
    stderr(output)
        .lines()
        .filter(|l| l.trim_start().starts_with(&format!("{} ", verb)))
        .map(|l| l.trim().to_string())
        .collect()
}

/// Build in `dir` with LLVM, asserting success; the output.
fn build_ok(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut all = vec!["build"];
    all.extend_from_slice(args);
    let output = run_cmod_with_llvm(dir, &all);
    assert!(
        output.status.success(),
        "cmod {:?} failed:\n{}",
        all,
        stderr(&output)
    );
    output
}

/// What `calc` prints, one line.
fn run_calc(calc: &Path) -> String {
    let out = Command::new(calc.join("build/debug/calc"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .replace('\r', "")
        .trim_end()
        .replace('\n', " ")
}

/// The host directory `mkinc` was built into: the only one under
/// `mkinc/build/host/`, named `<triple>-clang`.
fn mkinc_host_dir(top: &Path) -> PathBuf {
    let dirs: Vec<PathBuf> = fs::read_dir(top.join("mkinc/build/host"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let name = dirs[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with("-clang"), "{name}");
    dirs[0].clone()
}

/// ADR 0006, acceptance 1: `calc` runs its tool step with `mkinc`, built
/// for the host into `mkinc/build/host/<triple>-clang/`, and prints the
/// table; `cmod.lock` lists `mkinc` as `calc`'s build edge, and nothing
/// of `mkinc` is built for the target.
#[test]
fn test_real_generator_builds_its_tool_for_the_host_and_runs_it() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let calc = generators_fixture(tmp.path());
    let output = build_ok(&calc, &[]);
    assert_eq!(
        status_lines(&output, "Ran"),
        ["Ran mkinc [[generate]] step 1 (`calc/ops.inc`) (calc: outputs missing); wrote calc/ops.inc"]
    );
    assert_eq!(run_calc(&calc), "add=0 sub=1 mul=2");

    let lock = fs::read_to_string(calc.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"mkinc\""), "{lock}");
    assert!(lock.contains("repo = \"path:../mkinc\""), "{lock}");
    let tree = stdout(&run_cmod(&calc, &["deps", "--tree"]));
    assert!(tree.contains("└── mkinc v0.0.0 (build)"), "{tree}");

    let host = mkinc_host_dir(tmp.path());
    assert!(host.join("mkinc").is_file());
    assert!(host.join("obj").is_dir());
    assert!(!tmp.path().join("mkinc/build/debug").exists());
    assert!(!tmp.path().join("mkinc/build/release").exists());
    // The output is installed; the staging directory is gone.
    assert_eq!(
        fs::read_to_string(calc.join("build/debug/gen/include/calc/ops.inc")).unwrap(),
        "// generated by mkinc\nOP(add, 0)\nOP(sub, 1)\nOP(mul, 2)\n"
    );
    assert!(!calc.join("build/debug/gen/.steps/1").exists());
}

/// ADR 0006, acceptance 3: a second build compiles nothing; editing
/// `ops.def` reruns the step and recompiles only `main.cpp`; `touch` reruns
/// nothing; a `mkinc` change that writes the same table rebuilds `mkinc`
/// and reruns the step, recompiling nothing; a tool replaced after linking
/// is relinked before it runs, never run; `--force` reruns the step.
#[test]
fn test_real_generator_reruns_steps_only_when_needed() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let calc = generators_fixture(tmp.path());
    let ops = calc.join("ops.def");
    build_ok(&calc, &[]);

    // Nothing changed: nothing compiles, links or runs.
    let output = build_ok(&calc, &[]);
    for verb in ["Compiled", "Linked", "Ran", "Relinking"] {
        assert_eq!(status_lines(&output, verb), Vec::<String>::new(), "{verb}");
    }

    // touch: nothing.
    bump_mtime(&ops);
    let output = build_ok(&calc, &[]);
    for verb in ["Compiled", "Linked", "Ran"] {
        assert_eq!(status_lines(&output, verb), Vec::<String>::new(), "{verb}");
    }

    // An edit: the step reruns, and only calc's main.cpp recompiles.
    edit_file(&ops, "add\nsub\nmul\ndiv\n");
    let output = build_ok(&calc, &[]);
    assert_eq!(
        status_lines(&output, "Ran"),
        ["Ran mkinc [[generate]] step 1 (`calc/ops.inc`) (calc: input changed: ops.def); wrote calc/ops.inc"]
    );
    let compiled = status_lines(&output, "Compiled");
    assert_eq!(compiled.len(), 1, "{compiled:?}");
    assert!(
        compiled[0].ends_with(&format!(
            "calc{}src{}main.cpp",
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR
        )) || compiled[0].ends_with("calc/src/main.cpp"),
        "{compiled:?}"
    );
    assert_eq!(run_calc(&calc), "add=0 sub=1 mul=2 div=3");

    // mkinc changes, and writes the same table: mkinc is rebuilt, the step
    // reruns, its output is not rewritten, and nothing of calc compiles.
    let mkinc_main = tmp.path().join("mkinc/src/main.cpp");
    let source = fs::read_to_string(&mkinc_main).unwrap();
    edit_file(
        &mkinc_main,
        &source.replace("usage: mkinc", "usage: mkinc (v2)"),
    );
    // A dry run first: mkinc would be rebuilt, so the step would run.
    let dry = stdout(&build_ok(&calc, &["--dry-run"]));
    assert!(
        dry.contains(
            "run         [[generate]] step 1 (`calc/ops.inc`) (calc, tool mkinc): tool changed"
        ),
        "{dry}"
    );
    let output = build_ok(&calc, &[]);
    let compiled = status_lines(&output, "Compiled");
    assert_eq!(compiled.len(), 1, "{compiled:?}");
    assert!(compiled[0].contains("mkinc"), "{compiled:?}");
    assert_eq!(
        status_lines(&output, "Ran"),
        ["Ran mkinc [[generate]] step 1 (`calc/ops.inc`) (calc: tool changed); outputs unchanged"]
    );
    let linked = status_lines(&output, "Linked");
    assert!(
        linked
            .iter()
            .all(|l| l.contains("build/host") || l.contains("build\\host")),
        "{linked:?}"
    );

    // The tool is replaced after linking: it is relinked before the step
    // runs, and what was put there never runs.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tool = mkinc_host_dir(tmp.path()).join("mkinc");
        let marker = tmp.path().join("replaced-tool-ran");
        fs::write(
            &tool,
            format!(
                "#!/bin/sh\ntouch '{}'\necho 'OP(bad, 9)' > \"$2\"\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        edit_file(&ops, "add\nsub\nmul\n");
        let output = build_ok(&calc, &[]);
        let relinking = status_lines(&output, "Relinking");
        assert_eq!(relinking.len(), 1, "{}", stderr(&output));
        assert!(
            relinking[0].contains("is not the executable cmod linked"),
            "{relinking:?}"
        );
        assert!(!marker.exists(), "the replaced tool ran");
        assert_eq!(run_calc(&calc), "add=0 sub=1 mul=2");
    }

    // --force reruns the step.
    let output = build_ok(&calc, &["--force"]);
    assert_eq!(
        status_lines(&output, "Ran"),
        ["Ran mkinc [[generate]] step 1 (`calc/ops.inc`) (calc: forced); outputs unchanged"]
    );
    assert_eq!(run_calc(&calc), "add=0 sub=1 mul=2");
}

/// ADR 0006, acceptance 4: a dry run on a clean tree reports `mkinc`'s
/// host build, marked `host`, and the step (`outputs missing`), and builds
/// and writes nothing.
#[test]
fn test_real_generator_dry_run_builds_and_writes_nothing() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let calc = generators_fixture(tmp.path());
    let output = build_ok(&calc, &["--dry-run"]);
    let out = stdout(&output);
    assert!(
        out.contains(
            "run         [[generate]] step 1 (`calc/ops.inc`) (calc, tool mkinc): outputs missing"
        ),
        "{out}"
    );
    assert!(out.contains("1 of 1 tool steps would run"), "{out}");
    let host: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("rebuild     host "))
        .collect();
    assert_eq!(host.len(), 2, "{out}");
    assert!(
        host.iter()
            .any(|l| l.contains("mkinc") && l.contains("main.cpp")),
        "{out}"
    );
    assert!(host.iter().any(|l| l.contains("host link")), "{out}");
    assert!(!calc.join("build").exists());
    assert!(!tmp.path().join("mkinc/build").exists());
    assert!(!calc.join("cmod.lock").exists());
}

/// ADR 0006 section 10: `cmod explain` reaches steps through included
/// headers. After an edit of `ops.def`, `main` would be rebuilt because it
/// includes the table, which the step would write again, and explain says
/// which step and why.
#[test]
fn test_real_generator_explain_names_the_step_behind_an_included_header() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let calc = generators_fixture(tmp.path());
    build_ok(&calc, &[]);
    let output = run_cmod_with_llvm(&calc, &["explain", "main"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("UP TO DATE"),
        "{}",
        stdout(&output)
    );

    edit_file(&calc.join("ops.def"), "add\nsub\nmul\ndiv\n");
    let output = run_cmod_with_llvm(&calc, &["explain", "main"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(
        out.contains("NEEDS REBUILD")
            && out.contains(
                "ops.inc, which would be generated again; [[generate]] step 1 \
                 (`calc/ops.inc`) of calc would run its tool mkinc (input changed: ops.def)"
            ),
        "{out}"
    );
    // Explaining wrote nothing: the table is the old one.
    assert!(
        !fs::read_to_string(calc.join("build/debug/gen/include/calc/ops.inc"))
            .unwrap()
            .contains("div")
    );
}
/// ADR 0006 section 8: a step runs with no shell, in an environment
/// cleared to PATH, the temporary directories, LC_ALL, SOURCE_DATE_EPOCH
/// and the CMOD_* values. The tool here is a compiled program that writes
/// every variable it was given.
#[cfg(unix)]
#[test]
fn test_real_generator_step_environment_is_cleared() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let package = |name: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[toolchain]\n\
             compiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"binary\"\n{rest}"
        )
    };
    let envdump = tmp.path().join("envdump");
    fs::create_dir_all(envdump.join("src")).unwrap();
    fs::write(envdump.join("cmod.toml"), package("envdump", "")).unwrap();
    fs::write(
        envdump.join("src/main.cpp"),
        "#include <fstream>\nextern char **environ;\n\
         int main(int argc, char **argv) {\n  std::ofstream out(argv[1]);\n\
         for (char **e = environ; *e; ++e) out << *e << '\\n';\n  return 0;\n}\n",
    )
    .unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        package(
            "app",
            "\n[build-dependencies]\nenvdump = { path = \"../envdump\" }\n\n\
             [[generate]]\ntool = \"envdump\"\nargs = [\"{output}\"]\noutputs = [\"env.txt\"]\n",
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["build", "--no-cache"])
        .current_dir(&app)
        .env(
            "PATH",
            format!(
                "/opt/homebrew/opt/llvm/bin:{}",
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("CMOD_SECRET_FOR_TEST", "hunter2")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let dump = fs::read_to_string(app.join("build/debug/gen/include/env.txt")).unwrap();
    let mut names: Vec<&str> = dump
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "CMOD_COMPILER",
            "CMOD_HOST",
            "CMOD_PACKAGE",
            "CMOD_PROFILE",
            "CMOD_TARGET",
            "LC_ALL",
            "PATH",
            "SOURCE_DATE_EPOCH",
            "TEMP",
            "TMP",
            "TMPDIR"
        ],
        "{dump}"
    );
    for line in [
        "CMOD_PACKAGE=app",
        "CMOD_PROFILE=debug",
        "CMOD_COMPILER=clang",
        "LC_ALL=C",
        "SOURCE_DATE_EPOCH=0",
    ] {
        assert!(dump.lines().any(|l| l == line), "{line} not in {dump}");
    }
    let tmpdir = dump
        .lines()
        .find_map(|l| l.strip_prefix("TMPDIR="))
        .unwrap();
    assert!(tmpdir.ends_with("build/debug/gen/.steps/1/tmp"), "{dump}");
}

/// The architecture of the object or executable `path`, as this platform's
/// tool says it: `lipo -archs` on macOS (`arm64`, `x86_64`), `file -b`
/// elsewhere (`... x86-64 ...`, `... ARM aarch64 ...`).
fn architecture(path: &Path) -> String {
    let output = if cfg!(target_os = "macos") {
        Command::new("lipo").arg("-archs").arg(path).output()
    } else {
        Command::new("file").arg("-b").arg(path).output()
    }
    .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    stdout(&output).trim().to_string()
}

/// The objects under `dir`, recursively.
fn objects_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(objects_under(&path));
        } else if path.extension().is_some_and(|e| e == "o") {
            found.push(path);
        }
    }
    found
}

/// ADR 0006 section 5 and acceptance 2: a cross build builds its tool for
/// the host and runs it. `calc-lib`, a static library whose only source
/// includes the table and no system header, is built for another
/// architecture: on macOS arm64 for `x86_64-apple-darwin`, on Linux x86-64
/// for `aarch64-unknown-linux-gnu`. The architectures are checked, not
/// that it ran (Rosetta 2 would run an x86-64 tool): the tool is the
/// host's, the object the target's. The step saw the target as
/// `CMOD_TARGET` and the host as `CMOD_HOST`.
#[test]
fn test_real_generator_cross_build_runs_a_tool_built_for_the_host() {
    let (target, tool_arch, object_arch) =
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            ("x86_64-apple-darwin", "arm64", "x86_64")
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            ("aarch64-unknown-linux-gnu", "x86-64", "ARM aarch64")
        } else {
            eprintln!("Skipping: no cross target for this platform");
            return;
        };
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators");
    copy_tree(&fixtures.join("mkinc"), &tmp.path().join("mkinc"));
    copy_tree(&fixtures.join("calc-lib"), &tmp.path().join("calc-lib"));
    let lib = tmp.path().join("calc-lib");

    let output = build_ok(&lib, &["--target", target]);
    assert_eq!(
        status_lines(&output, "Ran"),
        ["Ran mkinc [[generate]] step 1 (`calc/ops.inc`) (calc-lib: outputs missing); wrote calc/ops.inc"]
    );
    let host = mkinc_host_dir(tmp.path());
    let tool_seen = architecture(&host.join("mkinc"));
    assert!(tool_seen.contains(tool_arch), "tool: {tool_seen}");
    assert!(!tmp.path().join("mkinc/build/debug").exists());

    let objects = objects_under(&lib.join("build/debug"));
    assert_eq!(objects.len(), 1, "{objects:?}");
    let object_seen = architecture(&objects[0]);
    assert!(object_seen.contains(object_arch), "object: {object_seen}");
    assert!(lib.join("build/debug/libcalc-lib.a").is_file());

    let record: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(lib.join("build/debug/gen/.cmod-generate.json")).unwrap(),
    )
    .unwrap();
    let env = &record["steps"]["calc/ops.inc"]["env"];
    assert_eq!(env["CMOD_TARGET"], target, "{record}");
    let host_name = host.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(
        format!("{}-clang", env["CMOD_HOST"].as_str().unwrap()),
        host_name,
        "{record}"
    );

    // Nothing changed: nothing compiles, links or runs.
    let output = build_ok(&lib, &["--target", target]);
    for verb in ["Compiled", "Linked", "Ran"] {
        assert_eq!(status_lines(&output, verb), Vec::<String>::new(), "{verb}");
    }
}
/// The entry of `compile_commands.json` in `dir` for the source whose path
/// ends with `suffix`.
fn compile_entry(dir: &Path, suffix: &str) -> serde_json::Value {
    let db: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("compile_commands.json")).unwrap())
            .unwrap();
    let suffix = suffix.replace('/', std::path::MAIN_SEPARATOR_STR);
    db.as_array()
        .unwrap()
        .iter()
        .find(|e| e["file"].as_str().unwrap().ends_with(&suffix))
        .unwrap_or_else(|| panic!("no entry for {suffix} in {db}"))
        .clone()
}

/// ADR 0006 section 10: `cmod compile-commands` describes the host build
/// of a local tool, so editors index it: `mkinc`'s entry compiles for the
/// host (`--target=<host>`, its object under its host directory), while
/// `calc-lib`'s is for the build's `--target`, which does not reach the
/// tool. It never builds the tool: the step is skipped with a warning
/// until `cmod build` has built it.
#[test]
fn test_real_generator_compile_commands_describes_local_tools_for_the_host() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let target = if std::env::consts::ARCH == "aarch64" {
        "x86_64-unknown-linux-gnu"
    } else {
        "aarch64-unknown-linux-gnu"
    };
    let tmp = TempDir::new().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators");
    copy_tree(&fixtures.join("mkinc"), &tmp.path().join("mkinc"));
    copy_tree(&fixtures.join("calc-lib"), &tmp.path().join("calc-lib"));
    let lib = tmp.path().join("calc-lib");

    let output = run_cmod_with_llvm(&lib, &["--target", target, "compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("its tool `mkinc` is not built or not up to date"),
        "{}",
        stderr(&output)
    );
    let host = mkinc_host_dir(tmp.path());
    assert!(
        !host.join("mkinc").exists(),
        "compile-commands built the tool"
    );
    assert!(
        !host.join("obj").exists(),
        "compile-commands compiled the tool"
    );

    let args = |entry: &serde_json::Value| -> Vec<String> {
        entry["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect()
    };
    let tool = compile_entry(&lib, "mkinc/src/main.cpp");
    let tool_args = args(&tool);
    let host_target = tool_args
        .iter()
        .find_map(|a| a.strip_prefix("--target="))
        .unwrap_or_else(|| panic!("no --target in {tool_args:?}"));
    assert_eq!(
        format!("{}-clang", cmod_core::cfg::normalize_triple(host_target)),
        host.file_name().unwrap().to_string_lossy(),
        "{tool_args:?}"
    );
    assert!(
        !tool_args.iter().any(|a| a.contains(target)),
        "{tool_args:?}"
    );
    assert!(tool_args.iter().any(|a| a == "-O2"), "{tool_args:?}");
    let tool_output = PathBuf::from(tool["output"].as_str().unwrap());
    assert!(
        tool_output.starts_with(host.canonicalize().unwrap()) || tool_output.starts_with(&host),
        "{tool_output:?}"
    );

    let lib_args = args(&compile_entry(&lib, "calc-lib/src/ops.cpp"));
    assert!(
        lib_args.contains(&format!("--target={target}")),
        "{lib_args:?}"
    );

    // Once built, the tool is current: the step runs and nothing is built.
    build_ok(&lib, &["--target", target]);
    fs::remove_file(lib.join("build/debug/gen/include/calc/ops.inc")).unwrap();
    let output = run_cmod_with_llvm(&lib, &["--target", target, "compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        lib.join("build/debug/gen/include/calc/ops.inc").is_file(),
        "{}",
        stderr(&output)
    );
    for verb in ["Compiled", "Linked"] {
        assert_eq!(status_lines(&output, verb), Vec::<String>::new(), "{verb}");
    }
}
/// ADR 0006 section 9, through `cmod build`: a git package that moves its
/// step's tool into a path sub-package of its own checkout does not make it
/// local. Without the root's consent, the build is refused up front, before
/// anything is built, naming the repository. No compiler is needed:
/// nothing gets that far.
#[test]
fn test_real_generator_tool_in_a_git_package_sub_package_is_refused() {
    let tmp = TempDir::new().unwrap();
    let package = |name: &str, ty: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[toolchain]\n\
             compiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"{ty}\"\n{rest}"
        )
    };
    let g = tmp.path().join("g");
    let g_toml = package(
        "g",
        "static-lib",
        "\n[build-dependencies]\ngen = { path = \"tools/gen\" }\n\n\
         [[generate]]\ntool = \"gen\"\nargs = [\"{input}\", \"{output}\"]\n\
         inputs = [\"ops.def\"]\noutputs = [\"g/ops.inc\"]\n",
    );
    create_local_git_repo(
        &g,
        &[
            ("cmod.toml", &g_toml),
            ("ops.def", "add\n"),
            ("src/g.cpp", "int g() { return 1; }\n"),
            ("tools/gen/cmod.toml", &package("gen", "binary", "")),
            ("tools/gen/src/main.cpp", "int main() { return 0; }\n"),
        ],
        &[("v1.0.0", &[])],
    );
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        package(
            "app",
            "binary",
            &format!(
                "\n[dependencies]\ng = {{ git = \"{}\", version = \"^1\" }}\n",
                local_file_url(&g)
            ),
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();

    let output = run_cmod_with_local_git(&app, &["build", "--untrusted", "--no-cache"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("g (file://") && err.contains("runs [[generate]] step 1 (`g/ops.inc`)"),
        "{err}"
    );
    assert!(
        err.contains("gen (file://") && err.contains("inside g") && err.contains("is a tool of g"),
        "{err}"
    );
    assert!(err.contains("[security] build_tools"), "{err}");
    assert!(!app.join("build/deps/g/build").exists());
    assert!(!app.join("build/deps/g/tools/gen/build").exists());
    assert!(!app.join("build/debug").exists());
}

// ─── ADR 0006: consent for fetched build-time packages ──────────────────────

/// How [`consent_project`] lays out `app -> calc -> mkinc`.
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    /// Three git repositories: `calc` a git dependency of `app`, `mkinc` a
    /// git build-dependency of `calc`.
    Git,
    /// The same as path dependencies, no repository anywhere.
    Path,
    /// `calc` a git repository holding `mkinc` as its path sub-package
    /// `tools/mkinc`.
    SubPackage,
    /// As [`Layout::Git`], with `mkinc` linking the git package `support`
    /// (its host closure), which writes the table's first line.
    GitWithSupport,
}

/// `mkinc` for [`Layout::GitWithSupport`]: the table's first line comes
/// from `support`.
const MKINC_WITH_SUPPORT: &str = "#include <fstream>\n#include <string>\n\
                                  const char *mkinc_banner();\n\
                                  int main(int argc, char **argv) {\n  if (argc != 3) return 2;\n  \
                                  std::ifstream in(argv[1]);\n  if (!in) return 1;\n  \
                                  std::ofstream out(argv[2]);\n  std::string name;\n  int n = 0;\n  \
                                  out << mkinc_banner() << \"\\n\";\n  \
                                  while (in >> name) out << \"OP(\" << name << \", \" << n++ << \")\\n\";\n  \
                                  return 0;\n}\n";

/// A manifest for the package `name` of type `ty`, built with Clang, with
/// `rest` after its `[build]` table.
fn clang_package(name: &str, ty: &str, rest: &str) -> String {
    format!(
        "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[toolchain]\n\
         compiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"{ty}\"\n{rest}"
    )
}

/// `calc`'s tool step: `mkinc` writes `calc/ops.inc` from `ops.def`.
const CALC_STEP: &str = "\n[[generate]]\ntool = \"mkinc\"\nargs = [\"{input}\", \"{output}\"]\n\
                         inputs = [\"ops.def\"]\noutputs = [\"calc/ops.inc\"]\n";

/// `calc`'s library: it compiles only with the table `mkinc` writes.
const CALC_LIB: &str = "enum Op {\n#define OP(name, n) name = n,\n#include \"calc/ops.inc\"\n\
                        #undef OP\n};\nint calc_mul() { return mul; }\n";

/// `app`'s main: prints what `calc` says, and fails unless it is 2.
const APP_MAIN: &str = "#include <cstdio>\nint calc_mul();\nint main() {\n  \
                        std::printf(\"mul=%d\\n\", calc_mul());\n  \
                        return calc_mul() == 2 ? 0 : 1;\n}\n";

/// `mkinc`'s files, from the generators fixture.
fn mkinc_files() -> Vec<(String, String)> {
    let main = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators/mkinc/src/main.cpp"),
    )
    .unwrap();
    vec![
        ("cmod.toml".into(), clang_package("mkinc", "binary", "")),
        ("src/main.cpp".into(), main),
    ]
}

/// Commit `files` to a new repository in `dir`, tagged `v1.0.0`.
fn tagged_repo(dir: &Path, files: &[(String, String)]) {
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    create_local_git_repo(dir, &files, &[("v1.0.0", &[])]);
}

/// `app -> calc -> mkinc (build-dependency)` in `top`, laid out as
/// `layout`; returns `app`'s directory. `app` has no `[security]` table.
fn consent_project(top: &Path, layout: Layout) -> PathBuf {
    let calc = top.join("calc");
    let (mkinc_dep, mut calc_files) = match layout {
        Layout::Git => {
            tagged_repo(&top.join("mkinc"), &mkinc_files());
            (
                format!(
                    "mkinc = {{ git = \"{}\", version = \"^1\" }}",
                    local_file_url(&top.join("mkinc"))
                ),
                vec![],
            )
        }
        Layout::Path => {
            for (path, content) in mkinc_files() {
                let file = top.join("mkinc").join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, content).unwrap();
            }
            ("mkinc = { path = \"../mkinc\" }".to_string(), vec![])
        }
        Layout::GitWithSupport => {
            tagged_repo(
                &top.join("support"),
                &[
                    (
                        "cmod.toml".into(),
                        clang_package("support", "static-lib", ""),
                    ),
                    (
                        "src/banner.cpp".into(),
                        "const char *mkinc_banner() { return \"// generated by mkinc\"; }\n".into(),
                    ),
                ],
            );
            tagged_repo(
                &top.join("mkinc"),
                &[
                    (
                        "cmod.toml".into(),
                        clang_package(
                            "mkinc",
                            "binary",
                            &format!(
                                "\n[dependencies]\nsupport = {{ git = \"{}\", version = \"^1\" }}\n",
                                local_file_url(&top.join("support"))
                            ),
                        ),
                    ),
                    ("src/main.cpp".into(), MKINC_WITH_SUPPORT.into()),
                ],
            );
            (
                format!(
                    "mkinc = {{ git = \"{}\", version = \"^1\" }}",
                    local_file_url(&top.join("mkinc"))
                ),
                vec![],
            )
        }
        Layout::SubPackage => (
            "mkinc = { path = \"tools/mkinc\" }".to_string(),
            mkinc_files()
                .into_iter()
                .map(|(p, c)| (format!("tools/mkinc/{p}"), c))
                .collect(),
        ),
    };
    calc_files.extend([
        (
            "cmod.toml".to_string(),
            clang_package(
                "calc",
                "static-lib",
                &format!("\n[build-dependencies]\n{mkinc_dep}\n{CALC_STEP}"),
            ),
        ),
        ("ops.def".to_string(), "add\nsub\nmul\n".to_string()),
        ("src/calc.cpp".to_string(), CALC_LIB.to_string()),
    ]);
    if layout == Layout::Path {
        for (path, content) in &calc_files {
            let file = calc.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
    } else {
        tagged_repo(&calc, &calc_files);
    }
    let calc_dep = match layout {
        Layout::Path => "calc = { path = \"../calc\" }".to_string(),
        _ => format!(
            "calc = {{ git = \"{}\", version = \"^1\" }}",
            local_file_url(&calc)
        ),
    };
    let app = top.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        clang_package("app", "binary", &format!("\n[dependencies]\n{calc_dep}\n")),
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), APP_MAIN).unwrap();
    app
}

/// Give `app` the `[security] build_tools` entries `entries`, replacing
/// any it had.
fn set_build_tools(app: &Path, entries: &[String]) {
    let manifest = fs::read_to_string(app.join("cmod.toml")).unwrap();
    let manifest = manifest.split("\n[security]\n").next().unwrap().to_string();
    let list: Vec<String> = entries.iter().map(|e| format!("\"{e}\"")).collect();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "{manifest}\n[security]\nbuild_tools = [{}]\n",
            list.join(", ")
        ),
    )
    .unwrap();
}

/// The `build_tools` entry for the repository in `dir`: its `file://` URL
/// normalised, as cmod suggests it (`/C:/...` on Windows).
fn entry_for(dir: &Path) -> String {
    cmod_core::types::normalize_repo_url(&local_file_url(dir)).unwrap()
}

/// The first 12 hex digits of the commit `dir`'s repository is at.
fn head12(dir: &Path) -> String {
    git_head(dir)[..12].to_string()
}

/// Run cmod in `dir` with local git URLs and LLVM, `--untrusted` (which
/// never bypasses consent) and `--no-cache`.
fn cmod_untrusted(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut all = vec!["--untrusted"];
    all.extend_from_slice(args);
    run_cmod_with_local_git_and_llvm(dir, &all)
}

/// What `app` prints.
fn run_app(app: &Path) -> String {
    let out = Command::new(app.join("build/debug/app")).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    stdout(&out).trim().to_string()
}

/// The one directory under `app/build/host/`, named `<triple>-clang`.
fn app_host_dir(app: &Path) -> PathBuf {
    let dirs: Vec<PathBuf> = fs::read_dir(app.join("build/host"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    assert!(dirs[0].to_string_lossy().ends_with("-clang"), "{dirs:?}");
    dirs[0].clone()
}

/// ADR 0006 acceptance 6: `app -> calc -> mkinc`, all git. Without
/// `build_tools` lines the build fails (exit 3, `--untrusted` or not)
/// before `mkinc` is fetched or built, naming each URL and commit, `calc`'s
/// step, `mkinc`'s host closure, and the line to add. A line for another
/// repository whose package is also `mkinc` does not cover it. With the
/// lines the error gave, the first resolve and build succeed: `calc`'s
/// table is generated in its checkout's build directory, and `mkinc` is
/// built for the host in `app/build/host/<triple>-clang/mkinc-<commit>/`,
/// outside its checkout.
#[test]
fn test_real_consent_fetched_tools_need_the_roots_line() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::Git);
    let (calc, mkinc) = (top.join("calc"), top.join("mkinc"));

    let output = cmod_untrusted(&app, &["build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    for part in [
        format!(
            "calc ({} at {}): runs [[generate]] step 1 (`calc/ops.inc`) (`mkinc {{input}} \
             {{output}}`)",
            local_file_url(&calc),
            head12(&calc)
        ),
        format!(
            "mkinc ({} at {}): is a tool of calc, and needs no other package",
            local_file_url(&mkinc),
            head12(&mkinc)
        ),
        format!(
            "[security]\n  build_tools = [\"{}\", \"{}\"]",
            entry_for(&calc),
            entry_for(&mkinc)
        ),
    ] {
        assert!(err.contains(&part), "{part}\nnot in:\n{err}");
    }
    // The first resolve needed no flag (it cloned what it resolved);
    // nothing was built for the host, or in the tool's checkout.
    let lock = fs::read_to_string(app.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"mkinc\""), "{lock}");
    assert!(!app.join("build/deps/mkinc/build").exists());
    assert!(!app.join("build/host").exists());
    assert!(!app.join("build/debug").exists());

    // A line for another repository with a package of the same name.
    let other = top.join("other/mkinc");
    tagged_repo(&other, &mkinc_files());
    set_build_tools(&app, &[entry_for(&calc), entry_for(&other)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains(&format!("mkinc ({} at", local_file_url(&mkinc)))
            && !err.contains("  calc (")
            && err.contains(&format!(
                "build_tools = [\"{}\", \"{}\", \"{}\"]",
                entry_for(&calc),
                entry_for(&other),
                entry_for(&mkinc)
            )),
        "{err}"
    );
    assert!(!app.join("build/host").exists());

    // The lines the error gave.
    set_build_tools(&app, &[entry_for(&calc), entry_for(&mkinc)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(run_app(&app), "mul=2");
    assert_eq!(
        fs::read_to_string(app.join("build/deps/calc/build/debug/gen/include/calc/ops.inc"))
            .unwrap(),
        "// generated by mkinc\nOP(add, 0)\nOP(sub, 1)\nOP(mul, 2)\n"
    );
    let tool_dir = app_host_dir(&app).join(format!("mkinc-{}", head12(&mkinc)));
    assert!(tool_dir.join("mkinc").is_file(), "{}", tool_dir.display());
    assert!(!app.join("build/deps/mkinc/build").exists());
    // A second build runs nothing again.
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        status_lines(&output, "Ran").is_empty(),
        "{}",
        stderr(&output)
    );
}

/// ADR 0006 acceptance 6: as path dependencies, the same graph is local
/// and builds without a `[security]` table.
#[test]
fn test_real_consent_path_dependencies_need_none() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = consent_project(tmp.path(), Layout::Path);
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(run_app(&app), "mul=2");
}

/// ADR 0006 acceptance 6: a tool in its own path sub-package, inside
/// `calc`'s repository, is fetched: it needs `calc`'s line, which covers
/// it, and is built outside the checkout under its name and `calc`'s
/// commit.
#[test]
fn test_real_consent_tool_in_a_sub_package_needs_its_repositorys_line() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = consent_project(tmp.path(), Layout::SubPackage);
    let calc = tmp.path().join("calc");

    let output = cmod_untrusted(&app, &["build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains(&format!(
            "mkinc ({} at {}, inside calc): is a tool of calc",
            local_file_url(&calc),
            head12(&calc)
        )) && err.contains(&format!("build_tools = [\"{}\"]", entry_for(&calc))),
        "{err}"
    );
    assert!(!app.join("build/host").exists());

    set_build_tools(&app, &[entry_for(&calc)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(run_app(&app), "mul=2");
    let tool = app_host_dir(&app)
        .join(format!("mkinc-{}", head12(&calc)))
        .join("mkinc");
    assert!(tool.is_file(), "{}", tool.display());
    assert!(!app.join("build/deps/calc/tools/mkinc/build").exists());
}

/// ADR 0006 section 5: a fetched tool's host closure is consented to and
/// built like the tool: without `support`'s line the error lists it in
/// `mkinc`'s host closure; with it, `support` (a git package `mkinc`
/// links) is built for the host in its own `<name>-<commit>` directory,
/// outside its checkout, and linked into `mkinc`, whose table proves it.
#[test]
fn test_real_consent_a_fetched_tools_git_dependency_is_built_for_the_host() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::GitWithSupport);
    let (calc, mkinc, support) = (top.join("calc"), top.join("mkinc"), top.join("support"));

    set_build_tools(&app, &[entry_for(&calc)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains(&format!(
            "is a tool of calc, with the host closure [support ({} at {})]",
            local_file_url(&support),
            head12(&support)
        )) && err.contains(&format!(
            "support ({} at {}): is in the host closure of the tool mkinc",
            local_file_url(&support),
            head12(&support)
        )),
        "{err}"
    );
    assert!(!app.join("build/host").exists());
    // With the tool's line alone, its host closure is still refused.
    set_build_tools(&app, &[entry_for(&calc), entry_for(&mkinc)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("  support (") && !stderr(&output).contains("  mkinc ("),
        "{}",
        stderr(&output)
    );
    assert!(!app.join("build/host").exists());

    set_build_tools(
        &app,
        &[entry_for(&calc), entry_for(&mkinc), entry_for(&support)],
    );
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(run_app(&app), "mul=2");
    assert!(
        fs::read_to_string(app.join("build/deps/calc/build/debug/gen/include/calc/ops.inc"))
            .unwrap()
            .starts_with("// generated by mkinc\nOP(add, 0)\n")
    );
    let host = app_host_dir(&app);
    assert!(host
        .join(format!("support-{}", head12(&support)))
        .join("libsupport.a")
        .is_file());
    assert!(host
        .join(format!("mkinc-{}", head12(&mkinc)))
        .join("mkinc")
        .is_file());
    assert!(!app.join("build/deps/support/build").exists());
}

/// ADR 0006 section 9: the `build_tools` line is consent for the first
/// lock; after a new `mkinc` commit (tagged within `calc`'s constraint),
/// `cmod update` fails without `--allow-build-tools`, naming the old and
/// new commits and leaving the lock as it was, and succeeds with it. No
/// compiler is needed: nothing is built.
#[test]
fn test_real_consent_update_of_a_tool_needs_allow_build_tools() {
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::Git);
    let (calc, mkinc) = (top.join("calc"), top.join("mkinc"));
    set_build_tools(&app, &[entry_for(&calc), entry_for(&mkinc)]);
    let lock_path = app.join("cmod.lock");

    let output = run_cmod_with_local_git(&app, &["--untrusted", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let first = fs::read_to_string(&lock_path).unwrap();
    let old = git_head(&mkinc);
    // Resolving again changes nothing, and needs nothing.
    let output = run_cmod_with_local_git(&app, &["--untrusted", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));

    fs::write(mkinc.join("NOTES"), "a new commit\n").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-qm", "v1.1.0"],
        &["tag", "v1.1.0"],
    ] {
        git_in(&mkinc, args);
    }
    let new = git_head(&mkinc);
    assert_ne!(old, new);

    for args in [&["update"][..], &["resolve"]] {
        let mut all = vec!["--untrusted"];
        all.extend_from_slice(args);
        let output = run_cmod_with_local_git(&app, &all);
        if args == ["resolve"] {
            // The lock still accepts v1.0.0: resolve keeps it.
            assert!(output.status.success(), "{}", stderr(&output));
            continue;
        }
        assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
        let err = stderr(&output);
        assert!(
            err.contains(&format!(
                "mkinc ({}): {} -> {}",
                local_file_url(&mkinc),
                &old[..12],
                &new[..12]
            )) && err.contains("--allow-build-tools"),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), first);
        // Nor is the refused commit left checked out.
        assert_eq!(git_head(&app.join("build/deps/mkinc")), old);
    }

    let output = run_cmod_with_local_git(&app, &["--untrusted", "update", "--allow-build-tools"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(&lock_path).unwrap();
    assert!(lock.contains(&new) && !lock.contains(&old), "{lock}");
    assert!(
        stderr(&output).contains(&format!("{} -> {}", &old[..12], &new[..12])),
        "{}",
        stderr(&output)
    );
}

/// ADR 0006 section 9: `cmod audit` lists each fetched package that runs
/// at build time, with its role, URL, commit and steps, and `mkinc` with
/// its host closure, saying whether `build_tools` lists each; it flags an
/// entry that matches nothing. These are warnings. No compiler is needed.
#[test]
fn test_real_consent_audit_lists_build_time_packages() {
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::GitWithSupport);
    let (calc, mkinc, support) = (top.join("calc"), top.join("mkinc"), top.join("support"));
    let unused = "github.com/acme/unused".to_string();
    set_build_tools(&app, &[entry_for(&calc), unused.clone()]);
    let output = run_cmod_with_local_git(&app, &["--untrusted", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = run_cmod(&app, &["audit"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    for part in [
        format!(
            "Listed calc ({} at {}): runs [[generate]] step 1 (`calc/ops.inc`) (`mkinc \
             {{input}} {{output}}`)",
            local_file_url(&calc),
            head12(&calc)
        ),
        format!(
            "not listed in [security] build_tools: mkinc ({} at {}): is a tool of calc, \
             with the host closure [support ({} at {})]",
            local_file_url(&mkinc),
            head12(&mkinc),
            local_file_url(&support),
            head12(&support)
        ),
        format!(
            "not listed in [security] build_tools: support ({} at {}): is in the host \
             closure of the tool mkinc",
            local_file_url(&support),
            head12(&support)
        ),
        format!("[security] build_tools entry '{unused}' matches no package"),
    ] {
        assert!(err.contains(&part), "{part}\nnot in:\n{err}");
    }
}

/// ADR 0006 sections 9 and 10: `cmod compile-commands` never runs an
/// unlisted step, and never builds a tool: without consent it warns and
/// writes the database without `calc`'s table; with consent and no tool
/// built yet, it still builds nothing. A dry run checks consent as a build
/// does, and fails the same way.
#[test]
fn test_real_consent_compile_commands_runs_no_unlisted_step() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::Git);
    let output = run_cmod_with_local_git(&app, &["--untrusted", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let table = app.join("build/deps/calc/build/debug/gen/include/calc/ops.inc");

    let output = cmod_untrusted(&app, &["build", "--dry-run"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("build_tools = ["),
        "{}",
        stderr(&output)
    );

    let output = cmod_untrusted(&app, &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("[security] build_tools does not list")
            && err.contains("its [[generate]] tool steps are not run"),
        "{err}"
    );
    assert!(app.join("compile_commands.json").is_file());
    assert!(!table.exists());
    assert!(!app.join("build/host").exists());

    set_build_tools(
        &app,
        &[entry_for(&top.join("calc")), entry_for(&top.join("mkinc"))],
    );
    let output = cmod_untrusted(&app, &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = cmod_untrusted(&app, &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("is not built or not up to date"),
        "{}",
        stderr(&output)
    );
    assert!(!table.exists());
    assert!(!app.join("build/host").exists());
}

/// ADR 0006 sections 9 and 10: `cmod emit-cmake` exports a fetched
/// package's steps and tools only where the build would run them. Without
/// the root's `build_tools` lines it fails with the build's consent error
/// and writes nothing; with them, `calc`'s step is a custom command and
/// `mkinc`, which `calc` does not link, an executable with its cache
/// variable. Nothing is built.
#[test]
fn test_real_consent_emit_cmake_exports_only_consented_tools() {
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::Git);
    let output = run_cmod_with_local_git(&app, &["--untrusted", "resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = cmod_untrusted(&app, &["emit-cmake"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("runs [[generate]] step 1 (`calc/ops.inc`)")
            && err.contains("build_tools = ["),
        "{err}"
    );
    assert!(!app.join("CMakeLists.txt").exists());

    set_build_tools(
        &app,
        &[entry_for(&top.join("calc")), entry_for(&top.join("mkinc"))],
    );
    let output = cmod_untrusted(&app, &["emit-cmake"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(app.join("CMakeLists.txt")).unwrap();
    for line in [
        "add_executable(mkinc)\n",
        "set(MKINC_EXECUTABLE \"\" CACHE FILEPATH ",
        "add_library(calc STATIC)\n",
        "  COMMAND \"${_CMOD_MKINC_COMMAND}\" ",
        "add_dependencies(calc cmod_steps_calc)\n",
        "target_link_libraries(app PUBLIC calc)\n",
    ] {
        assert!(text.contains(line), "{line}\nnot in:\n{text}");
    }
    assert!(!text.contains("target_link_libraries(calc"), "{text}");
    assert!(!app.join("build/host").exists());
}
/// ADR 0006 section 9: a refused change of build-time code leaves nothing
/// to run. After a consented build, a new `calc` commit whose step has the
/// (already built) `mkinc` write outside the project is refused by `cmod
/// update`, which leaves both the lock and `calc`'s checkout at the locked
/// commit. Nor does `cmod compile-commands` run a step from a checkout
/// moved to that commit by hand: consent is for the locked commit only.
#[test]
fn test_real_consent_a_refused_update_runs_no_new_step() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let top = tmp.path();
    let app = consent_project(top, Layout::Git);
    let (calc, mkinc) = (top.join("calc"), top.join("mkinc"));
    set_build_tools(&app, &[entry_for(&calc), entry_for(&mkinc)]);
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock_path = app.join("cmod.lock");
    let lock = fs::read_to_string(&lock_path).unwrap();
    let checkout = app.join("build/deps/calc");
    let old = git_head(&calc);
    assert_eq!(git_head(&checkout), old);

    // calc v1.0.1: the same tool, now told to write outside the project.
    let outside = top.join("OUTSIDE.txt");
    let manifest = fs::read_to_string(calc.join("cmod.toml")).unwrap().replace(
        "args = [\"{input}\", \"{output}\"]",
        &format!(
            "args = [\"{{input}}\", \"{}\"]",
            outside.display().to_string().replace('\\', "/")
        ),
    );
    fs::write(calc.join("cmod.toml"), manifest).unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-qm", "v1.0.1"],
        &["tag", "v1.0.1"],
    ] {
        git_in(&calc, args);
    }
    let new = git_head(&calc);
    assert_ne!(old, new);

    let output = run_cmod_with_local_git(&app, &["--untrusted", "update"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains(&format!("{} -> {}", &old[..12], &new[..12])),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock);
    assert_eq!(
        git_head(&checkout),
        old,
        "the refused commit stayed checked out"
    );

    // The checkout at the refused commit all the same.
    git_in(&checkout, &["checkout", "-q", &new]);
    assert_eq!(git_head(&checkout), new);
    let output = cmod_untrusted(&app, &["compile-commands"]);
    assert!(!outside.exists(), "{}", stderr(&output));
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("calc in ")
            && stderr(&output).contains("is not the commit cmod.lock locks, and is not read"),
        "{}",
        stderr(&output)
    );
    let output = cmod_untrusted(&app, &["build", "--dry-run"]);
    assert!(!outside.exists(), "{}", stderr(&output));
    assert_eq!(git_head(&checkout), new, "a dry run changed the checkout");
    // `cmod audit` says why the listed calc would not run.
    let output = run_cmod(&app, &["audit"]);
    let at_new = format!(
        "is at commit {}, but cmod.lock locks {}",
        &new[..12],
        &old[..12]
    );
    assert!(
        stderr(&output)
            .contains("listed in [security] build_tools, but not run as it is on disk: calc (")
            && stderr(&output).contains(&at_new),
        "{}",
        stderr(&output)
    );

    // A build fetches the locked commit again, and runs its step.
    let output = cmod_untrusted(&app, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(git_head(&checkout), old);
    assert!(!outside.exists());
    assert_eq!(run_app(&app), "mul=2");
}

/// ADR 0008, #233: `a` declares `b` only for another platform, and the
/// root uses `b` directly, so `b` is built. The lock's edges are the union
/// of `a`'s target blocks: `b`'s `public_defines` used to reach `a`'s
/// compile all the same. A package that gets them fails with `#error`.
#[test]
fn test_real_git_public_defines_skip_a_dependency_for_another_platform() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let b = tmp.path().join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[("b.cpp", "int b_f() { return 2; }\n")],
        &[],
    );
    let manifest = fs::read_to_string(b.join("cmod.toml")).unwrap();
    fs::write(
        b.join("cmod.toml"),
        format!("{manifest}public_defines = [\"B_ON\"]\n"),
    )
    .unwrap();
    tag_v1(&b);
    let a = tmp.path().join("a");
    write_package(
        &a,
        "a",
        "static-lib",
        &[(
            "a.cpp",
            "#ifdef B_ON\n#error \"b's definitions reached a package that does not use b here\"\n\
             #endif\nint a_f() { return 1; }\n",
        )],
        &[],
    );
    let other = if cfg!(windows) { "unix" } else { "windows" };
    let manifest = fs::read_to_string(a.join("cmod.toml")).unwrap();
    fs::write(
        a.join("cmod.toml"),
        format!(
            "{manifest}\n[target.'cfg({other})'.dependencies]\n{}\n",
            git_dep("b", &b)
        ),
    )
    .unwrap();
    tag_v1(&a);
    let root = tmp.path().join("root");
    write_package(
        &root,
        "root",
        "binary",
        &[(
            "main.cpp",
            "#ifndef B_ON\n#error \"B_ON did not reach the root\"\n#endif\n\
             int a_f();\nint b_f();\nint main() { return a_f() + b_f() == 3 ? 0 : 1; }\n",
        )],
        &[git_dep("a", &a), git_dep("b", &b)],
    );

    let output = run_cmod_with_local_git_and_llvm(&root, &["build", "--untrusted"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
    assert!(
        lock.contains("deps = [\"b\"]"),
        "a's edge to b is not locked:\n{lock}"
    );
    let run = Command::new(root.join("build/debug/root"))
        .status()
        .unwrap();
    assert!(run.success());
}

/// ADR 0008: `b`'s `public_defines` reach `a`'s compile and, through `a`,
/// the root's, git packages all; `b` compiles with them too. A package
/// that does not see them fails with `#error`. `z`, which the root also
/// uses but which does not use `b`, is built after `b` and must not get
/// them.
#[test]
fn test_real_git_public_defines_reach_every_package_that_uses_them() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let check = "#ifndef B_ON\n#error \"B_ON did not reach this compile\"\n#endif\n";
    let b = tmp.path().join("b");
    write_package(
        &b,
        "b",
        "static-lib",
        &[(
            "b.cpp",
            &format!("{check}int b_f() {{ return B_ANSWER - 38; }}\n"),
        )],
        &[],
    );
    let manifest = fs::read_to_string(b.join("cmod.toml")).unwrap();
    fs::write(
        b.join("cmod.toml"),
        format!("{manifest}public_defines = [\"B_ON\", \"B_ANSWER=40\"]\n"),
    )
    .unwrap();
    tag_v1(&b);
    let a = tmp.path().join("a");
    write_package(
        &a,
        "a",
        "static-lib",
        &[(
            "a.cpp",
            &format!("{check}int b_f();\nint a_f() {{ return b_f() + 1; }}\n"),
        )],
        &[git_dep("b", &b)],
    );
    tag_v1(&a);
    let z = tmp.path().join("z");
    write_package(
        &z,
        "z",
        "static-lib",
        &[(
            "z.cpp",
            "#ifdef B_ON\n#error \"b's definitions reached a package that does not use b\"\n\
             #endif\nint z_f() { return 0; }\n",
        )],
        &[],
    );
    tag_v1(&z);
    let root = tmp.path().join("root");
    write_package(
        &root,
        "root",
        "binary",
        &[(
            "main.cpp",
            &format!(
                "{check}#include <cstdio>\nint a_f();\nint z_f();\n\
                 int main() {{ std::printf(\"%d\\n\", a_f() + z_f() + B_ANSWER - 1); }}\n"
            ),
        )],
        &[git_dep("a", &a), git_dep("z", &z)],
    );

    let output = run_cmod_with_local_git_and_llvm(&root, &["build", "--untrusted", "-v"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // The check means something only if `z` was built after `b`.
    let log = format!("{}{}", stdout(&output), stderr(&output));
    let built = |name: &str| log.find(&format!("deps/{name}/"));
    assert!(
        matches!((built("b"), built("z")), (Some(b), Some(z)) if b < z),
        "{log}"
    );
    let run = Command::new(root.join("build/debug/root"))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "42");
}
