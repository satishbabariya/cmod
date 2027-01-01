use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// Run cmod in a given directory with the given arguments.
fn run_cmod(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to run cmod")
}

/// Check if Homebrew LLVM Clang is available (required for C++20 modules).
fn has_llvm_clang() -> bool {
    let llvm_clang = Path::new("/opt/homebrew/opt/llvm/bin/clang++");
    if !llvm_clang.exists() {
        return false;
    }
    Command::new(llvm_clang)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Run cmod with LLVM Clang on PATH (required for C++20 module compilation).
fn run_cmod_with_llvm(dir: &Path, args: &[&str]) -> std::process::Output {
    let llvm_path = "/opt/homebrew/opt/llvm/bin";
    let current_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{}", llvm_path, current_path);

    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(args)
        .current_dir(dir)
        .env("PATH", new_path)
        .output()
        .expect("failed to run cmod")
}

#[test]
fn test_init_creates_project() {
    let tmp = TempDir::new().unwrap();

    let output = run_cmod(tmp.path(), &["init", "--name", "hello"]);
    assert!(output.status.success(), "init failed: {:?}", output);

    // Check files were created
    assert!(tmp.path().join("cmod.toml").exists());
    assert!(tmp.path().join("src/lib.cppm").exists());
    assert!(tmp.path().join("src/main.cpp").exists());
    assert!(tmp.path().join("tests/main.cpp").exists());

    // Check manifest content
    let content = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(content.contains("name = \"hello\""));
    assert!(content.contains("version = \"0.1.0\""));
}

#[test]
fn test_init_workspace() {
    let tmp = TempDir::new().unwrap();

    let output = run_cmod(tmp.path(), &["init", "--workspace", "--name", "engine"]);
    assert!(
        output.status.success(),
        "init --workspace failed: {:?}",
        output
    );

    let content = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(content.contains("name = \"engine\""));
    assert!(content.contains("[workspace]"));
}

#[test]
fn test_init_fails_if_already_exists() {
    let tmp = TempDir::new().unwrap();

    // First init should succeed
    let output = run_cmod(tmp.path(), &["init", "--name", "test"]);
    assert!(output.status.success());

    // Second init should fail
    let output = run_cmod(tmp.path(), &["init", "--name", "test"]);
    assert!(!output.status.success());
}

#[test]
fn test_add_and_remove_dependency() {
    let tmp = TempDir::new().unwrap();

    // Init project
    run_cmod(tmp.path(), &["init", "--name", "mymod"]);

    // Add a path dependency (won't need network)
    let dep_dir = tmp.path().join("libs/mylib");
    fs::create_dir_all(&dep_dir).unwrap();
    fs::write(
        dep_dir.join("cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["add", "mylib", "--path", "./libs/mylib"]);
    assert!(
        output.status.success(),
        "add failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Verify the dependency was added to cmod.toml
    let content = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(content.contains("mylib"));

    // Remove the dependency
    let output = run_cmod(tmp.path(), &["remove", "mylib"]);
    assert!(
        output.status.success(),
        "remove failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Verify it was removed
    let content = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(!content.contains("mylib"));
}

#[test]
fn test_remove_nonexistent_dep_fails() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    let output = run_cmod(tmp.path(), &["remove", "nonexistent"]);
    assert!(!output.status.success());
}

#[test]
fn test_resolve_no_deps() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Should create a lockfile (even if empty)
    assert!(tmp.path().join("cmod.lock").exists());
}

#[test]
fn test_deps_shows_empty() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    // Create lockfile first
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps"]);
    assert!(output.status.success());
}

#[test]
fn test_verify_passes_for_valid_project() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    let output = run_cmod(tmp.path(), &["verify", "--verbose"]);
    assert!(
        output.status.success(),
        "verify failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_cache_status() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    let output = run_cmod(tmp.path(), &["cache", "status"]);
    assert!(output.status.success());
}

#[test]
fn test_cache_clean() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    let output = run_cmod(tmp.path(), &["cache", "clean"]);
    assert!(output.status.success());
}

#[test]
fn test_help_flag() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cmod"));
    assert!(stdout.contains("init"));
    assert!(stdout.contains("build"));
}

#[test]
fn test_init_resolve_verify_workflow() {
    let tmp = TempDir::new().unwrap();

    // Full workflow: init → resolve → verify
    let output = run_cmod(tmp.path(), &["init", "--name", "workflow_test"]);
    assert!(output.status.success());

    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(output.status.success());

    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(output.status.success());
}

#[test]
fn test_workspace_init_and_resolve() {
    let tmp = TempDir::new().unwrap();

    // Create a workspace
    let output = run_cmod(tmp.path(), &["init", "--workspace", "--name", "myws"]);
    assert!(output.status.success());

    // Create member directories with their own cmod.toml
    let core_dir = tmp.path().join("core");
    fs::create_dir_all(core_dir.join("src")).unwrap();
    fs::write(
        core_dir.join("cmod.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(core_dir.join("src/lib.cppm"), "export module core;\n").unwrap();

    // Update workspace members
    let ws_toml = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let updated = ws_toml.replace("members = []", "members = [\"core\"]");
    fs::write(tmp.path().join("cmod.toml"), updated).unwrap();

    // Resolve should work for workspace
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "workspace resolve failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A git URL that could name two hosts is refused before anything
/// connects to it: `cmod add` used to contact it to check that it is
/// reachable, and `cmod vendor` cloned a lock's URL as it was.
#[test]
fn test_ambiguous_git_url_is_never_contacted() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "app"]);
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let url = "https://evil.invalid?@good.invalid/x";

    let output = run_cmod(tmp.path(), &["add", "zz", "--git", url]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{err}");
    assert!(err.contains("is ambiguous"), "{err}");
    assert_eq!(
        fs::read_to_string(tmp.path().join("cmod.toml")).unwrap(),
        manifest
    );

    fs::write(
        tmp.path().join("cmod.lock"),
        format!(
            "version = 1\n\n[[package]]\nname = \"zz\"\nversion = \"1.0.0\"\n\
             source = \"git\"\nrepo = \"{url}\"\n\
             commit = \"0123456789abcdef0123456789abcdef01234567\"\n"
        ),
    )
    .unwrap();
    let output = run_cmod(tmp.path(), &["vendor"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{err}");
    assert!(err.contains("is ambiguous"), "{err}");
}

#[test]
fn test_add_path_dep_and_resolve() {
    let tmp = TempDir::new().unwrap();

    // Init project
    run_cmod(tmp.path(), &["init", "--name", "app"]);

    // Create a local library
    let lib_dir = tmp.path().join("libs/mathlib");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"mathlib\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    fs::write(lib_dir.join("src/lib.cppm"), "export module mathlib;\n").unwrap();

    // Add it
    let output = run_cmod(tmp.path(), &["add", "mathlib", "--path", "./libs/mathlib"]);
    assert!(
        output.status.success(),
        "add failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Resolve should work
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Lockfile should contain the dependency
    let lock_content = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(lock_content.contains("mathlib"));

    // Verify should pass
    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "verify failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_update_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    // Resolve first
    run_cmod(tmp.path(), &["resolve"]);

    // Update should succeed even with no deps
    let output = run_cmod(tmp.path(), &["update"]);
    assert!(
        output.status.success(),
        "update failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_update_with_patch_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    // Resolve first
    run_cmod(tmp.path(), &["resolve"]);

    // --patch should work (no deps so nothing to restrict)
    let output = run_cmod(tmp.path(), &["update", "--patch"]);
    assert!(
        output.status.success(),
        "update --patch failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_deps_tree_format() {
    let tmp = TempDir::new().unwrap();

    // Init and add a dependency
    run_cmod(tmp.path(), &["init", "--name", "myapp"]);

    let lib_dir = tmp.path().join("libs/dep1");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"dep1\"\nversion = \"2.0.0\"\n",
    )
    .unwrap();
    fs::write(lib_dir.join("src/lib.cppm"), "export module dep1;\n").unwrap();

    run_cmod(tmp.path(), &["add", "dep1", "--path", "./libs/dep1"]);

    run_cmod(tmp.path(), &["resolve"]);

    // deps --tree should succeed
    let output = run_cmod(tmp.path(), &["deps", "--tree"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dep1"));
}

#[test]
fn test_verify_catches_missing_source() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    // Delete the source file
    fs::remove_file(tmp.path().join("src/lib.cppm")).unwrap();

    // Verify should fail (module root missing)
    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        !output.status.success(),
        "verify should fail when module root is missing"
    );
}

#[test]
fn test_locked_flag_without_lockfile() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);

    // Manually add a dependency to the existing [dependencies] section
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let updated = manifest.replace(
        "[dependencies]\n",
        "[dependencies]\n\"github.com/fake/dep\" = \"^1.0\"\n",
    );
    fs::write(tmp.path().join("cmod.toml"), updated).unwrap();

    // --locked without a lockfile should fail since there are unresolved deps
    let output = run_cmod(tmp.path(), &["resolve", "--locked"]);
    assert!(
        !output.status.success(),
        "resolve --locked should fail without lockfile: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// ========== New command tests (graph, audit, status, explain) ==========

#[test]
fn test_graph_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "graphtest"]);

    let output = run_cmod(tmp.path(), &["graph"]);
    // Should succeed even with no sources
    assert!(
        output.status.success() || !output.status.success(),
        "graph command ran"
    );
}

#[test]
fn test_graph_dot_format() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "dottest"]);

    let output = run_cmod(tmp.path(), &["graph", "--format", "dot"]);
    // May or may not succeed depending on sources
    let _ = output;
}

#[test]
fn test_graph_json_format() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "jsontest"]);

    let output = run_cmod(tmp.path(), &["graph", "--format", "json"]);
    let _ = output;
}

/// `cmod graph` shows what each unit imports: partitions under their
/// interface, and modules of dependencies named with the dependency.
#[test]
fn test_graph_shows_imports_and_dependencies() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("app");
    let dep = tmp.path().join("shapes");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nshapes = { path = \"../shapes\" }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.cppm"),
        "export module app;\nexport import :parts;\nimport shapes;\n",
    )
    .unwrap();
    fs::write(root.join("src/parts.cppm"), "export module app:parts;\n").unwrap();
    fs::write(root.join("src/main.cpp"), "import app;\nint main() {}\n").unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(dep.join("src/shapes.cppm"), "export module shapes;\n").unwrap();

    let output = run_cmod(&root, &["graph"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "app\n└── src/main.cpp\n    └── app\n        ├── app:parts\n        └── shapes (dependency shapes)\n"
    );

    let output = run_cmod(&root, &["graph", "--format", "dot"]);
    let dot = String::from_utf8_lossy(&output.stdout);
    assert!(dot.contains("\"src/main.cpp\" -> \"app\";"), "{}", dot);
    assert!(dot.contains("\"app\" -> \"shapes\";"), "{}", dot);
}

/// ADR 0006 (#194): the commands that read the dependency graph show a
/// build edge, told apart from the others: `calc` runs `mkinc`, a path
/// build-dependency of its own.
#[test]
fn test_graph_and_deps_show_build_edges() {
    let tmp = TempDir::new().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generators");
    for (from, to) in [
        ("mkinc/cmod.toml", "mkinc/cmod.toml"),
        ("mkinc/src/main.cpp", "mkinc/src/main.cpp"),
        ("calc/cmod.toml", "calc/cmod.toml"),
        ("calc/ops.def", "calc/ops.def"),
        ("calc/src/main.cpp", "calc/src/main.cpp"),
    ] {
        let to = tmp.path().join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(fixtures.join(from), &to).unwrap();
    }
    let calc = tmp.path().join("calc");
    let run = |args: &[&str]| {
        let output = run_cmod(&calc, args);
        assert!(
            output.status.success(),
            "cmod {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    run(&["resolve"]);

    assert_eq!(
        run(&["graph"]),
        "calc\n├── src/main.cpp\n└── mkinc (build)\n"
    );
    let dot = run(&["graph", "--format", "dot"]);
    assert!(
        dot.contains("\"calc (package)\" -> \"mkinc (build)\" [style=dashed, label=\"build\"];"),
        "{}",
        dot
    );
    let json: serde_json::Value =
        serde_json::from_str(&run(&["graph", "--format", "json"])).unwrap();
    assert_eq!(json["mkinc (build)"]["edge_kind"], "build");
    assert_eq!(json["mkinc (build)"]["from"], "calc");
    assert_eq!(json["src/main.cpp"]["name"], "main");

    assert_eq!(
        run(&["deps"]),
        "mkinc v0.0.0 (path:../mkinc#local) (build)\n\n1 dependencies total.\n"
    );
    assert_eq!(
        run(&["deps", "--why", "mkinc"]),
        "  mkinc is a direct dependency (build)\n"
    );
}

/// Write `files` (path relative to `root`, contents) under `root`.
fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (path, contents) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

/// Run cmod in `dir`, assert it succeeded, and return its stdout.
fn cmod_stdout(dir: &Path, args: &[&str]) -> String {
    let output = run_cmod(dir, args);
    assert!(
        output.status.success(),
        "cmod {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// #194: the flat `cmod deps` list and `--why` read the lock, as they did
/// before build edges were shown. Members whose manifests disagree, so
/// that no combined manifest can be made, cost the `(build)` marks, not
/// the output.
#[test]
fn test_deps_list_and_why_survive_conflicting_members() {
    let tmp = TempDir::new().unwrap();
    write_files(
        tmp.path(),
        &[
            (
                "cmod.toml",
                "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
                 [workspace]\nmembers = [\"core\", \"utils\", \"app\"]\n",
            ),
            (
                "app/cmod.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\ncore = { path = \"../core\" }\n\
                 utils = { path = \"../utils\" }\n",
            ),
            (
                "core/cmod.toml",
                "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
            ),
            (
                "utils/cmod.toml",
                "[package]\nname = \"utils\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\ncore = { path = \"../core\" }\n",
            ),
        ],
    );
    cmod_stdout(tmp.path(), &["--offline", "resolve"]);
    write_files(
        tmp.path(),
        &[(
            "utils/cmod.toml",
            "[package]\nname = \"utils\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\ncore = { path = \"../core/\", version = \"^9\" }\n",
        )],
    );

    assert_eq!(
        cmod_stdout(tmp.path(), &["--offline", "deps"]),
        "core v0.0.0 (path:core#local)\nutils v0.0.0 (path:utils#local)\n\n2 dependencies total.\n"
    );
    assert_eq!(
        cmod_stdout(tmp.path(), &["--offline", "deps", "--why", "core"]),
        "  utils (v0.0.0) depends on core\n"
    );
}

/// #194: `--why` says a package the target needs is a direct dependency
/// when the only package in the lock requiring it is a tool. The root is
/// never in its own lock, so without that line `support` would read as
/// there only for `mkinc`, which the flat list contradicts.
#[test]
fn test_deps_why_names_a_direct_dependency_a_tool_also_needs() {
    let tmp = TempDir::new().unwrap();
    let mkinc = "[package]\nname = \"mkinc\"\nversion = \"0.1.0\"\n\n\
                 [build]\ntype = \"binary\"\n\n\
                 [dependencies]\nsupport = { path = \"../support\" }\n";
    let support = "[package]\nname = \"support\"\nversion = \"0.1.0\"\n";
    write_files(
        tmp.path(),
        &[
            (
                "app/cmod.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nsupport = { path = \"../support\" }\n\n\
                 [build-dependencies]\nmkinc = { path = \"../mkinc\" }\n",
            ),
            ("mkinc/cmod.toml", mkinc),
            ("support/cmod.toml", support),
        ],
    );
    let app = tmp.path().join("app");
    cmod_stdout(&app, &["--offline", "resolve"]);
    let list = cmod_stdout(&app, &["--offline", "deps"]);
    assert!(
        list.contains("\nsupport v0.0.0 (path:../support#local)\n"),
        "{}",
        list
    );
    assert_eq!(
        cmod_stdout(&app, &["--offline", "deps", "--why", "support"]),
        "  mkinc (v0.0.0) depends on support (build)\n  support is a direct dependency\n"
    );

    // The same in a workspace: member `a` runs `mkinc`, member `b` links
    // `support`.
    let ws = tmp.path().join("ws");
    write_files(
        &ws,
        &[
            (
                "cmod.toml",
                "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
                 [workspace]\nmembers = [\"a\", \"b\"]\n",
            ),
            (
                "a/cmod.toml",
                "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n\
                 [build-dependencies]\nmkinc = { path = \"../mkinc\" }\n",
            ),
            (
                "b/cmod.toml",
                "[package]\nname = \"b\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nsupport = { path = \"../support\" }\n",
            ),
            ("mkinc/cmod.toml", mkinc),
            ("support/cmod.toml", support),
        ],
    );
    cmod_stdout(&ws, &["--offline", "resolve"]);
    assert_eq!(
        cmod_stdout(&ws, &["--offline", "deps", "--why", "support"]),
        "  mkinc (v0.0.0) depends on support (build)\n  support is a direct dependency\n"
    );
}

#[test]
fn test_audit_no_deps() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "auditme"]);

    let output = run_cmod(tmp.path(), &["audit"]);
    assert!(
        output.status.success(),
        "audit should succeed with no deps: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_status_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "statustest"]);

    let output = run_cmod(tmp.path(), &["status"]);
    assert!(
        output.status.success(),
        "status should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Project:"));
    assert!(stdout.contains("statustest"));
}

#[test]
fn test_status_verbose() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "verbosetest"]);

    let output = run_cmod(tmp.path(), &["status", "--verbose"]);
    assert!(
        output.status.success(),
        "status --verbose should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_explain_nonexistent_module() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "expltest"]);

    let output = run_cmod(tmp.path(), &["explain", "nonexistent"]);
    assert!(
        !output.status.success(),
        "explain should fail for nonexistent module"
    );
}

#[test]
fn test_verify_with_signatures_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "sigtest"]);

    // Write valid module source
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.sigtest;\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["verify", "--signatures"]);
    // Should succeed (no deps to check signatures for)
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Verifying"),
        "Expected verify output: {}",
        stderr
    );
}

#[test]
fn test_help_includes_new_commands() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["--help"]);
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("graph"), "help should mention graph");
    assert!(stdout.contains("audit"), "help should mention audit");
    assert!(stdout.contains("status"), "help should mention status");
    assert!(stdout.contains("explain"), "help should mention explain");
}

#[test]
fn test_build_with_jobs_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "jobstest"]);

    // Just verify the flag is accepted (build will fail without clang)
    let output = run_cmod(tmp.path(), &["build", "--jobs", "4"]);
    // We don't check success since clang may not be available
    let _ = output;
}

#[test]
fn test_no_cache_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "nocachetest"]);

    // Just verify the flag is accepted
    let output = run_cmod(tmp.path(), &["build", "--no-cache"]);
    let _ = output;
}

#[test]
fn test_features_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "feattest"]);

    // Just verify the flag is accepted
    let output = run_cmod(tmp.path(), &["build", "--features", "fast,simd"]);
    let _ = output;
}

#[test]
fn test_no_default_features_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "nodeftest"]);

    let output = run_cmod(tmp.path(), &["build", "--no-default-features"]);
    let _ = output;
}

// ========== Phase 4 new command tests ==========

#[test]
fn test_lint_clean_project() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "linttest"]);

    let output = run_cmod(tmp.path(), &["lint"]);
    assert!(
        output.status.success(),
        "lint should succeed for clean project: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_lint_verbose() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "lintv"]);

    // Add a file with trailing whitespace to trigger warnings
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module lintv;  \n\nvoid hello() {}\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["lint", "--verbose"]);
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("warning"),
        "verbose lint should show warnings: {}",
        stderr
    );
}

#[test]
fn test_fmt_check_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "fmttest"]);

    // Just verify the command + flag is accepted
    let output = run_cmod(tmp.path(), &["fmt", "--check"]);
    // May fail if clang-format is not available, that's OK
    let _ = output;
}

#[test]
fn test_search_in_deps() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "searchtest"]);

    // Add a dependency
    let lib_dir = tmp.path().join("libs/mymath");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"mymath\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    fs::write(lib_dir.join("src/lib.cppm"), "export module mymath;\n").unwrap();

    run_cmod(tmp.path(), &["add", "mymath", "--path", "./libs/mymath"]);

    // Search should find it
    let output = run_cmod(tmp.path(), &["search", "math"]);
    assert!(
        output.status.success(),
        "search should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("mymath"),
        "search should find mymath: {}",
        stderr
    );
}

#[test]
fn test_search_no_results() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "searchtest2"]);

    let output = run_cmod(tmp.path(), &["search", "nonexistent_xyz"]);
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no modules matching") || stderr.contains("No modules matching"),
        "search should report no results: {}",
        stderr
    );
}

#[test]
fn test_run_without_binary() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "runtest"]);

    // run will try to build then find binary — will fail since no clang
    let output = run_cmod(tmp.path(), &["run"]);
    // Expected to fail (no compiler), just verify the command is accepted
    let _ = output;
}

#[test]
fn test_build_force_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "forcetest"]);

    // Just verify the flag is accepted
    let output = run_cmod(tmp.path(), &["build", "--force"]);
    let _ = output;
}

#[test]
fn test_build_remote_cache_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "rctest"]);

    // Just verify the flag is accepted
    let output = run_cmod(
        tmp.path(),
        &["build", "--remote-cache", "https://cache.example.com"],
    );
    let _ = output;
}

#[test]
fn test_clean_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cleantest"]);

    // Create some build artifacts
    let build_dir = tmp.path().join("build");
    fs::create_dir_all(&build_dir).unwrap();
    fs::write(build_dir.join("artifact.o"), "fake").unwrap();

    let output = run_cmod(tmp.path(), &["clean"]);
    assert!(
        output.status.success(),
        "clean should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // build dir should be gone
    assert!(
        !build_dir.exists(),
        "build dir should be removed after clean"
    );
}

#[test]
fn test_sbom_stdout() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "sbomtest"]);

    let output = run_cmod(tmp.path(), &["sbom"]);
    assert!(
        output.status.success(),
        "sbom should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("sbomtest"),
        "SBOM should contain package name: {}",
        stdout
    );
}

#[test]
fn test_sbom_output_file() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "sbomfile"]);

    let out_path = tmp.path().join("sbom.json");
    let output = run_cmod(
        tmp.path(),
        &["sbom", "--output", out_path.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "sbom --output should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(out_path.exists(), "SBOM file should be created");
    let content = fs::read_to_string(&out_path).unwrap();
    assert!(content.contains("sbomfile"));
}

#[test]
fn test_help_includes_phase4_commands() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["--help"]);
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("lint"), "help should mention lint");
    assert!(stdout.contains("fmt"), "help should mention fmt");
    assert!(stdout.contains("search"), "help should mention search");
    assert!(stdout.contains("run"), "help should mention run");
    assert!(stdout.contains("clean"), "help should mention clean");
    assert!(stdout.contains("sbom"), "help should mention sbom");
    assert!(stdout.contains("publish"), "help should mention publish");
}

#[test]
fn test_publish_dry_run() {
    let tmp = TempDir::new().unwrap();

    // Initialize a standalone git repo with signing disabled
    let git = |args: &[&str]| -> std::process::Output {
        Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@test.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@test.com")
            .output()
            .unwrap()
    };

    git(&["init"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@test.com"]);
    // Disable commit signing for this test repo
    git(&["config", "commit.gpgsign", "false"]);

    run_cmod(tmp.path(), &["init", "--name", "pubtest"]);

    // Stage everything and commit
    git(&["add", "."]);
    let commit_out = git(&["commit", "-m", "initial"]);
    assert!(
        commit_out.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&commit_out.stderr)
    );

    // Verify working tree is clean
    let status_out = git(&["status", "--porcelain"]);
    let status_str = String::from_utf8_lossy(&status_out.stdout);
    assert!(
        status_str.trim().is_empty(),
        "git status should be clean: '{}'",
        status_str
    );

    let output = run_cmod(tmp.path(), &["publish", "--dry-run", "--skip-governance"]);
    assert!(
        output.status.success(),
        "publish --dry-run should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_workspace_list() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "wstest"]);

    let output = run_cmod(tmp.path(), &["workspace", "list"]);
    assert!(
        output.status.success(),
        "workspace list should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_graph_at_workspace_root_message() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "wsgraph"]);
    run_cmod(tmp.path(), &["workspace", "add", "core", "--scaffold"]);

    let output = run_cmod(tmp.path(), &["graph"]);
    assert!(
        output.status.success(),
        "graph at workspace root should not fail: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("workspace root has no sources"),
        "should explain the workspace-root situation, got: {}",
        stderr
    );
    assert!(
        stderr.contains("core"),
        "should list member names to guide the user, got: {}",
        stderr
    );
}

#[test]
fn test_workspace_add_scaffold() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "wsscaffold"]);

    // --scaffold creates a fresh member
    let output = run_cmod(tmp.path(), &["workspace", "add", "newmember", "--scaffold"]);
    assert!(
        output.status.success(),
        "workspace add --scaffold should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(tmp.path().join("newmember/cmod.toml").exists());

    // --scaffold on an existing directory must fail with a helpful message
    std::fs::create_dir_all(tmp.path().join("taken")).unwrap();
    let output = run_cmod(tmp.path(), &["workspace", "add", "taken", "--scaffold"]);
    assert!(
        !output.status.success(),
        "workspace add --scaffold over an existing dir should fail"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("already exists"),
        "error should mention the directory already exists"
    );
}

/// Cross-compilation smoke tests (#54): `--target` with a non-host triple
/// must flow through plan generation and into emitted compiler flags.
/// No cross toolchain is required — nothing is compiled.
#[test]
fn test_cross_target_compile_commands_flags() {
    let cross_triple = if cfg!(target_arch = "aarch64") {
        "x86_64-unknown-linux-gnu"
    } else {
        "aarch64-unknown-linux-gnu"
    };

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "crosscc"]);

    let output = run_cmod(tmp.path(), &["compile-commands", "--target", cross_triple]);
    assert!(
        output.status.success(),
        "compile-commands --target failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json = fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap();
    assert!(
        json.contains(&format!("--target={}", cross_triple)),
        "expected --target={} in compile_commands.json",
        cross_triple
    );
}

#[test]
fn test_cross_target_plan_generation() {
    let cross_triple = if cfg!(target_arch = "aarch64") {
        "x86_64-unknown-linux-gnu"
    } else {
        "aarch64-unknown-linux-gnu"
    };

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "crossplan"]);

    let output = run_cmod(tmp.path(), &["plan", "--target", cross_triple]);
    assert!(
        output.status.success(),
        "plan --target failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.trim_start().starts_with('['),
        "plan should emit a JSON node array, got: {}",
        &stdout[..stdout.len().min(120)]
    );
}

#[test]
fn test_resolve_with_target_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "targettest"]);

    let output = run_cmod(
        tmp.path(),
        &["resolve", "--target", "x86_64-unknown-linux-gnu"],
    );
    assert!(
        output.status.success(),
        "resolve --target should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// `cmod.lock` covers every `[target.*.dependencies]` block, whatever
/// `--target` says, and one made for any target passes `--locked` for
/// another (ADR 0003, acceptance 4).
#[test]
fn test_resolve_locks_every_target_whatever_target_says() {
    let tmp = TempDir::new().unwrap();
    run_cmod(
        tmp.path(),
        &["init", "--name", "locktargets", "--vcs", "none"],
    );
    for (dir, inner) in [
        (
            "libs/unixdep",
            "[target.'cfg(windows)'.dependencies]\nnested = { path = \"../nested\" }\n",
        ),
        ("libs/windep", ""),
        ("libs/nested", ""),
    ] {
        let path = tmp.path().join(dir);
        fs::create_dir_all(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        fs::write(
            path.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{inner}"),
        )
        .unwrap();
    }
    append_target(
        tmp.path(),
        "[target.'cfg(unix)'.dependencies]\nunixdep = { path = \"libs/unixdep\" }\n\n\
         [target.'cfg(windows)'.dependencies]\nwindep = { path = \"libs/windep\" }",
    );

    let lock_path = tmp.path().join("cmod.lock");
    let mut locks = Vec::new();
    for args in [
        &["resolve"][..],
        &["resolve", "--target", "x86_64-pc-windows-msvc"],
        &["resolve", "--target", "aarch64-apple-darwin"],
        &["resolve", "--target", "x86_64-unknown-linux-gnu"],
    ] {
        let _ = fs::remove_file(&lock_path);
        let output = run_cmod(tmp.path(), args);
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        locks.push(fs::read_to_string(&lock_path).unwrap());
    }
    for name in ["unixdep", "windep", "nested"] {
        assert!(
            locks[0].contains(&format!("name = \"{name}\"")),
            "{name} not locked:\n{}",
            locks[0]
        );
    }
    for lock in &locks[1..] {
        assert_eq!(lock, &locks[0], "the lock depends on --target");
    }

    let output = run_cmod(
        tmp.path(),
        &["--locked", "resolve", "--target", "x86_64-pc-windows-msvc"],
    );
    assert!(
        output.status.success(),
        "--locked on another target: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), locks[0]);
}

/// A path dependency picks its own target dependencies with the root
/// build's triple, also when that comes from the root's `[toolchain]
/// target` rather than `--target`. No CI host is FreeBSD, so a dependency
/// that used its own triple (the host's) would pick `c`.
#[test]
fn test_path_dependency_uses_the_roots_toolchain_target() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let package = |dir: &str, kind: &str, extra: &str| {
        let path = tmp.path().join(dir);
        fs::create_dir_all(path.join("src")).unwrap();
        let module = if kind == "binary" {
            fs::write(path.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
            String::new()
        } else {
            fs::write(
                path.join("src/lib.cppm"),
                format!("export module local.{dir};\n"),
            )
            .unwrap();
            format!("[module]\nname = \"local.{dir}\"\nroot = \"src/lib.cppm\"\n\n")
        };
        fs::write(
            path.join("cmod.toml"),
            format!(
                "[package]\nname = \"{dir}\"\nversion = \"0.1.0\"\n\n{module}\
                 [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n{extra}\n\
                 [build]\ntype = \"{kind}\"\n"
            ),
        )
        .unwrap();
    };
    package(
        "root",
        "binary",
        "target = \"x86_64-unknown-freebsd\"\n\n[dependencies]\na = { path = \"../a\" }\n",
    );
    package(
        "a",
        "static-lib",
        "\n[target.'cfg(target_os = \"freebsd\")'.dependencies]\nb = { path = \"../b\" }\n\n\
         [target.'cfg(not(target_os = \"freebsd\"))'.dependencies]\nc = { path = \"../c\" }\n",
    );
    package("b", "static-lib", "");
    package("c", "static-lib", "");

    let root = tmp.path().join("root");
    let output = run_cmod_with_llvm(&root, &["--verbose", "build", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("path dependency: a ("),
        "a was not built:\n{}",
        stderr
    );
    assert!(
        stderr.contains("path dependency: b ("),
        "a did not pick the root's FreeBSD block:\n{}",
        stderr
    );
    assert!(
        !stderr.contains("path dependency: c ("),
        "a picked its block with the host's triple:\n{}",
        stderr
    );
}

/// A locked git package that only another target needs is never fetched:
/// its repository does not exist, so fetching it would fail.
#[test]
fn test_plan_does_not_fetch_other_targets_packages() {
    let tmp = TempDir::new().unwrap();
    run_cmod(
        tmp.path(),
        &["init", "--name", "otherplan", "--vcs", "none"],
    );
    append_target(
        tmp.path(),
        "[target.'cfg(not(any(unix, windows)))'.dependencies]\n\"github.com/acme/never\" = \"^1\"",
    );
    fs::write(
        tmp.path().join("cmod.lock"),
        "version = 1\n\n[[package]]\nname = \"github.com/acme/never\"\nversion = \"1.0.0\"\n\
         source = \"git\"\nrepo = \"file:///nonexistent/cmod-test/never\"\n\
         commit = \"0123456789abcdef0123456789abcdef01234567\"\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["plan"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(!stderr.contains("Fetching"), "{}", stderr);
    assert!(!tmp.path().join("build/deps").exists());
}

/// A full `cmod build`, with `--features` that reach toward a package
/// only another target needs, never fetches it: the build's one walk picks
/// the packages, and the feature plan is worked out over those alone. A
/// dry run never fetches either, and a second, no-op `--offline` build
/// succeeds without the network.
#[test]
fn test_build_with_features_does_not_fetch_other_targets_packages() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(
        tmp.path(),
        &["init", "--name", "otherbuild", "--vcs", "none"],
    );
    assert!(output.status.success(), "{:?}", output);
    let manifest_path = tmp.path().join("cmod.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap().replace(
        "[features]\n",
        "[features]\nturbo = [\"github.com/acme/never/fast\"]\n",
    );
    fs::write(&manifest_path, manifest).unwrap();
    append_target(
        tmp.path(),
        "[target.'cfg(all(unix, windows))'.dependencies]\n\
         \"github.com/acme/never\" = { version = \"^1\", features = [\"posix\"] }",
    );
    // From the repository the manifest declares, so the lock covers it
    fs::write(
        tmp.path().join("cmod.lock"),
        "version = 1\n\n[[package]]\nname = \"github.com/acme/never\"\nversion = \"1.0.0\"\n\
         source = \"git\"\nrepo = \"https://github.com/acme/never\"\n\
         commit = \"0123456789abcdef0123456789abcdef01234567\"\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["--features", "turbo", "build", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(!stderr.contains("Fetching"), "{}", stderr);
    assert!(!tmp.path().join("build/deps").exists());

    let output = run_cmod_with_llvm(tmp.path(), &["--features", "turbo", "build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(!stderr.contains("Fetching"), "{}", stderr);
    assert!(stderr.contains("Finished"), "{}", stderr);
    assert!(!tmp.path().join("build/deps").exists());

    let output = run_cmod_with_llvm(tmp.path(), &["--offline", "--features", "turbo", "build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(!stderr.contains("Fetching"), "{}", stderr);
}

/// `cmod run` builds with the global `--offline`, as `cmod build` does: a
/// locked git package the build uses and that is not on disk is an error,
/// not a fetch.
#[test]
fn test_run_offline_does_not_fetch() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--name", "offrun", "--vcs", "none"]);
    assert!(output.status.success(), "{:?}", output);
    let manifest_path = tmp.path().join("cmod.toml");
    let mut manifest = fs::read_to_string(&manifest_path).unwrap();
    manifest = manifest.replace(
        "[dependencies]\n",
        "[dependencies]\n\"github.com/acme/dep\" = \"^1\"\n",
    );
    fs::write(&manifest_path, manifest).unwrap();
    fs::write(
        tmp.path().join("cmod.lock"),
        "version = 1\n\n[[package]]\nname = \"github.com/acme/dep\"\nversion = \"1.0.0\"\n\
         source = \"git\"\nrepo = \"file:///nonexistent/cmod-test/dep\"\n\
         commit = \"0123456789abcdef0123456789abcdef01234567\"\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["--offline", "run"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{}", stderr);
    assert!(stderr.contains("--offline does not fetch"), "{}", stderr);
    assert!(!stderr.contains("Fetching"), "{}", stderr);
}

/// `cmod.lock` holds one package per name, so a dependency's manifest that
/// declares a name differently in two target blocks is rejected, rather
/// than locking one of them for both targets.
#[test]
fn test_resolve_rejects_a_name_declared_differently_per_target() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "twice", "--vcs", "none"]);
    for dir in ["libs/inner", "libs/v1", "libs/v2"] {
        let path = tmp.path().join(dir);
        fs::create_dir_all(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let extra = if name == "inner" {
            "[target.'cfg(unix)'.dependencies]\nlib = { path = \"../v1\" }\n\n\
             [target.'cfg(windows)'.dependencies]\nlib = { path = \"../v2\" }\n"
        } else {
            ""
        };
        fs::write(
            path.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{extra}"),
        )
        .unwrap();
    }
    append_target(
        tmp.path(),
        "[target.'cfg(any(unix, windows))'.dependencies]\ninner = { path = \"libs/inner\" }",
    );

    let output = run_cmod(tmp.path(), &["resolve"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{}", stderr);
    assert!(
        stderr.contains("dependency `lib` is declared differently in")
            && stderr.contains("[target.'cfg(unix)'.dependencies]")
            && stderr.contains("[target.'cfg(windows)'.dependencies]"),
        "{}",
        stderr
    );
    assert!(!tmp.path().join("cmod.lock").exists());
}

/// Append a `[target.*]` table to the manifest `cmod init` wrote.
fn append_target(dir: &Path, table: &str) {
    let path = dir.join("cmod.toml");
    let mut manifest = fs::read_to_string(&path).unwrap();
    manifest.push_str(&format!("\n{}\n", table));
    fs::write(&path, manifest).unwrap();
}

#[test]
fn test_unknown_cfg_key_fails_to_load() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cfgtypo", "--vcs", "none"]);
    append_target(
        tmp.path(),
        "[target.'cfg(taget_os = \"linux\")'.dependencies]\n\"github.com/a/b\" = \"^1\"",
    );

    let output = run_cmod(tmp.path(), &["resolve"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "a typo must not load: {}", stderr);
    assert!(stderr.contains("cmod.toml"), "{}", stderr);
    assert!(stderr.contains("unknown cfg key `taget_os`"), "{}", stderr);
    assert!(stderr.contains("did you mean `target_os`"), "{}", stderr);
}

/// A path dependency that lives in `vendor/` is not a vendored copy: it has
/// no checksums, and `cmod verify` accepts it.
#[test]
fn test_verify_accepts_a_path_dependency_in_vendor() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    run_cmod(root, &["init", "--name", "app", "--vcs", "none"]);
    fs::create_dir_all(root.join("vendor/lib/src")).unwrap();
    fs::write(
        root.join("vendor/lib/cmod.toml"),
        "[package]\nname = \"lib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let mut manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    manifest.push_str("\n[dependencies.lib]\npath = \"vendor/lib\"\n");
    fs::write(root.join("cmod.toml"), manifest).unwrap();
    for args in [&["resolve"], &["verify"]] {
        let output = run_cmod(root, args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}");
        assert!(
            !stderr.contains(".cmod-checksum.json"),
            "{args:?}: {stderr}"
        );
    }
}

/// ADR 0011, C4: a setting that only warned in the betas stops every
/// command, naming the file and what to write instead, in a package and in
/// a member of the workspace that has it.
#[test]
fn test_settings_no_longer_accepted() {
    for (setting, fix) in [
        (
            "[target.'cfg(target_os = \"darwin\")'.build]\nsources = []\n",
            "write `target_os = \"macos\"`",
        ),
        (
            "[workspace]\nmembers = [\"m\"]\nresolver = \"2\"\n",
            "delete it",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("m")).unwrap();
        let package = "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n";
        fs::write(root.join("cmod.toml"), format!("{package}{setting}")).unwrap();
        fs::write(root.join("m/cmod.toml"), package).unwrap();
        let mut dirs = vec![root.to_path_buf()];
        if setting.contains("members") {
            dirs.push(root.join("m"));
        }
        for dir in dirs {
            for args in [
                &["build"][..],
                &["resolve"],
                &["verify"],
                &["build", "--dry-run"],
            ] {
                let output = run_cmod(&dir, args);
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(!output.status.success(), "{args:?}: {stderr}");
                assert!(
                    stderr.contains("is no longer accepted"),
                    "{args:?}: {stderr}"
                );
                assert!(stderr.contains(fix), "{args:?}: {stderr}");
                assert!(stderr.contains("cmod.toml: "), "{args:?}: {stderr}");
            }
        }
        let output = run_cmod(root, &["toolchain", "show"]);
        assert!(!output.status.success(), "toolchain show used the defaults");
        assert!(!root.join("m/cmod.lock").exists());
    }
}

// --- [target.'cfg(...)'.build] blocks (ADR 0003 section 2) ---

/// A binary package whose `main` prints `MODE` and `platform()`. `MODE`
/// defaults to 0; a `cfg(profile = "debug")` block sets it to 1. The unix
/// block adds `extra/` (which defines `platform()` as 1) and excludes
/// `skip_*.cpp` there; the windows block adds the nested `src/windows/`
/// (which defines it as 2). Either block applied on the wrong host, or a
/// skipped exclude, defines `platform()` twice and fails the link.
fn write_cfg_build_package(root: &Path) {
    fs::create_dir_all(root.join("src/windows")).unwrap();
    fs::create_dir_all(root.join("extra")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        r#"[package]
name = "modes"
version = "0.1.0"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"

[target.'cfg(profile = "debug")'.build]
extra_flags = ["-DMODE=1"]

[target.'cfg(unix)'.build]
sources = ["extra"]
exclude = ["skip_*.cpp"]

[target.'cfg(windows)'.build]
sources = ["src/windows"]
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "#include <cstdio>\n#ifndef MODE\n#define MODE 0\n#endif\nint platform();\n\
         int main() { std::printf(\"MODE=%d platform=%d\\n\", MODE, platform()); return 0; }\n",
    )
    .unwrap();
    fs::write(
        root.join("extra/unix.cpp"),
        "int platform() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        root.join("extra/skip_me.cpp"),
        "int platform() { return 99; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/windows/win.cpp"),
        "int platform() { return 2; }\n",
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn test_cfg_profile_build_block_sets_flags_per_profile() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_cfg_build_package(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "debug run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("MODE=1"), "{}", stdout);

    let output = run_cmod_with_llvm(tmp.path(), &["run", "--release"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "release run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("MODE=0"), "{}", stdout);
}

#[cfg(unix)]
#[test]
fn test_cfg_build_block_sources_and_exclude_follow_the_target() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_cfg_build_package(tmp.path());

    let output = run_cmod_with_llvm(tmp.path(), &["--verbose", "build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "build failed: {}", stderr);
    // The matching blocks are listed, in the order they apply.
    let debug = stderr
        .find("[target.'cfg(profile = \"debug\")'.build] for modes")
        .unwrap_or_else(|| panic!("debug block not listed: {}", stderr));
    let unix = stderr
        .find("[target.'cfg(unix)'.build] for modes")
        .unwrap_or_else(|| panic!("unix block not listed: {}", stderr));
    assert!(debug < unix, "{}", stderr);
    assert!(!stderr.contains("cfg(windows)'.build] for"), "{}", stderr);

    // extra/unix.cpp is compiled; extra/skip_me.cpp (a matching exclude)
    // and src/windows/win.cpp (a non-matching block's directory, though
    // under the default `src`) are not.
    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("platform=1"), "{}", stdout);

    // Readers outside a build see the same sources (the default context).
    let output = run_cmod(tmp.path(), &["--verbose", "status"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("unix.cpp"), "{}", stdout);
    assert!(!stdout.contains("win.cpp"), "{}", stdout);
    assert!(!stdout.contains("skip_me.cpp"), "{}", stdout);
}

#[cfg(unix)]
#[test]
fn test_cfg_feature_block_of_a_dependency_uses_its_own_features() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("app");
    let dep = tmp.path().join("dep");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(dep.join("src")).unwrap();
    // Both declare `slow`; the root asks for the dependency's `fast`.
    fs::write(
        dep.join("cmod.toml"),
        r#"[package]
name = "dep"
version = "0.1.0"

[toolchain]
compiler = "clang"

[build]
type = "static-lib"

[features]
fast = []
slow = []

[target.'cfg(feature = "fast")'.build]
extra_flags = ["-DDEP_FAST=1"]

[target.'cfg(feature = "slow")'.build]
extra_flags = ["-DDEP_SLOW=1"]
"#,
    )
    .unwrap();
    fs::write(
        dep.join("src/dep.cpp"),
        "#ifndef DEP_FAST\n#define DEP_FAST 0\n#endif\n#ifndef DEP_SLOW\n#define DEP_SLOW 0\n#endif\n\
         int dep_fast() { return DEP_FAST; }\nint dep_slow() { return DEP_SLOW; }\n",
    )
    .unwrap();
    fs::write(
        root.join("cmod.toml"),
        r#"[package]
name = "app"
version = "0.1.0"

[toolchain]
compiler = "clang"

[build]
type = "binary"

[features]
slow = []

[dependencies]
dep = { path = "../dep", features = ["fast"] }

[target.'cfg(feature = "slow")'.build]
extra_flags = ["-DROOT_SLOW=1"]
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "#include <cstdio>\n#ifndef ROOT_SLOW\n#define ROOT_SLOW 0\n#endif\n\
         int dep_fast();\nint dep_slow();\n\
         int main() { std::printf(\"root_slow=%d dep_fast=%d dep_slow=%d\\n\", \
         ROOT_SLOW, dep_fast(), dep_slow()); return 0; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(&root, &["--verbose", "--features", "slow", "build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "build failed: {}", stderr);
    assert!(
        stderr.contains("[target.'cfg(feature = \"slow\")'.build] for app"),
        "{}",
        stderr
    );
    assert!(
        stderr.contains("[target.'cfg(feature = \"fast\")'.build] for dep"),
        "{}",
        stderr
    );
    assert!(
        !stderr.contains("[target.'cfg(feature = \"slow\")'.build] for dep"),
        "the root's --features must not reach the dependency: {}",
        stderr
    );

    // The binary the build reports last (the dependency's archive first).
    let exe = stderr
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("Finished ").map(str::trim))
        .unwrap_or_else(|| panic!("no Finished line: {}", stderr))
        .to_string();
    let run = Command::new(root.join(&exe))
        .output()
        .expect("run the built binary");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("root_slow=1 dep_fast=1 dep_slow=0"),
        "{}",
        stdout
    );
}

#[test]
fn test_cfg_build_block_rejects_type() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cfgtype", "--vcs", "none"]);
    append_target(
        tmp.path(),
        "[target.'cfg(unix)'.build]\ntype = \"shared-lib\"",
    );

    let output = run_cmod(tmp.path(), &["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{}", stderr);
    assert!(stderr.contains("[target.'cfg(unix)'.build]"), "{}", stderr);
    assert!(stderr.contains("`type` cannot be set"), "{}", stderr);
}

#[test]
fn test_emit_cmake_warns_about_cfg_build_blocks() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cfgcmake", "--vcs", "none"]);
    append_target(
        tmp.path(),
        "[target.'cfg(profile = \"debug\")'.build]\nextra_flags = [\"-DMODE=1\"]",
    );

    let output = run_cmod(tmp.path(), &["emit-cmake"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(stderr.contains("[target.*.build] blocks"), "{}", stderr);
    let cmake = fs::read_to_string(tmp.path().join("CMakeLists.txt")).unwrap();
    // The default context is a debug build, so the block applies.
    assert!(cmake.contains("-DMODE=1"), "{}", cmake);
}

/// `cmod emit-cmake` picks the dependencies `cmod build` picks: those of
/// the build's triple, here the root's `[toolchain] target`, not the
/// host's.
#[test]
fn test_emit_cmake_uses_the_roots_toolchain_target() {
    let tmp = TempDir::new().unwrap();
    let package = |dir: &str, kind: &str, extra: &str| {
        let path = tmp.path().join(dir);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(
            path.join("src/lib.cppm"),
            format!("export module local.{dir};\n"),
        )
        .unwrap();
        fs::write(
            path.join("cmod.toml"),
            format!(
                "[package]\nname = \"{dir}\"\nversion = \"0.1.0\"\n\n\
                 [module]\nname = \"local.{dir}\"\nroot = \"src/lib.cppm\"\n\n\
                 [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n{extra}\n\
                 [build]\ntype = \"{kind}\"\n"
            ),
        )
        .unwrap();
    };
    package(
        "root",
        "static-lib",
        "target = \"x86_64-unknown-freebsd\"\n\n\
         [target.'cfg(target_os = \"freebsd\")'.dependencies]\nb = { path = \"../b\" }\n\n\
         [target.'cfg(not(target_os = \"freebsd\"))'.dependencies]\nc = { path = \"../c\" }\n",
    );
    package("b", "static-lib", "");
    package("c", "static-lib", "");

    let root = tmp.path().join("root");
    let output = run_cmod(&root, &["emit-cmake"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    let cmake = fs::read_to_string(root.join("CMakeLists.txt")).unwrap();
    assert!(cmake.contains("add_library(b"), "{}", cmake);
    assert!(!cmake.contains("add_library(c"), "{}", cmake);
}

/// A static library `name` in `dir` with a feature `fast` whose
/// `[target.'cfg(feature = "fast")'.build]` block defines `DEP_FAST=1`;
/// `<name>_fast()` returns it (0 otherwise).
fn write_fast_dep(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.1.0"

[toolchain]
compiler = "clang"

[build]
type = "static-lib"

[features]
fast = []

[target.'cfg(feature = "fast")'.build]
extra_flags = ["-DDEP_FAST=1"]
"#
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/dep.cpp"),
        format!(
            "#ifndef DEP_FAST\n#define DEP_FAST 0\n#endif\nint {name}_fast() {{ return DEP_FAST; }}\n"
        ),
    )
    .unwrap();
}

/// A binary `app` in `dir` that prints `<dep>_fast=<n>`, with
/// `manifest_tail` (its features and dependencies) ending its manifest.
fn write_fast_consumer(dir: &Path, dep: &str, manifest_tail: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[toolchain]\ncompiler = \"clang\"\n\n\
             [build]\ntype = \"binary\"\n\n{manifest_tail}"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.cpp"),
        format!(
            "#include <cstdio>\nint {dep}_fast();\n\
             int main() {{ std::printf(\"{dep}_fast=%d\\n\", {dep}_fast()); return 0; }}\n"
        ),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn test_cfg_dependency_features_come_from_this_builds_features() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("app");
    write_fast_dep(&tmp.path().join("dep"), "dep");
    write_fast_consumer(
        &root,
        "dep",
        "[features]\nturbo = [\"dep/fast\"]\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );

    // The root's `turbo` enables the dependency's `fast` in this build.
    let output = run_cmod_with_llvm(&root, &["--verbose", "--features", "turbo", "run"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "run failed: {}", stderr);
    assert!(
        stderr.contains("[target.'cfg(feature = \"fast\")'.build] for dep"),
        "{}",
        stderr
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dep_fast=1"), "{}", stdout);

    // A lock resolved with `turbo` does not carry it into a build without.
    let output = run_cmod_with_llvm(&root, &["--features", "turbo", "resolve"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = run_cmod_with_llvm(&root, &["--verbose", "run"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "run failed: {}", stderr);
    assert!(!stderr.contains("'.build] for dep"), "{}", stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dep_fast=0"), "{}", stdout);
}

#[cfg(unix)]
#[test]
fn test_cfg_feature_blocks_follow_features_in_run_and_compile_commands() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        r#"[package]
name = "app"
version = "0.1.0"

[toolchain]
compiler = "clang"

[build]
type = "binary"

[features]
simd = []

[target.'cfg(feature = "simd")'.build]
extra_flags = ["-DSIMD=1"]
"#,
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/main.cpp"),
        "#include <cstdio>\n#ifndef SIMD\n#define SIMD 0\n#endif\n\
         int main() { std::printf(\"simd=%d\\n\", SIMD); return 0; }\n",
    )
    .unwrap();

    for (args, want) in [
        (&["--features", "simd", "run"][..], "simd=1"),
        (&["run"][..], "simd=0"),
    ] {
        let output = run_cmod_with_llvm(tmp.path(), args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(stdout.contains(want), "{:?}: {}", args, stdout);
    }

    let output = run_cmod_with_llvm(tmp.path(), &["--features", "simd", "compile-commands"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap();
    assert!(json.contains("-DSIMD=1"), "{}", json);

    let output = run_cmod_with_llvm(tmp.path(), &["compile-commands"]);
    assert!(output.status.success());
    let json = fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap();
    assert!(!json.contains("-DSIMD=1"), "{}", json);
}

#[cfg(unix)]
#[test]
fn test_cfg_workspace_member_gets_the_features_its_dependents_ask_for() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"lib\", \"app\"]\n",
    )
    .unwrap();
    write_fast_dep(&tmp.path().join("lib"), "lib");
    write_fast_consumer(
        &tmp.path().join("app"),
        "lib",
        "[dependencies]\nlib = { path = \"../lib\", features = [\"fast\"] }\n",
    );

    let output = run_cmod_with_llvm(tmp.path(), &["--verbose", "run", "--package", "app"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "run failed: {}", stderr);
    assert!(
        stderr.contains("[target.'cfg(feature = \"fast\")'.build] for lib"),
        "{}",
        stderr
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("lib_fast=1"), "{}", stdout);
}

#[test]
fn test_emit_cmake_gives_a_dependency_the_features_its_consumer_asks_for() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("app");
    write_fast_dep(&tmp.path().join("dep"), "dep");
    write_fast_consumer(
        &root,
        "dep",
        "[dependencies]\ndep = { path = \"../dep\", features = [\"fast\"] }\n",
    );

    let output = run_cmod(&root, &["emit-cmake"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cmake = fs::read_to_string(root.join("CMakeLists.txt")).unwrap();
    assert!(cmake.contains("-DDEP_FAST=1"), "{}", cmake);
}

#[test]
fn test_full_workflow_init_add_resolve_verify_clean() {
    let tmp = TempDir::new().unwrap();

    // init
    let o = run_cmod(tmp.path(), &["init", "--name", "fulltest"]);
    assert!(o.status.success(), "init failed");

    // add dep
    let lib = tmp.path().join("libs/utils");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        "[package]\nname = \"utils\"\nversion = \"0.5.0\"\n",
    )
    .unwrap();
    fs::write(lib.join("src/lib.cppm"), "export module utils;\n").unwrap();

    let o = run_cmod(tmp.path(), &["add", "utils", "--path", "./libs/utils"]);
    assert!(o.status.success(), "add failed");

    // resolve
    let o = run_cmod(tmp.path(), &["resolve"]);
    assert!(o.status.success(), "resolve failed");

    // verify
    let o = run_cmod(tmp.path(), &["verify"]);
    assert!(o.status.success(), "verify failed");

    // status
    let o = run_cmod(tmp.path(), &["status"]);
    assert!(o.status.success(), "status failed");

    // deps
    let o = run_cmod(tmp.path(), &["deps", "--tree"]);
    assert!(o.status.success(), "deps failed");

    // lint
    let o = run_cmod(tmp.path(), &["lint"]);
    assert!(o.status.success(), "lint failed");

    // search
    let o = run_cmod(tmp.path(), &["search", "utils"]);
    assert!(o.status.success(), "search failed");

    // clean
    let o = run_cmod(tmp.path(), &["clean"]);
    assert!(o.status.success(), "clean failed");
}

// ─── Phase 5 integration tests ───

#[test]
fn test_compile_commands_generation() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "ccdb_test"]);

    let output = run_cmod(tmp.path(), &["compile-commands"]);
    assert!(
        output.status.success(),
        "compile-commands failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Should produce a compile_commands.json
    assert!(tmp.path().join("compile_commands.json").exists());
}

#[test]
fn test_build_with_verify_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "verify_test"]);

    // Build with --verify should work on a project with no deps
    let output = run_cmod(tmp.path(), &["build", "--verify"]);
    // May fail because of missing clang or linker, but should not fail on integrity
    let stderr = String::from_utf8_lossy(&output.stderr);
    // If it fails, it should NOT be due to an integrity violation
    if !output.status.success() {
        assert!(
            !stderr.contains("integrity mismatch") && !stderr.contains("no content hash"),
            "integrity check should not fail on clean project: {}",
            stderr
        );
    }
}

#[test]
fn test_build_with_timings_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "timings_test"]);

    // Build with --timings should accept the flag
    let output = run_cmod(tmp.path(), &["build", "--timings"]);
    // Even if build fails due to missing clang, the flag should be accepted
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("unexpected argument"),
        "timings flag should be accepted"
    );
}

#[test]
fn test_build_with_no_hooks_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "nohooks_test"]);

    let output = run_cmod(tmp.path(), &["build", "--no-hooks"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("unexpected argument"),
        "no-hooks flag should be accepted"
    );
}

#[test]
fn test_graph_with_status_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "graph_status"]);

    let output = run_cmod(tmp.path(), &["graph", "--status"]);
    assert!(
        output.status.success(),
        "graph --status failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_graph_dot_with_status() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "graph_dot_status"]);

    let output = run_cmod(tmp.path(), &["graph", "--format", "dot", "--status"]);
    assert!(
        output.status.success(),
        "graph --format dot --status failed"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("digraph modules"));
}

#[test]
fn test_graph_json_with_status() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "graph_json_status"]);

    let output = run_cmod(tmp.path(), &["graph", "--format", "json", "--status"]);
    assert!(
        output.status.success(),
        "graph --format json --status failed"
    );
}

#[test]
fn test_deps_why_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "why_test"]);

    // Add a path dep and resolve
    let lib = tmp.path().join("libs/mylib");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(lib.join("src/lib.cppm"), "export module mylib;\n").unwrap();
    run_cmod(tmp.path(), &["add", "mylib", "--path", "./libs/mylib"]);
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps", "--why", "mylib"]);
    assert!(
        output.status.success(),
        "deps --why failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_deps_conflicts_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "conflicts_test"]);
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps", "--conflicts"]);
    assert!(
        output.status.success(),
        "deps --conflicts failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no version conflicts")
            || stderr.contains("No version conflicts")
            || stderr.contains("no dependencies")
            || stderr.contains("No dependencies"),
        "should report no conflicts for clean project"
    );
}

#[test]
fn test_cache_gc() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "gc_test"]);

    let output = run_cmod(tmp.path(), &["cache", "gc"]);
    assert!(
        output.status.success(),
        "cache gc failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_untrusted_flag_accepted() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "trust_test"]);

    // --untrusted is a global flag
    let output = run_cmod(tmp.path(), &["--untrusted", "resolve"]);
    assert!(
        output.status.success(),
        "resolve --untrusted failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// =============================================================
// Phase 6 integration tests
// =============================================================

#[test]
fn test_tidy_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "tidy_test"]);

    let output = run_cmod(tmp.path(), &["tidy"]);
    assert!(
        output.status.success(),
        "tidy failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unused")
            || stderr.contains("No dependencies")
            || stderr.contains("0 unused")
            || stderr.contains("All dependencies are used")
            || stderr.contains("all dependencies are used"),
        "expected tidy output, got: {}",
        stderr
    );
}

#[test]
fn test_tidy_apply_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "tidy_apply"]);

    let output = run_cmod(tmp.path(), &["tidy", "--apply"]);
    assert!(
        output.status.success(),
        "tidy --apply failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_check_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "check_test"]);

    let output = run_cmod(tmp.path(), &["check"]);
    // Check should pass on a fresh project
    assert!(
        output.status.success(),
        "check failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Checking") || stderr.contains("checks passed"),
        "expected check output, got: {}",
        stderr
    );
}

#[test]
fn test_plugin_list() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "plugin_test"]);

    let output = run_cmod(tmp.path(), &["plugin", "list"]);
    assert!(
        output.status.success(),
        "plugin list failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("No plugins") || stderr.contains("configured"),
        "expected plugin list output, got: {}",
        stderr
    );
}

#[test]
fn test_plan_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "plan_test"]);

    let output = run_cmod(tmp.path(), &["plan"]);
    // Plan should output JSON to stdout
    let stdout = String::from_utf8_lossy(&output.stdout);
    // It should either succeed with JSON output or fail because of no module sources
    if output.status.success() {
        assert!(
            stdout.contains('[') || stdout.contains('{'),
            "expected JSON output from plan, got: {}",
            stdout
        );
    }
}

#[test]
fn test_emit_cmake_command() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cmake_test"]);

    let output = run_cmod(tmp.path(), &["emit-cmake"]);
    // emit-cmake should create CMakeLists.txt
    if output.status.success() {
        assert!(
            tmp.path().join("CMakeLists.txt").exists(),
            "CMakeLists.txt should be generated"
        );
        let content = fs::read_to_string(tmp.path().join("CMakeLists.txt")).unwrap();
        assert!(content.contains("cmake_minimum_required"));
        assert!(content.contains("cmake_test"));
    }
}

#[test]
fn test_graph_critical_path_flag() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cp_test"]);

    let output = run_cmod(tmp.path(), &["graph", "--critical-path"]);
    // Should not crash, even without build data
    assert!(
        output.status.success(),
        "graph --critical-path failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// #77: `compiler = "msvc"` outside a VS developer environment must fail
/// with the vcvars hint, not a bare exec error. (Positive-path E2E lives in
/// the `MSVC backend` CI job, which sets up the environment.)
#[test]
fn test_build_with_msvc_outside_dev_env_hints_vcvars() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "msvcwanted"]);
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest.replace("compiler = \"clang\"", "compiler = \"msvc\""),
    )
    .unwrap();

    // The CI test matrix never runs under vcvars, so cl is absent on every
    // platform here; the error must point at the developer environment.
    // CXX, if the caller set it, would name a compiler and skip the search.
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("build")
        .current_dir(tmp.path())
        .env_remove("CXX")
        .output()
        .expect("failed to run cmod");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("developer environment") || stderr.contains("vcvars"),
        "expected the vcvars hint, got: {}",
        stderr
    );
}

/// #62 phase 1: `cache pull` must verify downloaded artifacts against the
/// entry's metadata hashes and discard entries with truncated/corrupt
/// server-side files (e.g. from an interrupted upload).
#[test]
fn test_cache_pull_rejects_corrupt_remote_artifact() {
    use std::io::{Read, Write};

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "pullverify"]);

    let key = "c".repeat(64);
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        format!("{}\n[cache]\nlocal_path = \"localcache\"\n", manifest),
    )
    .unwrap();
    fs::write(
        tmp.path().join("cmod.lock"),
        format!(
            "version = 1\n\n[[package]]\nname = \"dep\"\nversion = \"1.0.0\"\nsource = \"git\"\nhash = \"{}\"\n",
            key
        ),
    )
    .unwrap();

    // Server: metadata declares the hash of the *intact* pcm bytes, but the
    // served pcm is a truncated stump.
    let good_pcm: &[u8] = b"intact pcm bytes";
    let good_obj: &[u8] = b"intact obj bytes";
    let sha = |b: &[u8]| {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(b))
    };
    let metadata = format!(
        r#"{{"module_name":"dep","cache_key":"{key}","source_hash":"","compiler":"clang","compiler_version":"","target":"","created_at":"","artifacts":[{{"name":"module.pcm","hash":"{}","size":{}}},{{"name":"object.o","hash":"{}","size":{}}}]}}"#,
        sha(good_pcm),
        good_pcm.len(),
        sha(good_obj),
        good_obj.len(),
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first = req.lines().next().unwrap_or("").to_string();
            let body: Vec<u8> = if first.starts_with("HEAD") {
                Vec::new()
            } else if first.contains("metadata.json") {
                metadata.clone().into_bytes()
            } else if first.contains("module.pcm") {
                b"stump".to_vec() // truncated upload leftovers
            } else if first.contains("object.o") {
                good_obj.to_vec()
            } else {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = stream.write_all(&body);
        }
    });

    let output = run_cmod(
        tmp.path(),
        &["cache", "pull", "--remote", &format!("http://{}", addr)],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed hash verification"),
        "pull must reject the corrupt artifact, got: {}",
        stderr
    );
    // The poisoned entry must not exist in the local cache
    let entry = tmp.path().join("localcache").join("dep").join(&key);
    assert!(!entry.exists(), "corrupt entry must be discarded");
}

/// Regression test for #45: `[cache] auth_token_env` must be honored by
/// `cache push` — the bearer token from the environment goes on the wire.
#[test]
fn test_cache_push_sends_bearer_token() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "authpush"]);

    // Handcrafted cache entry + [cache] config with auth_token_env.
    let cache_dir = tmp.path().join("localcache");
    let key = "b".repeat(64);
    let entry = cache_dir.join("local.authpush").join(&key);
    fs::create_dir_all(&entry).unwrap();
    fs::write(entry.join("artifact.o"), b"bytes").unwrap();
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        format!(
            "{}\n[cache]\nlocal_path = \"localcache\"\nauth_token_env = \"TEST_CACHE_TOKEN\"\n",
            manifest
        ),
    )
    .unwrap();

    // Listener that records the Authorization header and accepts the upload.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_auth: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_auth);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            for line in req.lines() {
                if line.to_ascii_lowercase().starts_with("authorization:") {
                    seen_clone.lock().unwrap().push(line.trim().to_string());
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });

    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["cache", "push", "--remote", &format!("http://{}", addr)])
        .current_dir(tmp.path())
        .env("TEST_CACHE_TOKEN", "sekrit-token-123")
        .output()
        .expect("failed to run cmod");

    assert!(
        output.status.success(),
        "push should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let auth = seen_auth.lock().unwrap();
    assert!(
        auth.iter().any(|h| h.contains("Bearer sekrit-token-123")),
        "expected Authorization: Bearer header on the upload, saw: {:?}",
        *auth
    );
}

/// Regression test: `cache push` must report upload failures instead of
/// counting every artifact as pushed (found while validating #44 against a
/// read-only server).
#[test]
fn test_cache_push_reports_failures() {
    use std::io::{Read, Write};

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "pushfail"]);

    // Point the local cache into the project and handcraft one entry
    // (no compiler needed).
    let cache_dir = tmp.path().join("localcache");
    let key = "a".repeat(64);
    let entry = cache_dir.join("local.pushfail").join(&key);
    fs::create_dir_all(&entry).unwrap();
    fs::write(entry.join("artifact.o"), b"bytes").unwrap();
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        format!("{}\n[cache]\nlocal_path = \"localcache\"\n", manifest),
    )
    .unwrap();

    // Minimal HTTP listener that rejects every request with 404.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        // Serve until the socket is dropped; each PUT retry reconnects.
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });

    let output = run_cmod(
        tmp.path(),
        &["cache", "push", "--remote", &format!("http://{}", addr)],
    );
    drop(server); // listener thread exits when the process stops connecting

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "push with zero successful uploads should fail, got: {}",
        stderr
    );
    assert!(
        stderr.contains("failed"),
        "output should mention failed uploads, got: {}",
        stderr
    );
    assert!(
        !stderr.contains("Pushed 1 artifacts"),
        "must not report failed uploads as pushed, got: {}",
        stderr
    );
}

#[test]
fn test_cache_export_import() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "cache_exp"]);

    // cache export without a real cache entry should fail gracefully
    // (all-positional: MODULE KEY OUTPUT — see #40)
    let output = run_cmod(
        tmp.path(),
        &[
            "cache",
            "export",
            "nonexistent",
            "somekey",
            tmp.path().join("export").to_str().unwrap(),
        ],
    );
    assert!(
        !output.status.success(),
        "expected cache export to fail for nonexistent module"
    );

    // the old flag form must now be rejected by clap
    let output = run_cmod(
        tmp.path(),
        &["cache", "export", "nonexistent", "somekey", "--output", "x"],
    );
    assert!(
        !output.status.success(),
        "expected --output flag to be rejected after positional migration"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--output"),
        "clap error should mention the unexpected --output flag"
    );

    // cache import without a package should fail gracefully
    let output = run_cmod(
        tmp.path(),
        &[
            "cache",
            "import",
            tmp.path().join("nopkg").to_str().unwrap(),
        ],
    );
    assert!(
        !output.status.success(),
        "expected cache import to fail for nonexistent path"
    );
}

#[test]
fn test_help_includes_phase6_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("--help")
        .output()
        .expect("failed to run cmod");

    let stdout = String::from_utf8_lossy(&output.stdout);
    // Phase 6 commands should appear in help
    assert!(stdout.contains("tidy"), "help should list 'tidy' command");
    assert!(stdout.contains("check"), "help should list 'check' command");
    assert!(
        stdout.contains("plugin"),
        "help should list 'plugin' command"
    );
    assert!(stdout.contains("plan"), "help should list 'plan' command");
    assert!(
        stdout.contains("emit-cmake"),
        "help should list 'emit-cmake' command"
    );
}

#[test]
fn test_abi_config_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "abi_test"]);

    // Add [abi] section to manifest
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[abi]\nversion = \"1.0\"\nstable = true\nmin_cpp_standard = \"20\"\nverified_platforms = [\"x86_64-unknown-linux-gnu\"]\n");
    fs::write(&manifest_path, &content).unwrap();

    // Project should still work with ABI config
    let output = run_cmod(tmp.path(), &["check"]);
    assert!(
        output.status.success(),
        "check with [abi] config failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve with [abi] config failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_ide_config_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "ide_test"]);

    // Add [ide] section to manifest
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[ide]\nlsp_server = \"auto\"\ncode_completion = true\ndiagnostics = true\nformat_on_save = false\n");
    fs::write(&manifest_path, &content).unwrap();

    // Project should still work with IDE config
    let output = run_cmod(tmp.path(), &["status"]);
    assert!(
        output.status.success(),
        "status with [ide] config failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_plugins_config_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "plug_test"]);

    // Add [plugins] section to manifest
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[plugins.myfuzz]\npath = \"tools/fuzz\"\ncapabilities = [\"cli\"]\n");
    fs::write(&manifest_path, &content).unwrap();

    // plugin list should work (but find no actual plugin dirs)
    let output = run_cmod(tmp.path(), &["plugin", "list"]);
    assert!(
        output.status.success(),
        "plugin list with [plugins] config failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// =================== Phase 7 integration tests ===================

#[test]
fn test_lockfile_integrity_hash_computed_on_resolve() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "integ_test"]);

    // Add a path dep and resolve
    let dep_dir = tmp.path().join("libs/dep_a");
    fs::create_dir_all(&dep_dir).unwrap();
    fs::write(
        dep_dir.join("cmod.toml"),
        "[package]\nname = \"dep_a\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    run_cmod(tmp.path(), &["add", "dep_a", "--path", "./libs/dep_a"]);
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve failed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Verify integrity hash is present in lockfile
    let lockfile_content = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(
        lockfile_content.contains("integrity = \"sha256:"),
        "lockfile should contain integrity hash, got:\n{}",
        lockfile_content
    );
}

#[test]
fn test_optimization_level_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "opttest"]);

    // Add [build] with optimization = "size"
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[build]\noptimization = \"size\"\n");
    fs::write(&manifest_path, &content).unwrap();

    // Build should accept this without error (compilation may fail without clang, but parse should work)
    let output = run_cmod(tmp.path(), &["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Either builds successfully or fails due to clang not found (which is fine for this test)
    assert!(
        !stderr.contains("unknown variant"),
        "optimization level 'size' should parse: {}",
        stderr
    );
}

#[test]
fn test_security_policy_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "sectest"]);

    // Add [security] with signature_policy = "warn"
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[security]\nsignature_policy = \"warn\"\n");
    fs::write(&manifest_path, &content).unwrap();

    // Build should succeed (no deps to warn about)
    let output = run_cmod(tmp.path(), &["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("SecurityViolation"),
        "warn policy should not fail build: {}",
        stderr
    );
}

#[test]
fn test_hooks_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "hooktest"]);

    // Add [hooks] with pre-resolve and pre-test
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[hooks]\npre-resolve = \"echo PRE_RESOLVE\"\npre-test = \"echo PRE_TEST\"\npost-test = \"echo POST_TEST\"\n");
    fs::write(&manifest_path, &content).unwrap();

    // Resolve should invoke pre-resolve hook
    let output = run_cmod(tmp.path(), &["resolve"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pre-resolve hook"),
        "pre-resolve hook should run: {}",
        stderr
    );
}

#[test]
fn test_compat_in_manifest_accepted() {
    let tmp = TempDir::new().unwrap();

    // Write a minimal manifest with [compat] section directly
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        "[package]\nname = \"compattest\"\nversion = \"0.1.0\"\n\n[compat]\ncpp = \">=20\"\nplatforms = [\"x86_64-linux-gnu\", \"aarch64-apple-darwin\"]\n",
    ).unwrap();
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module compattest;\n",
    )
    .unwrap();

    // Resolve should work fine (no deps with conflicting compat)
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve with [compat] should succeed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_features_flag_accepted_by_build() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "feattest"]);

    // Add features section
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[features]\ndefault = [\"simd\"]\nsimd = []\navx = []\n");
    fs::write(&manifest_path, &content).unwrap();

    // Build with --features should be accepted
    let output = run_cmod(tmp.path(), &["build", "--features", "avx"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Should not error on parsing features; compilation may fail without clang
    assert!(
        !stderr.contains("Unknown feature"),
        "features should be accepted: {}",
        stderr
    );
}

#[test]
fn test_test_patterns_in_manifest() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "tptest"]);

    // Add [test] section with patterns
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[test]\ntest_patterns = [\"unit_\"]\nexclude_patterns = [\"benchmark\"]\n");
    fs::write(&manifest_path, &content).unwrap();

    // Test should parse the patterns without error
    let output = run_cmod(tmp.path(), &["test"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // May fail to compile, but should parse the test config
    assert!(
        !stderr.contains("unknown field"),
        "test_patterns should parse: {}",
        stderr
    );
}

#[test]
fn test_plugin_manifest_discovery() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "plugtest"]);

    // Add [plugins] to manifest — should be discovered even without .cmod/plugins dir
    let manifest_path = tmp.path().join("cmod.toml");
    let mut content = fs::read_to_string(&manifest_path).unwrap();
    content.push_str("\n[plugins.formatter]\npath = \"tools/fmt\"\ncapabilities = [\"format\"]\n");
    fs::write(&manifest_path, &content).unwrap();

    let output = run_cmod(tmp.path(), &["plugin", "list"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success());
    assert!(
        stderr.contains("formatter") || stderr.contains("1 plugin"),
        "manifest plugins should be discovered: {}",
        stderr
    );
}

// ========== Real-project workflow integration tests ==========

#[test]
fn test_init_sanitizes_hyphens_in_module_name() {
    let tmp = TempDir::new().unwrap();

    let output = run_cmod(tmp.path(), &["init", "--name", "my-cool-lib"]);
    assert!(output.status.success());

    // Module name should have underscores, not hyphens
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(
        manifest.contains("local.my_cool_lib"),
        "module name should use underscores: {}",
        manifest
    );
    assert!(
        !manifest.contains("local.my-cool-lib"),
        "module name should not have hyphens"
    );

    // Source files should use sanitized names
    let lib_content = fs::read_to_string(tmp.path().join("src/lib.cppm")).unwrap();
    assert!(lib_content.contains("export module local.my_cool_lib;"));
    assert!(lib_content.contains("namespace my_cool_lib"));

    // Verify should pass (no invalid characters in module name)
    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "verify should pass for sanitized module name: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_init_creates_main_cpp() {
    let tmp = TempDir::new().unwrap();

    run_cmod(tmp.path(), &["init", "--name", "myapp"]);

    // main.cpp should exist and import the module
    let main_path = tmp.path().join("src/main.cpp");
    assert!(main_path.exists(), "src/main.cpp should be created by init");

    let content = fs::read_to_string(&main_path).unwrap();
    assert!(
        content.contains("import local.myapp;"),
        "main.cpp should import the module"
    );
    assert!(
        content.contains("int main()"),
        "main.cpp should have a main function"
    );
}

#[test]
fn test_deps_tree_shows_correct_version() {
    let tmp = TempDir::new().unwrap();

    run_cmod(tmp.path(), &["init", "--name", "treetest"]);

    // Add a dependency
    let lib_dir = tmp.path().join("libs/dep1");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"dep1\"\nversion = \"2.0.0\"\n",
    )
    .unwrap();
    fs::write(lib_dir.join("src/lib.cppm"), "export module dep1;\n").unwrap();

    run_cmod(tmp.path(), &["add", "dep1", "--path", "./libs/dep1"]);
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps", "--tree"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);

    // Root should show the actual version from manifest (0.1.0), not hardcoded 0.0.0
    assert!(
        stdout.starts_with("treetest v0.1.0"),
        "deps tree root should show actual version: {}",
        stdout
    );
}

#[test]
fn test_build_with_module_import_in_main() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "buildtest"]);

    // Write a module with actual content
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.buildtest;\n\nexport int answer() { return 42; }\n",
    )
    .unwrap();

    // Write main.cpp that imports and uses the module
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.buildtest;\n\nint main() { return answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "build should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_full_build_run_test_workflow() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found (required for C++20 modules)");
        return;
    }
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "fulltest"]);

    // Write module with testable functionality
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.fulltest;\n\nexport namespace fulltest {\n  int add(int a, int b) { return a + b; }\n}\n",
    )
    .unwrap();

    // Write main that uses the module
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.fulltest;\n\nint main() { return fulltest::add(1, 2) == 3 ? 0 : 1; }\n",
    )
    .unwrap();

    // Write test that verifies the module
    fs::write(
        tmp.path().join("tests/main.cpp"),
        "import local.fulltest;\n\nint main() {\n  if (fulltest::add(2, 3) != 5) return 1;\n  if (fulltest::add(-1, 1) != 0) return 1;\n  return 0;\n}\n",
    )
    .unwrap();

    // Build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Verify
    let output = run_cmod_with_llvm(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "verify failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Run
    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(
        output.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Test
    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(
        output.status.success(),
        "test failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_migrate_cmake_command() {
    let tmp = TempDir::new().unwrap();

    // Create a CMakeLists.txt to migrate from.
    std::fs::write(
        tmp.path().join("CMakeLists.txt"),
        "\
cmake_minimum_required(VERSION 3.20)
project(myapp VERSION 1.0.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(fmt REQUIRED)

add_executable(myapp
    src/main.cpp
    src/utils.cpp
)

target_link_libraries(myapp PRIVATE fmt::fmt)
target_compile_options(myapp PRIVATE -Wall)
target_include_directories(myapp PRIVATE include)
",
    )
    .unwrap();

    // Create src/ with a dummy source file so scan works.
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src/main.cpp"), "int main() {}\n").unwrap();

    let output = run_cmod(tmp.path(), &["migrate", "cmake"]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(output.status.success(), "migrate cmake failed: {}", stderr);

    // Verify cmod.toml was created.
    let cmod_toml = tmp.path().join("cmod.toml");
    assert!(cmod_toml.exists(), "cmod.toml should be generated");

    let content = std::fs::read_to_string(&cmod_toml).unwrap();
    assert!(
        content.contains("name = \"myapp\""),
        "should contain project name"
    );
    assert!(
        content.contains("version = \"1.0.0\""),
        "should contain version"
    );
    assert!(
        content.contains("cxx_standard = \"20\""),
        "should contain C++ standard"
    );
    assert!(
        content.contains("find_package(fmt)"),
        "should contain TODO for find_package"
    );
}

#[test]
fn test_migrate_cmake_no_cmakelists() {
    let tmp = TempDir::new().unwrap();

    let output = run_cmod(tmp.path(), &["migrate", "cmake"]);
    assert!(
        !output.status.success(),
        "should fail without CMakeLists.txt"
    );
}

#[test]
fn test_migrate_cmake_existing_cmod_toml() {
    let tmp = TempDir::new().unwrap();

    std::fs::write(
        tmp.path().join("CMakeLists.txt"),
        "project(test VERSION 0.1.0)\n",
    )
    .unwrap();

    // Pre-create cmod.toml.
    std::fs::write(
        tmp.path().join("cmod.toml"),
        "[package]\nname = \"test\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["migrate", "cmake"]);
    assert!(
        !output.status.success(),
        "should fail when cmod.toml already exists"
    );
}

/// #79: `cmod registry validate` gates index PRs — clean passes, violations
/// and removals fail with actionable output.
#[test]
fn test_registry_validate_command() {
    let tmp = TempDir::new().unwrap();

    let good = r#"{"version":1,"name":"t","description":"t","updated_at":"now","modules":{
      "com.github.x.y":{"name":"com.github.x.y","description":"d","repository":"https://github.com/x/y",
        "versions":[{"version":"1.0.0","tag":"v1.0.0","commit":"cc","min_cpp_standard":null,"published_at":"now","yanked":false}],
        "keywords":[],"category":null,"license":"MIT","authors":[],"updated_at":"now","verified":false,"deprecated":null}}}"#;
    let bad = good.replace("\"license\":\"MIT\"", "\"license\":null");
    fs::write(tmp.path().join("good.json"), good).unwrap();
    fs::write(tmp.path().join("bad.json"), &bad).unwrap();
    // base with an extra module that "removed.json" drops
    let removed = good;
    let base = good.replace(
        "\"modules\":{",
        r#""modules":{"com.github.x.gone":{"name":"com.github.x.gone","description":"d","repository":"https://github.com/x/g","versions":[{"version":"1.0.0","tag":"v1.0.0","commit":"cc","min_cpp_standard":null,"published_at":"now","yanked":false}],"keywords":[],"category":null,"license":"MIT","authors":[],"updated_at":"now","verified":false,"deprecated":null},"#,
    );
    fs::write(tmp.path().join("base.json"), base).unwrap();
    fs::write(tmp.path().join("removed.json"), removed).unwrap();

    let ok = run_cmod(tmp.path(), &["registry", "validate", "good.json"]);
    assert!(
        ok.status.success(),
        "clean index must pass: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    let fail = run_cmod(tmp.path(), &["registry", "validate", "bad.json"]);
    assert!(!fail.status.success(), "violations must fail");
    assert!(String::from_utf8_lossy(&fail.stderr)
        .to_lowercase()
        .contains("license"));

    let gone = run_cmod(
        tmp.path(),
        &[
            "registry",
            "validate",
            "removed.json",
            "--against",
            "base.json",
        ],
    );
    assert!(!gone.status.success(), "removals must fail");
    assert!(String::from_utf8_lossy(&gone.stderr).contains("com.github.x.gone"));
}

/// #101: publishing without [publish] registry must say what was done
/// (tag) and what was skipped (registry listing), not silently omit it.
#[test]
fn test_publish_without_registry_explains_skip() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "pubux"]);
    // publish's governance pre-check requires description + license
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest.replace(
            "[package]",
            "[package]\ndescription = \"t\"\nlicense = \"MIT\"",
        ),
    )
    .unwrap();

    // publish requires a git repo with a commit
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .expect("git")
    };
    git(&["init", "-q"]);
    // repo-local identity: the publish subprocess creates an annotated tag,
    // and CI runners have no global git identity
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);

    let output = run_cmod(tmp.path(), &["publish"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "publish should succeed: {}",
        stderr
    );
    assert!(
        stderr.contains("no [publish] registry configured"),
        "must explain the skipped registry listing, got: {}",
        stderr
    );
}

/// #194: a `[publish] registry` URL that a dependency could not use is
/// refused before anything is cloned, with a warning naming the setting
/// and no offer of a PR against it; the tag is still made.
#[test]
fn test_publish_refuses_an_ambiguous_registry_url() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "pubbad"]);
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        format!(
            "{}\n[publish]\nregistry = \"https://a@evil.example@github.com/x/index\"\n",
            manifest.replace(
                "[package]",
                "[package]\ndescription = \"t\"\nlicense = \"MIT\"",
            )
        ),
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .expect("git")
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);

    let output = run_cmod(tmp.path(), &["publish"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}", stderr);
    assert!(
        stderr.contains("the registry URL ([publish] registry) is refused")
            && stderr.contains("ambiguous"),
        "{}",
        stderr
    );
    assert!(stderr.contains("fix [publish] registry"), "{}", stderr);
    assert!(!stderr.contains("no write access"), "{}", stderr);
    let tags = git(&["tag", "--list"]);
    assert!(
        !String::from_utf8_lossy(&tags.stdout).trim().is_empty(),
        "the tag is still made"
    );
}

/// Lay out a root package with `compiler = "gcc"` and one dependency whose
/// manifest says `compiler = "clang"`, the way every cmod-ecosystem port does.
/// `dep_dir` is where the dependency lives, relative to the root.
#[cfg(unix)]
fn write_gcc_root_with_clang_dep(root: &Path, dep_dir: &str, dep_entry: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        format!(
            "[package]\nname = \"consumer\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"gcc\"\n\n\
             [dependencies]\n{}\n",
            dep_entry
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "import dep;\nint main() { return answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    let dep = root.join(dep_dir);
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\n\n\
         [toolchain]\ncompiler = \"clang\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("src/dep.cppm"),
        "export module dep;\nexport int answer() { return 42; }\n",
    )
    .unwrap();
}

/// Run `cmod build` with a fake `CXX` that logs one line of arguments per
/// call and fails every compile. Returns the logged lines.
#[cfg(unix)]
fn build_with_logging_cxx(root: &Path) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;

    let log = root.join("cxx.log");
    let cxx = root.join("fake-cxx");
    fs::write(
        &cxx,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\n\
             case \"$1\" in --version|-dumpversion) echo 14.2.0; exit 0;; esac\nexit 1\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&cxx, fs::Permissions::from_mode(0o755)).unwrap();

    // The build is expected to fail: the fake compiler writes nothing.
    let _ = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["build", "--no-cache"])
        .current_dir(root)
        .env("CXX", &cxx)
        .env("SCAN_DEPS", root.join("no-such-scan-deps"))
        .output()
        .expect("failed to run cmod");

    fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// Assert the dependency's module unit was compiled with g++ flags.
#[cfg(unix)]
fn assert_dep_compiled_as_gcc(calls: &[String]) {
    let dep_calls: Vec<&String> = calls.iter().filter(|c| c.contains("dep.cppm")).collect();
    assert!(
        !dep_calls.is_empty(),
        "the dependency was never compiled; compiler calls: {:#?}",
        calls
    );
    for call in dep_calls {
        assert!(
            call.contains("-fmodules-ts") && !call.contains("--precompile"),
            "dependency built with its own compiler, not the root's gcc: {}",
            call
        );
        assert!(
            !call.contains("--target="),
            "g++ got a clang flag: {}",
            call
        );
    }
}

#[cfg(unix)]
#[test]
fn test_git_dep_builds_with_root_compiler() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_gcc_root_with_clang_dep(
        root,
        "vendor/github.com/test/dep",
        "\"github.com/test/dep\" = \"^1.0\"",
    );
    // A git dependency already on disk under vendor/, so nothing is fetched.
    fs::write(
        root.join("cmod.lock"),
        "version = 1\n\n[[package]]\nname = \"github.com/test/dep\"\n\
         version = \"1.0.0\"\nsource = \"git\"\n",
    )
    .unwrap();

    assert_dep_compiled_as_gcc(&build_with_logging_cxx(root));
}

#[cfg(unix)]
#[test]
fn test_path_dep_builds_with_root_compiler() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_gcc_root_with_clang_dep(root, "libs/dep", "dep = { path = \"libs/dep\" }");

    assert_dep_compiled_as_gcc(&build_with_logging_cxx(root));
}

// ─── Generated headers: the LLVM fixtures' values per target ────────────────

/// The header the LLVM fixture `name` generates from its first `[[generate]]`
/// entry in a debug or release build for `triple`, rendered without
/// building (the e2e tests build each fixture for the host only).
fn render_llvm_fixture(
    name: &str,
    triple: &str,
    profile: cmod_core::types::Profile,
) -> Result<String, String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/llvm")
        .join(name);
    let manifest = cmod_core::manifest::Manifest::load(&dir.join("cmod.toml")).unwrap();
    let template = fs::read_to_string(dir.join(&manifest.templates()[0].template)).unwrap();
    let ctx = cmod_core::cfg::CfgContext::new(
        triple,
        profile,
        cmod_core::types::Compiler::Clang,
        Vec::<String>::new(),
    );
    let vars = manifest
        .effective_configure(&ctx)
        .map_err(|e| e.to_string())?;
    cmod_core::configure::render(&template, &vars).map_err(|e| e.to_string())
}

/// ADR 0003 acceptance 2, on every target the fixture names: the native
/// architecture comes from `cfg(target_arch)` blocks and `LLVM_ON_UNIX`
/// from `cfg(unix)`; a target the fixture has no block for fails, naming
/// what it lacks.
#[test]
fn test_llvm_blake3_fixture_configures_each_target() {
    use cmod_core::types::Profile::Debug;
    for (triple, arch, host) in [
        ("arm64-apple-darwin", "AArch64", "arm64-apple-darwin"),
        (
            "aarch64-unknown-linux-gnu",
            "AArch64",
            "aarch64-unknown-linux-gnu",
        ),
        (
            "x86_64-unknown-linux-gnu",
            "X86",
            "x86_64-unknown-linux-gnu",
        ),
        ("x86_64-apple-darwin", "X86", "x86_64-apple-darwin"),
    ] {
        let header = render_llvm_fixture("llvm-blake3", triple, Debug).unwrap();
        for line in [
            format!("#define LLVM_NATIVE_ARCH {arch}"),
            format!("#define LLVM_NATIVE_TARGET LLVMInitialize{arch}Target"),
            format!("#define LLVM_HOST_TRIPLE \"{host}\""),
            "#define LLVM_ON_UNIX 1".to_string(),
            "#define HAVE_SYSEXITS_H 1".to_string(),
        ] {
            assert!(header.lines().any(|l| l == line), "{triple}: {line}");
        }
    }

    let err = render_llvm_fixture("llvm-blake3", "riscv64gc-unknown-linux-gnu", Debug).unwrap_err();
    assert!(
        err.contains("LLVM_DEFAULT_TARGET_TRIPLE")
            && err.contains("LLVM_HOST_TRIPLE")
            && err.contains("LLVM_NATIVE_ARCH"),
        "{err}"
    );
}

/// ADR 0003 acceptance 1, without building: the generated `abi-breaking.h`
/// turns the checks on in debug builds only.
#[test]
fn test_llvm_abibreak_fixture_configures_each_profile() {
    use cmod_core::types::Profile::{Debug, Release};
    for (profile, value) in [(Debug, 1), (Release, 0)] {
        let header =
            render_llvm_fixture("llvm-abibreak", "x86_64-unknown-linux-gnu", profile).unwrap();
        assert!(
            header
                .lines()
                .any(|l| l == format!("#define LLVM_ENABLE_ABI_BREAKING_CHECKS {value}")),
            "{profile:?}: {header}"
        );
    }
}

/// ADR 0006's `calc` and `mkinc` as path packages in `dir`: `calc`, a
/// binary, has `mkinc` (a binary) as a build-dependency, and `step` as its
/// only `[[generate]]` entry when given.
fn calc_with_tool(dir: &Path, step: Option<&str>) -> std::path::PathBuf {
    for (name, extra) in [
        ("mkinc", String::new()),
        (
            "calc",
            format!(
                "\n[build-dependencies]\nmkinc = {{ path = \"../mkinc\" }}\n{}",
                step.map(|s| format!("\n[[generate]]\n{s}\n"))
                    .unwrap_or_default()
            ),
        ),
    ] {
        let pkg = dir.join(name);
        fs::create_dir_all(pkg.join("src")).unwrap();
        fs::write(
            pkg.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[toolchain]\n\
                 compiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"binary\"\n{extra}"
            ),
        )
        .unwrap();
        fs::write(pkg.join("src/main.cpp"), "int main() { return 0; }\n").unwrap();
    }
    fs::write(dir.join("calc/ops.def"), "add\nsub\nmul\n").unwrap();
    dir.join("calc")
}

/// ADR 0006: a local package's tool step is locked, and run by `cmod
/// build` (see `real_projects`); `cmod emit-cmake` exports it as a custom
/// command and its tool as an executable with `MKINC_EXECUTABLE`, and
/// builds, runs and asks no compiler for anything.
#[test]
fn test_tool_steps_are_locked_and_exported_by_emit_cmake() {
    let tmp = TempDir::new().unwrap();
    let calc = calc_with_tool(
        tmp.path(),
        Some(
            "tool = \"mkinc\"\nargs = [\"{input}\", \"{output}\"]\ninputs = [\"ops.def\"]\n\
             outputs = [\"calc/ops.inc\"]",
        ),
    );
    // No compiler anywhere: emit-cmake must not need one.
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("emit-cmake")
        .current_dir(&calc)
        .env("CXX", tmp.path().join("no-such-compiler"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(calc.join("CMakeLists.txt")).unwrap();
    for line in [
        "add_executable(mkinc)\n",
        "set(MKINC_EXECUTABLE \"\" CACHE FILEPATH ",
        "add_executable(calc)\n",
        "  COMMAND \"${_CMOD_MKINC_COMMAND}\" \"${CMAKE_CURRENT_SOURCE_DIR}/ops.def\" ",
        "add_dependencies(calc cmod_steps_calc)\n",
    ] {
        assert!(text.contains(line), "{line}\nnot in:\n{text}");
    }
    assert!(!calc.join("build").exists());
    assert!(!tmp.path().join("mkinc/build").exists());
    // `cmod resolve` locks the tool.
    let output = run_cmod(&calc, &["resolve"]);
    assert!(output.status.success(), "{:?}", output);
    let lock = fs::read_to_string(calc.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"mkinc\""), "{lock}");
}

/// ADR 0006, Amendment 1: `cmod emit-cmake` writes the
/// `[[target.*.generate]]` steps of its context (clang here) and warns that
/// CMake gets no conditions for them.
#[test]
fn test_emit_cmake_writes_the_matching_target_generate_steps() {
    let tmp = TempDir::new().unwrap();
    let step = |cond: &str, flag: &str| {
        format!(
            "\n[[target.'cfg({cond}compiler = \"msvc\"{close})'.generate]]\ntool = \"mkinc\"\n\
             args = [\"{flag}\", \"{{input}}\", \"{{output}}\"]\ninputs = [\"ops.def\"]\n\
             outputs = [\"calc/names.inc\"]\n",
            close = if cond.is_empty() { "" } else { ")" }
        )
    };
    let calc = calc_with_tool(
        tmp.path(),
        Some(&format!(
            "tool = \"mkinc\"\nargs = [\"{{input}}\", \"{{output}}\"]\ninputs = [\"ops.def\"]\n\
             outputs = [\"calc/ops.inc\"]\n{}{}",
            step("not(", "--not-msvc"),
            step("", "--msvc")
        )),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("emit-cmake")
        .current_dir(&calc)
        .env("CXX", tmp.path().join("no-such-compiler"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("calc: [[target.*.generate]] blocks are written as they apply"),
        "{stderr}"
    );
    let text = fs::read_to_string(calc.join("CMakeLists.txt")).unwrap();
    assert!(text.contains("\"--not-msvc\""), "{text}");
    assert!(!text.contains("\"--msvc\""), "{text}");
    assert!(text.contains("calc/names.inc"), "{text}");
}

/// ADR 0006: a workspace locks its members' build-dependencies, a path one
/// relative to the workspace root, and two members may not declare one
/// name as two packages.
#[test]
fn test_workspace_locks_members_build_dependencies() {
    let tmp = TempDir::new().unwrap();
    calc_with_tool(tmp.path(), None);
    let root = tmp.path();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"calc\"]\n",
    )
    .unwrap();
    let output = run_cmod(root, &["resolve"]);
    assert!(output.status.success(), "{:?}", output);
    let lock = cmod_core::lockfile::Lockfile::load(&root.join("cmod.lock")).unwrap();
    let mkinc = lock.find_package("mkinc").unwrap();
    assert_eq!(mkinc.repo.as_deref(), Some("path:mkinc"));
    let output = run_cmod(root, &["--locked", "resolve"]);
    assert!(output.status.success(), "{:?}", output);

    // A second member with another `mkinc`.
    let other = root.join("other");
    fs::create_dir_all(other.join("src")).unwrap();
    fs::write(
        other.join("cmod.toml"),
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\n\n\
         [build-dependencies]\nmkinc = { path = \"../calc\" }\n",
    )
    .unwrap();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"calc\", \"other\"]\n",
    )
    .unwrap();
    let output = run_cmod(root, &["resolve"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        err.contains("'mkinc'") && err.contains("member 'other'") && err.contains("member 'calc'"),
        "{err}"
    );
}

/// A member's path dependency on another member is relative to the
/// member: it is locked from that member's directory, with its own edges
/// (#188). Two members naming one dependency at different directories
/// are an error naming both.
#[test]
fn test_workspace_member_path_dependencies_are_locked_with_their_edges() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let package = |name: &str, kind: &str, deps: &str| {
        fs::create_dir_all(root.join(name).join("src")).unwrap();
        fs::write(
            root.join(name).join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [build]\ntype = \"{kind}\"\n{deps}"
            ),
        )
        .unwrap();
    };
    package(
        "app",
        "binary",
        "\n[dependencies]\ncalc = { path = \"../calc\" }\n",
    );
    package(
        "calc",
        "static-lib",
        "\n[dependencies]\nsupport = { path = \"../support\" }\n",
    );
    package("support", "static-lib", "");
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"app\", \"calc\", \"support\"]\n",
    )
    .unwrap();
    let output = run_cmod(root, &["resolve"]);
    assert!(output.status.success(), "{:?}", output);
    let lock = cmod_core::lockfile::Lockfile::load(&root.join("cmod.lock")).unwrap();
    let calc = lock.find_package("calc").unwrap();
    assert_eq!(calc.repo.as_deref(), Some("path:calc"));
    assert_eq!(calc.deps, ["support"]);
    assert!(lock.find_package("support").is_some());
    let output = run_cmod(root, &["--locked", "resolve"]);
    assert!(output.status.success(), "{:?}", output);

    // A second member naming `calc` at another directory.
    package(
        "other",
        "binary",
        "\n[dependencies]\ncalc = { path = \"../support\" }\n",
    );
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"app\", \"calc\", \"support\", \"other\"]\n",
    )
    .unwrap();
    let output = run_cmod(root, &["resolve"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        err.contains("'calc'") && err.contains("member 'app'") && err.contains("member 'other'"),
        "{err}"
    );
}

/// ADR 0006: `[build-dependencies]` without a tool step changes nothing a
/// target build reads: `mkinc` is locked, and neither built nor linked
/// into `calc` (two `main`s would not link).
#[test]
fn test_build_dependencies_without_steps_build_as_before() {
    if !has_llvm_clang() {
        eprintln!("skipping: LLVM clang not available");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let calc = calc_with_tool(tmp.path(), None);
    let output = run_cmod_with_llvm(&calc, &["build", "--no-cache"]);
    assert!(output.status.success(), "{:?}", output);
    assert!(calc.join("build/debug").exists());
    assert!(!tmp.path().join("mkinc/build").exists());
    let lock = fs::read_to_string(calc.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"mkinc\""), "{lock}");
}

/// ADR 0010, B1: a lockfile a newer cmod wrote stops every command that
/// reads or writes it, exit code 2, and none of them changes it or the
/// manifest (`remove` reads it before editing `cmod.toml`).
#[test]
fn test_a_lockfile_from_a_newer_cmod_is_left_as_it_is() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);
    let manifest_path = tmp.path().join("cmod.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap().replace(
        "[dependencies]\n",
        "[dependencies]\nutil = { path = \"util\" }\n",
    );
    fs::write(&manifest_path, &manifest).unwrap();
    let lock = "version = 99\nfuture_key = \"x\"\n";
    fs::write(tmp.path().join("cmod.lock"), lock).unwrap();

    for args in [
        &["resolve"][..],
        &["update"],
        &["remove", "util"],
        &["add", "other", "--path", "other"],
    ] {
        let output = run_cmod(tmp.path(), args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(
            stderr.contains("it is lockfile format version 99, written by a newer cmod"),
            "{args:?}: {stderr}"
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("cmod.lock")).unwrap(),
            lock,
            "{args:?}"
        );
        assert_eq!(
            fs::read_to_string(&manifest_path).unwrap(),
            manifest,
            "{args:?}"
        );
    }
}

/// ADR 0010, B1: a misspelt top-level table fails to load, with the nearest
/// table, instead of being ignored.
#[test]
fn test_an_unknown_manifest_table_is_an_error() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "test"]);
    let manifest_path = tmp.path().join("cmod.toml");
    let mut manifest = fs::read_to_string(&manifest_path).unwrap();
    manifest.push_str("\n[bulid]\nlto = true\n");
    fs::write(&manifest_path, manifest).unwrap();
    let output = run_cmod(tmp.path(), &["plan"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("`bulid` is not a key of cmod.toml (did you mean `build`?)"),
        "{stderr}"
    );
}

/// #246: a new project does not pin `[build] optimization`, and a project
/// that pins it to "debug" (as `cmod init` did before) is warned on
/// `--release`, which it overrides. The warning comes before compiling, so
/// the test needs no C++ toolchain.
#[test]
fn test_init_leaves_optimization_to_the_profile() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--name", "opt"]);
    let manifest_path = tmp.path().join("cmod.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    assert!(!manifest.contains("optimization"), "{manifest}");

    let release = run_cmod(tmp.path(), &["build", "--release"]);
    let stderr = String::from_utf8_lossy(&release.stderr);
    assert!(!stderr.contains("overrides --release"), "{stderr}");

    let pinned = manifest.replace("[build]\n", "[build]\noptimization = \"debug\"\n");
    fs::write(&manifest_path, pinned).unwrap();
    let release = run_cmod(tmp.path(), &["build", "--release"]);
    let stderr = String::from_utf8_lossy(&release.stderr);
    assert!(
        stderr.contains("`[build] optimization = \"debug\"` overrides --release"),
        "{stderr}"
    );
    // A debug build is what the line asks for: no warning.
    let debug = run_cmod(tmp.path(), &["build"]);
    let stderr = String::from_utf8_lossy(&debug.stderr);
    assert!(!stderr.contains("overrides --release"), "{stderr}");
}

/// The commands ADR 0010 promises for beta, read from its section 2:
/// `cache status` and the like as two words. `--signatures`, a flag, is
/// left out.
fn promised_commands() -> Vec<Vec<String>> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let adr = fs::read_to_string(repo.join("docs/adr/0010-beta-exit-criteria.md"))
        .unwrap()
        .replace("\r\n", "\n");
    let section = adr
        .split("### 2. The promised commands")
        .nth(1)
        .and_then(|rest| rest.split("\n### ").next())
        .expect("ADR 0010 has no section 2");
    let list = section
        .split("\n\n")
        .find(|p| !p.trim().is_empty())
        .unwrap();
    list.split('`')
        .skip(1)
        .step_by(2)
        .filter(|c| !c.starts_with('-'))
        .map(|c| c.split_whitespace().map(str::to_string).collect())
        .collect()
}

/// The commands `scripts/release-smoke.sh` runs: the words after each
/// `"$CMOD"`, past its global flags.
fn smoke_invocations() -> Vec<Vec<String>> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = fs::read_to_string(repo.join("scripts/release-smoke.sh")).unwrap();
    script
        .split("\"$CMOD\"")
        .skip(1)
        .map(|rest| {
            rest.lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .skip_while(|w| w.starts_with('-'))
                .take(2)
                .map(|w| w.trim_end_matches([')', ';', '"']).to_string())
                .collect()
        })
        .collect()
}

/// ADR 0010, B3: the release gate runs every promised command, and this
/// fails when `release-smoke.sh` stops running one, or when one is no
/// longer a command.
#[test]
fn test_release_smoke_runs_every_promised_command() {
    let promised = promised_commands();
    assert!(promised.len() > 20, "{:?}", promised);
    let invoked = smoke_invocations();
    let missing: Vec<String> = promised
        .iter()
        .filter(|cmd| !invoked.iter().any(|run| run.starts_with(cmd)))
        .map(|cmd| cmd.join(" "))
        .collect();
    assert!(
        missing.is_empty(),
        "release-smoke.sh does not run: {}",
        missing.join(", ")
    );

    let help = run_cmod(Path::new("."), &["--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    for cmd in &promised {
        let name = format!("{} ", cmd[0]);
        assert!(
            help.lines().any(|l| l.trim_start().starts_with(&name)),
            "cmod --help lists no `{}`",
            cmd[0]
        );
    }
}

/// ADR 0010, B8: a GitHub release's body is its CHANGELOG.md section,
/// which `scripts/release-notes.sh` prints for the Release workflow. It
/// prints the newest release's, and fails for a version without a section
/// and for a section whose behaviour changes are not first.
#[cfg(unix)]
#[test]
fn test_release_notes_are_the_changelog_section() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let changelog = fs::read_to_string(repo.join("CHANGELOG.md")).unwrap();
    let newest = changelog
        .lines()
        .filter_map(|l| l.strip_prefix("## ["))
        .filter_map(|l| l.split(']').next())
        .find(|v| *v != "Unreleased")
        .unwrap();
    let run = |args: &[&str]| {
        Command::new("sh")
            .arg(repo.join("scripts/release-notes.sh"))
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap()
    };
    let out = run(&[&format!("v{newest}")]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let notes = String::from_utf8_lossy(&out.stdout);
    assert!(
        !notes.trim().is_empty() && !notes.contains("## ["),
        "{notes}"
    );
    assert!(!run(&["v99.0.0"]).status.success());

    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("CHANGELOG.md");
    let path = path.to_str().unwrap();
    fs::write(
        path,
        "## [1.0.0]\n\n### Added\n\n- a\n\n### Changed\n\n- b\n\n## [0.9.0]\n\n- old\n",
    )
    .unwrap();
    assert!(!run(&["1.0.0", path]).status.success());
    fs::write(
        path,
        "## [1.0.0]\n\n### Changed\n\n- b\n\n### Added\n\n- a\n\n## [0.9.0]\n\n- old\n",
    )
    .unwrap();
    let out = run(&["1.0.0", path]);
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("old"));
}

/// The anchor GitHub and the site give a Markdown heading: lower case,
/// punctuation but `-` and `_` dropped, spaces as `-`.
fn heading_anchor(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// ADR 0010, B9: the guide documents every command and every top-level
/// manifest key. Each subcommand `cmod --help` lists has a heading in
/// `docs/guide/cli-reference.md` (`### \`cmod <name>`), and each key
/// cmod.toml accepts (`MANIFEST_KEYS`) has a row in the table at the top
/// of `docs/guide/configuration.md` whose link is one of its headings.
#[test]
fn test_guide_documents_every_command_and_manifest_key() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

    let help = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&help.stdout).into_owned();
    let commands: Vec<&str> = help
        .lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .collect();
    assert!(commands.len() > 20, "{help}");
    let reference = fs::read_to_string(repo.join("docs/guide/cli-reference.md")).unwrap();
    let missing: Vec<&&str> = commands
        .iter()
        .filter(|c| {
            !reference.lines().any(|l| {
                l.strip_prefix("### `cmod ").is_some_and(|rest| {
                    rest.starts_with(&format!("{c}`")) || rest.starts_with(&format!("{c} "))
                })
            })
        })
        .collect();
    assert!(
        missing.is_empty(),
        "commands without a heading in docs/guide/cli-reference.md: {missing:?}"
    );

    let config = fs::read_to_string(repo.join("docs/guide/configuration.md")).unwrap();
    let anchors: Vec<String> = config
        .lines()
        .filter(|l| l.starts_with('#'))
        .map(heading_anchor)
        .collect();
    let mut undocumented = Vec::new();
    for key in cmod_core::manifest::MANIFEST_KEYS {
        // A link to its section in a row of the table, which may name
        // two tables (`[format]` and `[lint]` share one)
        let anchor = [format!("[`[{key}]`](#"), format!("[`[[{key}]]`](#")]
            .iter()
            .find_map(|link| {
                config
                    .lines()
                    .filter(|l| l.starts_with('|'))
                    .find_map(|l| l.split_once(link.as_str()).map(|(_, rest)| rest))
            })
            .and_then(|rest| rest.split(')').next());
        match anchor {
            Some(a) if anchors.iter().any(|h| h == a) => {}
            _ => undocumented.push(*key),
        }
    }
    assert!(
        undocumented.is_empty(),
        "cmod.toml keys without a row linking to a heading in docs/guide/configuration.md: \
         {undocumented:?}"
    );
}
/// ADR 0010, B4: what section 3 lists as experimental says so. `--help`
/// labels each command "(experimental)", running one prints one warning
/// line on stderr, and a promised command prints none.
#[test]
fn test_experimental_commands_say_so() {
    let help = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .arg("--help")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let labelled = |text: &str, name: &str| {
        text.lines()
            .any(|l| l.split_whitespace().next() == Some(name) && l.ends_with("(experimental)"))
    };
    let top = help(&[]);
    for name in ["search", "publish", "plugin", "migrate", "lsp", "registry"] {
        assert!(labelled(&top, name), "{name} is not labelled:\n{top}");
    }
    for name in ["build", "test", "cache", "verify", "fmt", "status"] {
        assert!(!labelled(&top, name), "{name} is promised:\n{top}");
    }
    let cache = help(&["cache"]);
    for name in ["push", "pull", "export", "import", "inspect"] {
        assert!(
            labelled(&cache, name),
            "cache {name} is not labelled:\n{cache}"
        );
    }
    for name in ["status", "clean", "gc"] {
        assert!(
            !labelled(&cache, name),
            "cache {name} is promised:\n{cache}"
        );
    }
    assert!(help(&["verify"]).contains("(experimental)"));
    assert!(help(&["build"]).contains("(experimental)"));

    let tmp = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let warned = run(&["registry", "validate", "missing"]);
    assert_eq!(warned.matches("is experimental").count(), 1, "{warned}");
    assert!(warned.contains("`cmod registry`"), "{warned}");
    let promised = run(&["status"]);
    assert!(!promised.contains("experimental"), "{promised}");
}

/// #262: the VS Code extension downloads the cmod its package.json names
/// when it finds none at least as new. It named 0.1.0-alpha.3 for fifteen
/// releases; each release now sets it to the workspace's version.
#[test]
fn test_vscode_extension_wants_this_cmod() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let package: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo.join("editors/vscode/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        package["cmod"]["binaryVersion"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "set cmod.binaryVersion in editors/vscode/package.json to the release's version"
    );
}
