//! Comprehensive end-to-end validation tests for the cmod CLI.
//!
//! Tests are grouped by command/feature area. Tests requiring LLVM Clang
//! (for actual C++20 module compilation) look for `/opt/homebrew/opt/llvm/bin/clang++`
//! on macOS and `clang++` on PATH on Linux, and skip gracefully if neither
//! is available.
//!
//! Run all tests:
//!   cargo test --test e2e_validation
//!
//! Run with LLVM (ensures compilation tests execute):
//!   PATH="/opt/homebrew/opt/llvm/bin:$PATH" cargo test --test e2e_validation
//!
//! Run a specific group:
//!   cargo test --test e2e_validation -- test_e2e_build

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

/// Run cmod with LLVM Clang on PATH (prepends /opt/homebrew/opt/llvm/bin).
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

/// Check if clang-format is available on PATH.
fn has_clang_format() -> bool {
    Command::new("clang-format")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Initialize a cmod project with `cmod init --name <name>`.
fn init_project(dir: &Path, name: &str) {
    let output = run_cmod(dir, &["init", "--name", name]);
    assert!(
        output.status.success(),
        "init '{}' failed: {}",
        name,
        stderr(&output)
    );
}

/// Initialize a project and write custom C++20 module source files for compilation.
fn init_project_with_source(dir: &Path, name: &str) {
    init_project(dir, name);

    let cpp_name = name.replace('-', "_");
    let module_name = format!("local.{}", cpp_name);

    // Module interface with a testable function
    fs::write(
        dir.join("src/lib.cppm"),
        format!(
            "export module {};\n\nexport namespace {} {{\n    int add(int a, int b) {{ return a + b; }}\n}} // namespace {}\n",
            module_name, cpp_name, cpp_name
        ),
    ).unwrap();

    // Main that uses the module
    fs::write(
        dir.join("src/main.cpp"),
        format!(
            "import {};\n\nint main() {{\n    return {}::add(20, 22) == 42 ? 0 : 1;\n}}\n",
            module_name, cpp_name
        ),
    )
    .unwrap();

    // Test that uses the module
    fs::write(
        dir.join("tests/main.cpp"),
        format!(
            "import {};\n\nint main() {{\n    return {}::add(1, 2) == 3 ? 0 : 1;\n}}\n",
            module_name, cpp_name
        ),
    )
    .unwrap();
}

/// Get stderr output as a string.
fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// Get stdout output as a string.
fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

// ─── Group 1: Project Initialization ─────────────────────────────────────────

#[test]
fn test_e2e_init_creates_all_files() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "mylib");

    assert!(tmp.path().join("cmod.toml").exists());
    assert!(tmp.path().join("src/lib.cppm").exists());
    assert!(tmp.path().join("src/main.cpp").exists());
    assert!(tmp.path().join("tests/main.cpp").exists());

    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(manifest.contains("name = \"mylib\""));
    assert!(manifest.contains("version = \"0.1.0\""));
    assert!(manifest.contains("[module]"));
    assert!(manifest.contains("local.mylib"));
}

#[test]
fn test_e2e_init_workspace_creates_manifest() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["init", "--workspace", "--name", "engine"]);
    assert!(
        output.status.success(),
        "init workspace failed: {}",
        stderr(&output)
    );

    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(manifest.contains("[workspace]"));
    assert!(manifest.contains("name = \"engine\""));
    // Workspace should not have src/ files
    assert!(!tmp.path().join("src/lib.cppm").exists());
}

#[test]
fn test_e2e_init_duplicate_fails() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "test");

    let output = run_cmod(tmp.path(), &["init", "--name", "test"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("already exists"));
}

#[test]
fn test_e2e_init_hyphen_sanitization() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "my-lib");

    let cppm = fs::read_to_string(tmp.path().join("src/lib.cppm")).unwrap();
    // Hyphens should be converted to underscores in C++ identifiers
    assert!(cppm.contains("local.my_lib"));
    assert!(cppm.contains("namespace my_lib"));
}

#[test]
fn test_e2e_init_uses_dir_name_without_name_flag() {
    let tmp = TempDir::new().unwrap();
    let subdir = tmp.path().join("cool_project");
    fs::create_dir_all(&subdir).unwrap();

    let output = run_cmod(&subdir, &["init"]);
    assert!(output.status.success(), "init failed: {}", stderr(&output));

    let manifest = fs::read_to_string(subdir.join("cmod.toml")).unwrap();
    assert!(manifest.contains("name = \"cool_project\""));
}

#[test]
fn test_e2e_init_module_source_content() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "hello");

    let lib = fs::read_to_string(tmp.path().join("src/lib.cppm")).unwrap();
    assert!(lib.contains("export module local.hello;"));
    assert!(lib.contains("export namespace hello"));

    let main = fs::read_to_string(tmp.path().join("src/main.cpp")).unwrap();
    assert!(main.contains("import local.hello;"));
    assert!(main.contains("int main()"));
}

#[test]
fn test_e2e_init_test_file_content() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "hello");

    let test = fs::read_to_string(tmp.path().join("tests/main.cpp")).unwrap();
    assert!(test.contains("import local.hello;"));
    assert!(test.contains("int main()"));
}

/// `cmod init` makes a git repository with the build directory ignored,
/// except inside an existing repository (no nested one) or with
/// `--vcs none`.
#[test]
fn test_e2e_init_sets_up_git() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "vcs");
    assert!(tmp.path().join(".git").is_dir());
    assert_eq!(
        fs::read_to_string(tmp.path().join(".gitignore")).unwrap(),
        "/build/\n"
    );

    // A member inside that repository gets no repository of its own, and
    // an existing .gitignore is extended, not replaced.
    let member = tmp.path().join("member");
    fs::create_dir_all(&member).unwrap();
    fs::write(member.join(".gitignore"), "*.log").unwrap();
    let output = run_cmod(&member, &["init", "--name", "member"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!member.join(".git").exists());
    assert_eq!(
        fs::read_to_string(member.join(".gitignore")).unwrap(),
        "*.log\n/build/\n"
    );

    // A directory the repository ignores gets its own: the outer one would
    // not track it.
    fs::write(tmp.path().join(".gitignore"), "/build/\nscratch/\n").unwrap();
    let scratch = tmp.path().join("scratch/pkg");
    fs::create_dir_all(&scratch).unwrap();
    let output = run_cmod(&scratch, &["init", "--name", "pkg"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(scratch.join(".git").is_dir());

    let plain = TempDir::new().unwrap();
    let output = run_cmod(plain.path(), &["init", "--name", "plain", "--vcs", "none"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!plain.path().join(".git").exists());
    assert!(!plain.path().join(".gitignore").exists());

    // A .gitignore that is not UTF-8 is appended to, not replaced.
    let latin = TempDir::new().unwrap();
    fs::write(latin.path().join(".gitignore"), b"# caf\xe9\n*.o").unwrap();
    let output = run_cmod(latin.path(), &["init", "--name", "latin"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read(latin.path().join(".gitignore")).unwrap(),
        b"# caf\xe9\n*.o\n/build/\n"
    );
}

/// A package created inside a workspace joins its members, unless a
/// member pattern already covers it or an exclude pattern names it.
#[test]
fn test_e2e_init_joins_the_enclosing_workspace() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let output = run_cmod(root, &["init", "--workspace", "--name", "ws"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let manifest = fs::read_to_string(root.join("cmod.toml"))
        .unwrap()
        .replace("exclude = []", "exclude = [\"scratch\"] # not ours");
    fs::write(root.join("cmod.toml"), manifest).unwrap();

    for dir in ["core", "libs/util", "scratch"] {
        fs::create_dir_all(root.join(dir)).unwrap();
        let name = dir.rsplit('/').next().unwrap();
        let output = run_cmod(&root.join(dir), &["init", "--name", name]);
        assert!(output.status.success(), "{}", stderr(&output));
        let err = stderr(&output);
        if dir == "scratch" {
            assert!(
                err.contains("[workspace] exclude covers scratch"),
                "{}",
                err
            );
        } else {
            assert!(err.contains("to [workspace] members in"), "{}", err);
        }
    }
    // Members get no repository of their own: they are in the workspace's.
    assert!(!root.join("core/.git").exists());

    let output = run_cmod(root, &["workspace", "list"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("2 member(s)"), "{}", err);
    assert!(err.contains("core") && err.contains("util"), "{}", err);
    let text = fs::read_to_string(root.join("cmod.toml")).unwrap();
    assert!(
        text.contains("exclude = [\"scratch\"] # not ours"),
        "{}",
        text
    );
    let manifest: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(
        manifest["workspace"]["members"],
        toml::Value::Array(vec!["core".into(), "libs/util".into()])
    );

    // A member pattern that already covers the package is left alone.
    let globbed = TempDir::new().unwrap();
    let written =
        "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"crates/*\"]\n";
    fs::write(globbed.path().join("cmod.toml"), written).unwrap();
    fs::create_dir_all(globbed.path().join("crates/a")).unwrap();
    let output = run_cmod(&globbed.path().join("crates/a"), &["init", "--name", "a"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("'a' of the workspace"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(globbed.path().join("cmod.toml")).unwrap(),
        written
    );

    // A name another member has is refused before anything is written:
    // the glob would make it a second 'a'.
    fs::create_dir_all(globbed.path().join("crates/b")).unwrap();
    let output = run_cmod(&globbed.path().join("crates/b"), &["init", "--name", "a"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("already has a member named 'a' (crates/a)"),
        "{}",
        stderr(&output)
    );
    assert!(!globbed.path().join("crates/b/cmod.toml").exists());
    let output = run_cmod(globbed.path(), &["workspace", "list"]);
    assert!(output.status.success(), "{}", stderr(&output));

    // A cmod.toml on the way that cannot be read stops the search.
    fs::create_dir_all(globbed.path().join("broken/pkg")).unwrap();
    fs::write(globbed.path().join("broken/cmod.toml"), "not toml [").unwrap();
    let output = run_cmod(
        &globbed.path().join("broken/pkg"),
        &["init", "--name", "pkg"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("not looking for a workspace past"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(globbed.path().join("cmod.toml")).unwrap(),
        written
    );
}

/// A name that cannot be the module's and namespace's C++ identifier is
/// refused before anything is written.
#[test]
fn test_e2e_init_refuses_names_that_are_not_cpp_identifiers() {
    for name in ["std", "1st", "new", "my.app", "_Foo"] {
        let tmp = TempDir::new().unwrap();
        let output = run_cmod(tmp.path(), &["init", "--name", name]);
        assert!(!output.status.success(), "{} was accepted", name);
        assert!(
            stderr(&output).contains("is not a usable C++ identifier"),
            "{}",
            stderr(&output)
        );
        assert_eq!(
            fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "{} left files",
            name
        );
    }
}

/// The generated package builds, runs, says hello, and passes its test.
#[test]
fn test_e2e_init_runs_and_tests() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "greeter");
    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "Hello from local.greeter!");
    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // The generated sources follow the .clang-format generated with them.
    if has_clang_format() {
        let output = run_cmod(tmp.path(), &["fmt", "--check"]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
}

// ─── Group 2: Dependency Management ─────────────────────────────────────────

#[test]
fn test_e2e_add_path_dependency() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");

    // Create a local library
    let lib_dir = tmp.path().join("libs/mylib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["add", "mylib", "--path", "./libs/mylib"]);
    assert!(output.status.success(), "add failed: {}", stderr(&output));

    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(manifest.contains("mylib"));
}

#[test]
fn test_e2e_remove_dependency() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");

    // Add then remove
    let lib_dir = tmp.path().join("libs/mylib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    run_cmod(tmp.path(), &["add", "mylib", "--path", "./libs/mylib"]);
    let output = run_cmod(tmp.path(), &["remove", "mylib"]);
    assert!(
        output.status.success(),
        "remove failed: {}",
        stderr(&output)
    );

    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(!manifest.contains("mylib"));
}

/// `cmod add` and `cmod remove` change `[dependencies]` only: they used to
/// write the whole manifest anew, dropping its comments and adding every
/// empty table.
#[test]
fn test_e2e_add_and_remove_keep_the_manifest_as_written() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let written = "# The app.\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                   [build]\ntype = \"binary\" # for now\n";
    fs::write(root.join("cmod.toml"), written).unwrap();
    fs::create_dir_all(root.join("libs/mylib")).unwrap();
    fs::write(
        root.join("libs/mylib/cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    let output = run_cmod(root, &["add", "mylib", "--path", "./libs/mylib"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(root.join("cmod.toml")).unwrap(),
        format!("{written}\n[dependencies]\nmylib = {{ path = \"./libs/mylib\" }}\n")
    );

    // A new version keeps the dependency's source and settings.
    let output = run_cmod(root, &["add", "mylib@^1", "--features", "fast"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(root.join("cmod.toml")).unwrap(),
        format!(
            "{written}\n[dependencies]\n\
             mylib = {{ version = \"^1\", path = \"./libs/mylib\", features = [\"fast\"] }}\n"
        )
    );

    let output = run_cmod(root, &["remove", "mylib"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(root.join("cmod.toml")).unwrap(),
        format!("{written}\n[dependencies]\n")
    );
}

/// `--dev` (#302): `cmod add` and `cmod remove` change `[dev-dependencies]`
/// and the lock, and leave `[dependencies]` and the rest as written.
#[test]
fn test_e2e_add_and_remove_dev_dependency() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let written = "# The app.\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                   [dependencies]\nmylib = { path = \"./libs/mylib\" } # shipped\n";
    fs::write(root.join("cmod.toml"), written).unwrap();
    write_lib_package(&root.join("libs/mylib"), "mylib");
    write_lib_package(&root.join("libs/checker"), "checker");
    let manifest = || fs::read_to_string(root.join("cmod.toml")).unwrap();
    let locked = |name: &str| {
        fs::read_to_string(root.join("cmod.lock"))
            .unwrap()
            .contains(&format!("name = \"{name}\""))
    };
    let covered = || run_cmod(root, &["--locked", "resolve"]).status.success();

    let out = run_cmod(
        root,
        &["add", "--dev", "checker", "--path", "./libs/checker"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("to [dev-dependencies]"),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        manifest(),
        format!("{written}\n[dev-dependencies]\nchecker = {{ path = \"./libs/checker\" }}\n")
    );
    assert!(locked("checker") && locked("mylib") && covered());

    // Again with a new version and a feature: the source is kept
    let out = run_cmod(
        root,
        &["add", "--dev", "checker@^0.1", "--features", "fast"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let changed = manifest();
    assert!(
        changed.contains(
            "checker = { version = \"^0.1\", path = \"./libs/checker\", features = [\"fast\"] }"
        ),
        "{changed}"
    );

    // In both tables a name must be one requirement: nothing is written
    let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
    let out = run_cmod(root, &["add", "checker@^2", "--path", "./libs/checker"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(manifest(), changed);
    assert_eq!(fs::read_to_string(root.join("cmod.lock")).unwrap(), lock);

    // Each command looks in its own table, and names the other
    for (args, hint) in [
        (vec!["remove", "checker"], "cmod remove --dev checker"),
        (vec!["remove", "--dev", "mylib"], "cmod remove mylib"),
    ] {
        let out = run_cmod(root, &args);
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert!(stderr(&out).contains(hint), "{}", stderr(&out));
        assert_eq!(manifest(), changed);
    }

    let out = run_cmod(root, &["remove", "--dev", "checker"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(manifest(), format!("{written}\n[dev-dependencies]\n"));
    assert!(!locked("checker") && locked("mylib") && covered());

    // In both tables, removing one keeps the package locked for the other
    let out = run_cmod(root, &["add", "--dev", "mylib", "--path", "./libs/mylib"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = run_cmod(root, &["remove", "--dev", "mylib"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(locked("mylib") && covered());
}

/// `cmod remove` keeps the lock entry of a name `[target.*.dependencies]`
/// or `[build-dependencies]` still declares.
#[test]
fn test_e2e_remove_keeps_what_another_table_locks() {
    for table in ["target.'cfg(unix)'.dependencies", "build-dependencies"] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // A build-dependency must be a program
        fs::create_dir_all(root.join("mylib")).unwrap();
        fs::write(
            root.join("mylib/cmod.toml"),
            "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\n\n[build]\ntype = \"binary\"\n",
        )
        .unwrap();
        fs::write(
            root.join("cmod.toml"),
            format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nmylib = {{ path = \"mylib\" }}\n\n\
                 [{table}]\nmylib = {{ path = \"mylib\" }}\n"
            ),
        )
        .unwrap();
        for args in [
            &["resolve"][..],
            &["remove", "mylib"][..],
            &["--locked", "resolve"][..],
        ] {
            let out = run_cmod(root, args);
            assert!(out.status.success(), "{table}: {args:?}: {}", stderr(&out));
        }
        let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
        assert!(lock.contains("name = \"mylib\""), "{table}: {lock}");
    }
}

#[test]
fn test_e2e_remove_nonexistent_fails() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");

    let output = run_cmod(tmp.path(), &["remove", "nonexistent"]);
    assert!(!output.status.success());
}

#[test]
fn test_e2e_deps_shows_empty() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("No dependencies") || err.contains("no dependencies"),
        "expected 'no dependencies' in stderr, got: {}",
        err
    );
}

#[test]
fn test_e2e_deps_tree_with_path_dep() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");

    let lib_dir = tmp.path().join("libs/mylib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"mylib\"\nversion = \"2.0.0\"\n",
    )
    .unwrap();

    run_cmod(tmp.path(), &["add", "mylib", "--path", "./libs/mylib"]);

    let output = run_cmod(tmp.path(), &["deps", "--tree"]);
    assert!(
        output.status.success(),
        "deps --tree failed: {}",
        stderr(&output)
    );
    let out = stdout(&output);
    assert!(out.contains("app"));
    assert!(out.contains("mylib"));
}

#[test]
fn test_e2e_deps_conflicts_no_issues() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "app");
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["deps", "--conflicts"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("No version conflicts") || err.contains("no version conflicts"),
        "expected 'no version conflicts' in stderr, got: {}",
        err
    );
}

// ─── Group 3: Build System (real compilation) ────────────────────────────────

#[test]
fn test_e2e_build_debug_module() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found at /opt/homebrew/opt/llvm/bin/clang++");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "build failed: {}", stderr(&output));

    // Build artifacts should exist
    let build_dir = tmp.path().join("build/debug");
    assert!(build_dir.exists(), "build/debug directory not created");
}

#[test]
fn test_e2e_build_release_module() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--release"]);
    assert!(
        output.status.success(),
        "build --release failed: {}",
        stderr(&output)
    );

    let build_dir = tmp.path().join("build/release");
    assert!(build_dir.exists(), "build/release directory not created");
}

#[test]
fn test_e2e_build_force_rebuild() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    // First build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "first build failed: {}",
        stderr(&output)
    );

    // Force rebuild
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--force"]);
    assert!(
        output.status.success(),
        "force rebuild failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_with_timings() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--timings"]);
    assert!(
        output.status.success(),
        "build --timings failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_verbose_output() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    let output = run_cmod_with_llvm(tmp.path(), &["-v", "build"]);
    assert!(
        output.status.success(),
        "verbose build failed: {}",
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(err.contains("Found") || err.contains("source files") || err.contains("Build"));
}

#[test]
fn test_e2e_build_compile_error() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "broken");

    // Write invalid C++ that will fail to compile
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.broken;\n\nexport int broken() { this is not valid c++; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        !output.status.success(),
        "build should have failed for broken source"
    );
}

/// A module that fails to compile stops the build there: its importers are
/// not compiled. Idle workers used to pick them up, and each failed again,
/// reporting the module as not found.
#[test]
fn test_e2e_build_compile_error_stops_at_the_module() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "broken");
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.broken;\nexport int broken() { return not_declared; }\n",
    )
    .unwrap();
    for name in ["a", "b", "c"] {
        fs::write(
            tmp.path().join(format!("src/{name}.cpp")),
            format!("import local.broken;\nint {name}() {{ return broken(); }}\n"),
        )
        .unwrap();
    }

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--jobs", "4"]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(err.contains("not_declared"), "{}", err);
    assert!(!err.contains("not found"), "{}", err);
}

/// Compiling an interface's PCM to an object does not preprocess, so the
/// include paths on its command line went unused, and clang warned about
/// each one for every interface of any package with an `include/` directory
/// or dependencies.
#[test]
fn test_e2e_build_has_no_unused_argument_warnings() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "quiet");
    fs::create_dir_all(tmp.path().join("include")).unwrap();
    fs::write(tmp.path().join("include/answer.h"), "#define ANSWER 42\n").unwrap();
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "module;\n#include <answer.h>\nexport module local.quiet;\n\
         export int answer() { return ANSWER; }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.quiet;\nint main() { return answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--no-cache"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("unused during compilation"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_no_source_files() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "empty");

    // Remove all source files
    fs::remove_file(tmp.path().join("src/lib.cppm")).unwrap();
    fs::remove_file(tmp.path().join("src/main.cpp")).unwrap();

    let output = run_cmod(tmp.path(), &["build"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no source files"));
}

#[test]
fn test_e2e_build_incremental_skip() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "hello");

    // First build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "first build failed: {}",
        stderr(&output)
    );

    // Second build should detect up-to-date modules
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "second build failed: {}",
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(
        err.contains("up-to-date") || err.contains("cached") || err.contains("Build complete"),
        "expected incremental skip, got: {}",
        err
    );
}

#[test]
fn test_e2e_build_static_lib() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "mystaticlib");

    // Change build type from binary to static-lib
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let manifest = manifest.replace("type = \"binary\"", "type = \"static-lib\"");
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();

    // Remove main.cpp (static libs don't have a main)
    fs::remove_file(tmp.path().join("src/main.cpp")).unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "static lib build failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_with_partitions() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "mathlib");

    // Write a module with partitions
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.mathlib;\nexport import :ops;\n",
    )
    .unwrap();

    fs::write(
        tmp.path().join("src/ops.cppm"),
        "export module local.mathlib:ops;\n\nexport namespace mathlib {\n    int multiply(int a, int b) { return a * b; }\n}\n",
    ).unwrap();

    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.mathlib;\n\nint main() {\n    return mathlib::multiply(6, 7) == 42 ? 0 : 1;\n}\n",
    ).unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "partition build failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_no_manifest() {
    let tmp = TempDir::new().unwrap();
    // No cmod.toml
    let output = run_cmod(tmp.path(), &["build"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("cmod.toml") || stderr(&output).contains("init"));
}

// ─── Group 4: Run Command ───────────────────────────────────────────────────

#[test]
fn test_e2e_run_binary() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "runner");

    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    // Binary returns 0 when add(20,22)==42
    assert!(output.status.success(), "run failed: {}", stderr(&output));
}

#[test]
fn test_e2e_run_release() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "runner");

    // Build in release mode first so both debug and release dirs exist
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--release"]);
    assert!(
        output.status.success(),
        "build --release failed: {}",
        stderr(&output)
    );

    // Also do a debug build so `cmod run --release` can find a binary
    // (the run command currently looks in the debug build dir)
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "build debug failed: {}",
        stderr(&output)
    );

    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(output.status.success(), "run failed: {}", stderr(&output));
}

#[test]
fn test_e2e_run_no_manifest() {
    let tmp = TempDir::new().unwrap();
    let output = run_cmod(tmp.path(), &["run"]);
    assert!(!output.status.success());
}

// ─── Group 5: Test Command ──────────────────────────────────────────────────

#[test]
fn test_e2e_test_passes() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "tested");

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(output.status.success(), "test failed: {}", stderr(&output));
    assert!(stderr(&output).contains("passed") || stderr(&output).contains("test"));
}

#[test]
fn test_e2e_test_failure_detected() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "failtest");

    // Write a test that fails (returns non-zero)
    fs::write(
        tmp.path().join("tests/main.cpp"),
        "int main() { return 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(!output.status.success(), "test should have failed");
}

#[test]
fn test_e2e_test_compile_failure_fails() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "nocompile");

    // The only test does not compile, so nothing runs.
    fs::write(
        tmp.path().join("tests/main.cpp"),
        "int main() { return not_declared; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(
        !output.status.success(),
        "test should fail when no test compiles: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("test result: FAILED. 0 passed, 1 failed"),
        "compile failure should be counted: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_test_partial_compile_failure_fails() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "partial");

    // tests/main.cpp passes; tests/broken.cpp does not compile.
    fs::write(
        tmp.path().join("tests/broken.cpp"),
        "int main() { return not_declared; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(
        !output.status.success(),
        "test should fail when any test does not compile: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("test result: FAILED. 1 passed, 1 failed"),
        "compile failure should be counted: {}",
        stderr(&output)
    );
}

/// A second `cmod test` compiles only the tests whose inputs changed:
/// the test source, a header it includes, or the package it links.
#[test]
fn test_e2e_test_recompiles_only_changed_tests() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "incr");
    let header = tmp.path().join("tests/value.h");
    fs::write(&header, "#define VALUE 1\n").unwrap();
    fs::write(
        tmp.path().join("tests/uses_header.cpp"),
        "#include \"value.h\"\nint main() { return VALUE == 2 ? 0 : 1; }\n",
    )
    .unwrap();

    let compiled = |output: &std::process::Output| -> Vec<String> {
        stderr(output)
            .lines()
            .filter_map(|l| l.trim().strip_prefix("Compiling test: "))
            .map(str::to_string)
            .collect()
    };

    // VALUE is 1: uses_header fails.
    let output = run_cmod_with_llvm(tmp.path(), &["-v", "test"]);
    assert!(!output.status.success(), "{}", stderr(&output));
    let mut first = compiled(&output);
    first.sort();
    assert_eq!(first, ["main", "uses_header"], "{}", stderr(&output));

    // Nothing changed: nothing compiles, and the failure is still reported.
    let output = run_cmod_with_llvm(tmp.path(), &["-v", "test"]);
    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(compiled(&output).is_empty(), "{}", stderr(&output));

    // The header changes: only its includer is rebuilt, and now passes.
    rewrite(&header, "#define VALUE 2\n");
    let output = run_cmod_with_llvm(tmp.path(), &["-v", "test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(compiled(&output), ["uses_header"], "{}", stderr(&output));

    // A test that fails to compile is compiled again once fixed.
    let broken = tmp.path().join("tests/broken.cpp");
    fs::write(&broken, "int main() { return not_declared; }\n").unwrap();
    let output = run_cmod_with_llvm(tmp.path(), &["-v", "test"]);
    assert!(!output.status.success(), "{}", stderr(&output));
    rewrite(&broken, "int main() { return 0; }\n");
    let output = run_cmod_with_llvm(tmp.path(), &["-v", "test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(compiled(&output), ["broken"], "{}", stderr(&output));
}

/// Tests with the same file name in different directories are built to
/// different binaries. They used to share `test_<stem>`, so both ran
/// whichever was compiled last.
#[test]
fn test_e2e_tests_with_the_same_name_run_separately() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "samename");
    for (dir, code) in [("a", 0), ("b", 3)] {
        let dir = tmp.path().join("tests").join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("check.cpp"),
            format!("int main() {{ return {code}; }}\n"),
        )
        .unwrap();
    }

    // --no-fail-fast: tests run in parallel, and without it the failing
    // test can stop the run before `main` runs.
    let output = run_cmod_with_llvm(tmp.path(), &["test", "--no-fail-fast"]);
    let err = stderr(&output);
    assert!(!output.status.success(), "{}", err);
    assert!(
        err.contains("test result: FAILED. 2 passed, 1 failed"),
        "{}",
        err
    );
    assert!(err.contains("tests/b/check"), "{}", err);
}

#[test]
fn test_e2e_test_no_tests_dir() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "notests");

    // Remove tests directory
    fs::remove_dir_all(tmp.path().join("tests")).unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    // Should succeed but skip (no tests to run)
    assert!(
        output.status.success(),
        "test without tests dir should succeed: {}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("No tests") || stderr(&output).contains("skipping"));
}

// ─── Group 6: Workspace Build ───────────────────────────────────────────────

#[test]
fn test_e2e_workspace_add_and_list() {
    let tmp = TempDir::new().unwrap();

    // Create workspace
    let output = run_cmod(tmp.path(), &["init", "--workspace", "--name", "monorepo"]);
    assert!(output.status.success());

    // Add a member
    let output = run_cmod(tmp.path(), &["workspace", "add", "core"]);
    assert!(
        output.status.success(),
        "workspace add failed: {}",
        stderr(&output)
    );

    // Check member was created
    assert!(tmp.path().join("core/cmod.toml").exists());
    assert!(tmp.path().join("core/src/lib.cppm").exists());

    // List members
    let output = run_cmod(tmp.path(), &["workspace", "list"]);
    assert!(
        output.status.success(),
        "workspace list failed: {}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("core"));
}

#[test]
fn test_e2e_workspace_remove_member() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "mono"]);
    run_cmod(tmp.path(), &["workspace", "add", "lib1"]);

    let output = run_cmod(tmp.path(), &["workspace", "remove", "lib1"]);
    assert!(
        output.status.success(),
        "workspace remove failed: {}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("Removed"));
}

#[test]
fn test_e2e_workspace_remove_nonexistent() {
    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "mono"]);

    let output = run_cmod(tmp.path(), &["workspace", "remove", "ghost"]);
    assert!(!output.status.success());
}

#[test]
fn test_e2e_workspace_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "ws"]);
    run_cmod(tmp.path(), &["workspace", "add", "core"]);

    // Write a simple module in the core member
    fs::write(
        tmp.path().join("core/src/lib.cppm"),
        "export module local.core;\n\nexport namespace core {\n    int value() { return 42; }\n}\n",
    )
    .unwrap();

    // Mark core as a static lib (no main.cpp)
    let core_manifest = fs::read_to_string(tmp.path().join("core/cmod.toml")).unwrap();
    let core_manifest = core_manifest.replace("type = \"binary\"", "type = \"static-lib\"");
    fs::write(tmp.path().join("core/cmod.toml"), core_manifest).unwrap();

    // Remove the generated main.cpp from core (it's a library)
    let _ = fs::remove_file(tmp.path().join("core/src/main.cpp"));

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "workspace build failed: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("Workspace")
            || stderr(&output).contains("workspace")
            || stderr(&output).contains("Building member")
    );
}

/// A workspace whose members `crates/*` match: `b`, a binary, imports
/// `local.a` from the static library `a` through a dependency keyed `alib`.
fn write_glob_workspace(root: &Path) {
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    for dir in ["crates/a/src", "crates/b/src"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("crates/a/cmod.toml"),
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n\
         [module]\nname = \"local.a\"\nroot = \"src/lib.cppm\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        root.join("crates/a/src/lib.cppm"),
        "export module local.a;\nexport int answer() { return 42; }\n",
    )
    .unwrap();
    fs::write(
        root.join("crates/b/cmod.toml"),
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nalib = { path = \"../a\" }\n",
    )
    .unwrap();
    fs::write(
        root.join("crates/b/src/main.cpp"),
        "import local.a;\nint main() { return answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();
}

/// Members a glob matches are named by their package, and a path
/// dependency on one, whatever its key, builds it first. They were named
/// `crates/a`, so a dependency keyed `a` matched nothing: `b` built before
/// `a`, without its interface.
#[test]
fn test_e2e_workspace_glob_members_link_through_path_dependencies() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);

    let output = run_cmod(root, &["-v", "workspace", "list"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("Build order a -> b"), "{}", err);

    if !has_llvm_clang() {
        eprintln!("Skipping the build: LLVM Clang not found");
        return;
    }
    let output = run_cmod_with_llvm(root, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(root.join("build/debug/a/liba.a").exists());
    let run = Command::new(root.join("build/debug/b/b"))
        .status()
        .expect("failed to run built binary");
    assert!(run.success());
}

/// A build at a workspace root whose own manifest declares no dependency
/// locks the members' dependencies, as `cmod resolve` does: it used to
/// write no lockfile, so a member's git dependency was never fetched.
#[test]
fn test_e2e_workspace_build_locks_the_members_dependencies() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);

    // Resolution comes before any compile: whether one is found or not
    let _ = run_cmod_with_llvm(root, &["build"]);
    let lock = fs::read_to_string(root.join("cmod.lock")).expect("no cmod.lock written");
    assert!(lock.contains("name = \"alib\""), "{}", lock);
}

/// A static library package `name` in `dir`, exporting `local.<name>`.
fn write_lib_package(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
             [module]\nname = \"local.{name}\"\nroot = \"src/lib.cppm\"\n\n\
             [build]\ntype = \"static-lib\"\n"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.cppm"),
        format!("export module local.{name};\nexport int f() {{ return 1; }}\n"),
    )
    .unwrap();
}

/// A dependency added to `cmod.toml` by hand, after the lockfile was
/// written, is resolved by the next build, as `cmod resolve` would; it
/// used to be missing until then, and the build failed to compile.
#[test]
fn test_e2e_build_resolves_a_dependency_added_by_hand() {
    let tmp = TempDir::new().unwrap();
    write_lib_package(&tmp.path().join("lib"), "lib");
    let app = tmp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    let out = run_cmod(&app, &["init", "--name", "app"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = run_cmod(&app, &["add", "lib", "--path", "../lib"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let lock = fs::read_to_string(app.join("cmod.lock")).unwrap();
    assert!(!lock.contains("name = \"extra\""), "{}", lock);

    // By hand: a second path dependency
    write_lib_package(&tmp.path().join("extra"), "extra");
    let manifest = fs::read_to_string(app.join("cmod.toml")).unwrap();
    let manifest = manifest.replace(
        "[dependencies]\n",
        "[dependencies]\nextra = { path = \"../extra\" }\n",
    );
    fs::write(app.join("cmod.toml"), manifest).unwrap();
    let out = run_cmod(&app, &["--locked", "resolve"]);
    assert!(!out.status.success(), "the lock covered a new dependency");

    // A dry run says so, and writes nothing
    let before = fs::read_to_string(app.join("cmod.lock")).unwrap();
    let out = run_cmod_with_llvm(&app, &["build", "--dry-run"]);
    assert!(stderr(&out).contains("cmod.lock lacks"), "{}", stderr(&out));
    assert_eq!(fs::read_to_string(app.join("cmod.lock")).unwrap(), before);

    // Resolution comes before any compile: whether one is found or not
    let out = run_cmod_with_llvm(&app, &["build"]);
    assert!(stderr(&out).contains("Resolving"), "{}", stderr(&out));
    let lock = fs::read_to_string(app.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"extra\""), "{}", lock);
    let out = run_cmod(&app, &["--locked", "resolve"]);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// `add`, `remove`, `update` and `resolve` in a workspace member, and
/// `update` at its root, use the workspace's `cmod.lock`, which holds every
/// member's dependencies (#269). `add` in a member wrote a lockfile of its
/// own, and `update` at the root dropped the members' dependencies.
#[test]
fn test_e2e_lockfile_commands_use_the_workspace_lockfile() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    for name in ["a", "b"] {
        write_lib_package(&root.join("crates").join(name), name);
    }
    // `a` has a path dependency of its own, outside the members: resolved
    // from the member, it is still found relative to `a`
    write_lib_package(&root.join("c"), "c");
    let a = fs::read_to_string(root.join("crates/a/cmod.toml")).unwrap();
    fs::write(
        root.join("crates/a/cmod.toml"),
        format!("{a}\n[dependencies]\nclib = {{ path = \"../../c\" }}\n"),
    )
    .unwrap();
    let member = root.join("crates/b");
    // The lock covers the workspace as `cmod --locked resolve` at the root
    // checks it
    let covered = || run_cmod(root, &["--locked", "resolve"]).status.success();
    let locked = |name: &str| {
        fs::read_to_string(root.join("cmod.lock"))
            .unwrap_or_default()
            .contains(&format!("name = \"{name}\""))
    };

    let out = run_cmod(&member, &["add", "alib", "--path", "../a"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(locked("alib"));
    assert!(locked("clib"));
    assert!(covered(), "add in a member left the lock outdated");
    assert!(!member.join("cmod.lock").exists());

    for (dir, args) in [
        (root, vec!["update"]),
        (member.as_path(), vec!["update"]),
        (member.as_path(), vec!["resolve"]),
    ] {
        let out = run_cmod(dir, &args);
        assert!(out.status.success(), "{:?}: {}", args, stderr(&out));
        assert!(
            locked("alib"),
            "{:?} in {} dropped alib",
            args,
            dir.display()
        );
        assert!(
            covered(),
            "{:?} in {} left the lock outdated",
            args,
            dir.display()
        );
    }
    assert!(!member.join("cmod.lock").exists());

    let out = run_cmod(&member, &["remove", "alib"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!locked("alib"));

    // A member's dev-dependency (#302) is locked at the root too, and one
    // the workspace's lock cannot hold leaves the manifest as it was
    let out = run_cmod(&member, &["add", "--dev", "alib", "--path", "../a"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = fs::read_to_string(member.join("cmod.toml")).unwrap();
    assert!(
        manifest.contains("[dev-dependencies]\nalib = { path = \"../a\" }"),
        "{manifest}"
    );
    assert!(locked("alib") && locked("clib") && covered());
    assert!(!member.join("cmod.lock").exists());
    let out = run_cmod(&member, &["add", "--dev", "clib", "--path", "../a"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(member.join("cmod.toml")).unwrap(),
        manifest
    );
    let out = run_cmod(&member, &["remove", "--dev", "alib"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!locked("alib") && locked("clib") && covered());
}

/// A build run inside a workspace member uses the workspace's `cmod.lock`
/// (#271): it resolves the workspace from its root and writes the root's
/// lockfile, keeping what the other members lock, and never one of its
/// own. A lockfile the member has from an earlier cmod is not read.
#[test]
fn test_e2e_member_build_uses_the_workspace_lockfile() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    // Each member has a path dependency outside the members
    for name in ["c", "d", "e"] {
        write_lib_package(&root.join(name), name);
    }
    let append = |member: &str, line: &str| {
        let path = root.join("crates").join(member).join("cmod.toml");
        let manifest = fs::read_to_string(&path).unwrap();
        let manifest = if manifest.contains("[dependencies]\n") {
            manifest.replace("[dependencies]\n", &format!("[dependencies]\n{line}\n"))
        } else {
            format!("{manifest}\n[dependencies]\n{line}\n")
        };
        fs::write(path, manifest).unwrap();
    };
    append("a", "clib = { path = \"../../c\" }");
    append("b", "dlib = { path = \"../../d\" }");
    let member = root.join("crates/b");
    let locked = |name: &str| {
        fs::read_to_string(root.join("cmod.lock"))
            .unwrap_or_default()
            .contains(&format!("name = \"{name}\""))
    };
    let covered = || run_cmod(root, &["--locked", "resolve"]).status.success();
    let build = || {
        let out = run_cmod_with_llvm(&member, &["build"]);
        if has_llvm_clang() {
            assert!(out.status.success(), "{}", stderr(&out));
        }
        out
    };

    // No lockfile: the member's build resolves the whole workspace
    build();
    assert!(!member.join("cmod.lock").exists());
    assert!(
        locked("dlib") && locked("clib"),
        "the workspace was not locked"
    );
    assert!(covered(), "the member's build left the lock outdated");

    // A dependency added to the member by hand: locked in the root's
    // lockfile, with what the other member locks
    append("b", "elib = { path = \"../../e\" }");
    build();
    assert!(!member.join("cmod.lock").exists());
    assert!(locked("elib"), "the member's new dependency was not locked");
    assert!(locked("clib"), "the other member's dependency was dropped");
    assert!(covered(), "the member's build left the lock outdated");

    // An optional dependency the member's default features turn on: the
    // root's features never name it, and it is locked all the same
    write_lib_package(&root.join("f"), "f");
    append("b", "flib = { path = \"../../f\", optional = true }");
    let path = member.join("cmod.toml");
    let manifest = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        format!("{manifest}\n[features]\ndefault = [\"flib\"]\n"),
    )
    .unwrap();
    build();
    assert!(
        locked("flib"),
        "the member's optional dependency was not locked"
    );
    assert!(locked("clib") && locked("elib"));
    let out = run_cmod_with_llvm(&member, &["--locked", "build"]);
    assert!(
        !stderr(&out).contains("outdated"),
        "the member's lock is still outdated: {}",
        stderr(&out)
    );

    // A member lockfile from an earlier cmod is ignored, with a warning
    fs::write(member.join("cmod.lock"), "version = 1\n").unwrap();
    let out = build();
    assert!(
        stderr(&out).contains("is not used"),
        "no warning for the member's own lockfile: {}",
        stderr(&out)
    );
    assert_eq!(
        fs::read_to_string(member.join("cmod.lock")).unwrap(),
        "version = 1\n"
    );
}

/// A member's `[dev-dependencies]` (#256): locked in the workspace's
/// `cmod.lock` at the path the member gives, relative to the member, and
/// given to that member's tests only, at the root and in the member.
#[test]
fn test_e2e_workspace_member_dev_dependencies_reach_its_tests_only() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    let c = root.join("c");
    fs::create_dir_all(c.join("src")).unwrap();
    fs::create_dir_all(c.join("include")).unwrap();
    fs::write(
        c.join("cmod.toml"),
        "[package]\nname = \"c\"\nversion = \"0.1.0\"\n\n[build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(c.join("include/c.h"), "int c_f();\n").unwrap();
    fs::write(c.join("src/c.cpp"), "int c_f() { return 7; }\n").unwrap();
    let a = root.join("crates/a");
    let manifest = fs::read_to_string(a.join("cmod.toml")).unwrap();
    fs::write(
        a.join("cmod.toml"),
        format!("{manifest}\n[dev-dependencies]\nclib = {{ path = \"../../c\" }}\n"),
    )
    .unwrap();
    fs::create_dir_all(a.join("tests")).unwrap();
    fs::write(
        a.join("tests/a_test.cpp"),
        "#include \"c.h\"\nint main() { return c_f() == 7 ? 0 : 1; }\n",
    )
    .unwrap();
    let b = root.join("crates/b");
    fs::create_dir_all(b.join("tests")).unwrap();
    fs::write(
        b.join("tests/b_test.cpp"),
        "#if __has_include(\"c.h\")\n#error \"a sibling's dev-dependency reached this test\"\n\
         #endif\nint main() { return 0; }\n",
    )
    .unwrap();

    let out = run_cmod(root, &["resolve"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"clib\""), "{lock}");
    let out = run_cmod(root, &["--locked", "resolve"]);
    assert!(out.status.success(), "{}", stderr(&out));

    if !has_llvm_clang() {
        eprintln!("Skipping the builds: LLVM Clang not found");
        return;
    }
    for dir in [root, a.as_path()] {
        let out = run_cmod_with_llvm(dir, &["--locked", "test"]);
        assert!(
            out.status.success(),
            "cmod test in {}: {}{}",
            dir.display(),
            stdout(&out),
            stderr(&out)
        );
    }
    let out = run_cmod_with_llvm(&b, &["--locked", "test"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
}

/// #249: `[build] parallel = false` compiles one unit at a time, as
/// `--jobs 1` (no "Parallelism" line), and `incremental = false` rebuilds
/// everything every time, as `--force`.
#[test]
fn test_e2e_build_parallel_and_incremental_take_effect() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("app");
    fs::create_dir_all(&dir).unwrap();
    let out = run_cmod(&dir, &["init", "--name", "app"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
    assert!(manifest.contains("parallel = true") && manifest.contains("incremental = true"));
    fs::write(
        dir.join("cmod.toml"),
        manifest
            .replace("parallel = true", "parallel = false")
            .replace("incremental = true", "incremental = false"),
    )
    .unwrap();
    for _ in 0..2 {
        let out = run_cmod_with_llvm(&dir, &["-v", "--no-cache", "build"]);
        assert!(out.status.success(), "{}", stderr(&out));
        let log = format!("{}{}", stdout(&out), stderr(&out));
        assert!(
            log.contains("Compiled"),
            "incremental = false did not rebuild:\n{log}"
        );
        assert!(
            !log.contains("Parallelism"),
            "parallel = false ran jobs in parallel:\n{log}"
        );
    }
}

/// A workspace whose members depend only on each other by path pins
/// nothing: `--locked` builds it without a lockfile, as before it locked
/// the members' dependencies.
#[test]
fn test_e2e_locked_workspace_of_path_dependencies_needs_no_lockfile() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    let out = run_cmod_with_llvm(root, &["--locked", "build"]);
    assert!(
        !stderr(&out).contains("lockfile not found"),
        "{}",
        stderr(&out)
    );
    assert!(!root.join("cmod.lock").exists());
}

/// The root's own `[dependencies]`, which the workspace build gives every
/// member, are locked with the members', when the root is not a member.
#[test]
fn test_e2e_workspace_locks_the_roots_own_dependencies() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    fs::create_dir_all(root.join("shared/src")).unwrap();
    fs::write(
        root.join("shared/cmod.toml"),
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\n\n\
         [module]\nname = \"local.shared\"\nroot = \"src/lib.cppm\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        root.join("shared/src/lib.cppm"),
        "export module local.shared;\nexport int g() { return 1; }\n",
    )
    .unwrap();
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        format!("{manifest}\n[dependencies]\nshared = {{ path = \"shared\" }}\n"),
    )
    .unwrap();

    let out = run_cmod(root, &["resolve"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let lock = fs::read_to_string(root.join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"shared\""), "{}", lock);
    assert!(lock.contains("name = \"alib\""), "{}", lock);
}

/// `cmod test` at a workspace root tests each member against what the
/// workspace build made, under `build/<profile>/<member>`: its own module
/// and those of the members it depends on (#247). They were looked for in
/// the member's own `build/`, which a workspace build never writes. A
/// member's own `main` stays out of its tests.
#[test]
fn test_e2e_workspace_test_uses_the_workspace_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    let test = "import local.a;\nint main() { return answer() == 42 ? 0 : 1; }\n";
    for member in ["a", "b"] {
        let dir = root.join("crates").join(member).join("tests");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("answer.cpp"), test).unwrap();
    }

    let output = run_cmod_with_llvm(root, &["test"]);
    let err = stderr(&output);
    assert!(output.status.success(), "{}", err);
    assert!(err.contains("a: 1 passed, 0 failed"), "{}", err);
    assert!(err.contains("b: 1 passed, 0 failed"), "{}", err);
}

/// ADR 0008: a workspace member's `public_defines` reach its own compile
/// and those of the members that use it, and `compile_commands.json` shows
/// them; `b` imports `a`'s module with them defined, as `a` was built.
#[test]
fn test_e2e_workspace_public_defines_reach_the_members_that_use_them() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);
    let manifest = root.join("crates/a/cmod.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{text}public_defines = [\"A_ON\", \"A_ANSWER=42\"]\n"),
    )
    .unwrap();
    fs::write(
        root.join("crates/a/src/lib.cppm"),
        "module;\n#ifndef A_ON\n#error \"A_ON did not reach a\"\n#endif\n\
         export module local.a;\nexport int answer() { return A_ANSWER; }\n",
    )
    .unwrap();
    fs::write(
        root.join("crates/b/src/main.cpp"),
        "#ifndef A_ON\n#error \"A_ON did not reach b\"\n#endif\n\
         import local.a;\nint main() { return answer() == A_ANSWER ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(root, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let run = Command::new(root.join("build/debug/b/b"))
        .status()
        .expect("failed to run built binary");
    assert!(run.success());

    let cc = run_cmod_with_llvm(root, &["compile-commands"]);
    assert!(cc.status.success(), "{}", stderr(&cc));
    let db = fs::read_to_string(root.join("compile_commands.json")).unwrap();
    let entries: Vec<serde_json::Value> = serde_json::from_str(&db).unwrap();
    let main = entries
        .iter()
        .find(|e| e["file"].as_str().unwrap_or("").ends_with("main.cpp"))
        .unwrap_or_else(|| panic!("{db}"));
    assert!(main.to_string().contains("-DA_ON"), "{main}");
}

/// Removing a member a glob matches excludes it: dropping a `members` entry
/// would not.
#[test]
fn test_e2e_workspace_remove_excludes_a_glob_member() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_glob_workspace(root);

    let output = run_cmod(root, &["workspace", "remove", "b"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("added to [workspace] exclude"));
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    assert!(
        manifest.contains("members = [\"crates/*\"]"),
        "{}",
        manifest
    );
    assert!(
        manifest.contains("exclude = [\"crates/b\"]"),
        "{}",
        manifest
    );
    let output = run_cmod(root, &["workspace", "list"]);
    assert!(
        stderr(&output).contains("1 member(s)"),
        "{}",
        stderr(&output)
    );

    // Adding it back undoes the exclude; removing it by its directory
    // excludes it again.
    let output = run_cmod(root, &["workspace", "add", "crates/b"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(root, &["workspace", "list"]);
    assert!(
        stderr(&output).contains("2 member(s)"),
        "{}",
        stderr(&output)
    );
    let output = run_cmod(root, &["workspace", "remove", "./crates/b"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(root, &["workspace", "list"]);
    assert!(
        stderr(&output).contains("1 member(s)"),
        "{}",
        stderr(&output)
    );
}

// ─── Group 7: Clean Command ─────────────────────────────────────────────────

#[test]
fn test_e2e_clean_no_build() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cleanme");

    let output = run_cmod(tmp.path(), &["clean"]);
    assert!(output.status.success(), "clean failed: {}", stderr(&output));
    assert!(stderr(&output).contains("Cleaned") || stderr(&output).contains("Cleaning"));
}

#[test]
fn test_e2e_clean_after_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "cleanme");

    run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        tmp.path().join("build").exists(),
        "build dir should exist after build"
    );

    let output = run_cmod(tmp.path(), &["clean"]);
    assert!(output.status.success(), "clean failed: {}", stderr(&output));
    assert!(
        !tmp.path().join("build").exists(),
        "build dir should be removed after clean"
    );
}

// ─── Group 8: Plan Output ───────────────────────────────────────────────────

#[test]
fn test_e2e_plan_json_output() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "plantest");

    let output = run_cmod(tmp.path(), &["plan"]);
    assert!(output.status.success(), "plan failed: {}", stderr(&output));

    let out = stdout(&output);
    // Plan output should be valid JSON
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&out);
    assert!(
        parsed.is_ok(),
        "plan output should be valid JSON, got: {}",
        out
    );
}

#[test]
fn test_e2e_plan_contains_nodes() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "plantest2");

    let output = run_cmod(tmp.path(), &["plan"]);
    assert!(output.status.success());

    let out = stdout(&output);
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    // Should be an array of nodes
    assert!(
        parsed.is_array(),
        "plan should output an array, got: {}",
        out
    );
    assert!(
        !parsed.as_array().unwrap().is_empty(),
        "plan should have at least one node"
    );
}

// ─── Group 9: CMake Export ──────────────────────────────────────────────────

#[test]
fn test_e2e_emit_cmake_creates_file() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cmaketest");

    let output = run_cmod(tmp.path(), &["emit-cmake"]);
    assert!(
        output.status.success(),
        "emit-cmake failed: {}",
        stderr(&output)
    );
    assert!(tmp.path().join("CMakeLists.txt").exists());
}

#[test]
fn test_e2e_emit_cmake_content() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cmaketest2");

    run_cmod(tmp.path(), &["emit-cmake"]);

    let cmake = fs::read_to_string(tmp.path().join("CMakeLists.txt")).unwrap();
    assert!(cmake.contains("cmake_minimum_required"));
    assert!(cmake.contains("project(cmaketest2"));
    assert!(cmake.contains("CXX_STANDARD 20"));
    assert!(cmake.contains("add_executable") || cmake.contains("add_library"));
    assert!(cmake.contains("lib.cppm") || cmake.contains("main.cpp"));
}

/// CMake 3.28+ (C++20 module support) and Ninja, with the PATH
/// `run_cmod_with_llvm` uses.
fn has_cmake_for_modules() -> bool {
    let path = format!(
        "/opt/homebrew/opt/llvm/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let cmake_ok = Command::new("cmake")
        .arg("--version")
        .env("PATH", &path)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let version = stdout(&o).split_whitespace().nth(2)?.to_string();
            let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
            Some((parts.next()?, parts.next()?))
        })
        .is_some_and(|v| v >= (3, 28));
    let ninja_ok = Command::new("ninja")
        .arg("--version")
        .env("PATH", &path)
        .output()
        .is_ok_and(|o| o.status.success());
    cmake_ok && ninja_ok
}

/// The generated CMakeLists.txt builds: module interfaces and partitions
/// in a `CXX_MODULES` file set, the include directory, and a path
/// dependency's module as a linked target. It used to list every source in
/// one target and nothing else, so CMake rejected every module.
#[test]
fn test_e2e_emit_cmake_builds_with_cmake() {
    if !has_llvm_clang() || !has_cmake_for_modules() {
        eprintln!("Skipping: LLVM Clang, CMake 3.28+ or Ninja not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "cmk",
        "\n[dependencies]\ndep = { path = \"libs/dep\" }\n",
    );
    let src = tmp.path().join("src");
    fs::create_dir_all(tmp.path().join("include")).unwrap();
    fs::write(tmp.path().join("include/answer.h"), "#define ANSWER 21\n").unwrap();
    fs::write(
        src.join("lib.cppm"),
        "export module local.cmk;\nexport import :part;\nexport int twice(int x);\n",
    )
    .unwrap();
    fs::write(
        src.join("part.cppm"),
        "module;\n#include <answer.h>\nexport module local.cmk:part;\n\
         export int answer() { return ANSWER; }\n",
    )
    .unwrap();
    fs::write(
        src.join("impl.cpp"),
        "module local.cmk;\nint twice(int x) { return 2 * x; }\n",
    )
    .unwrap();
    fs::write(
        src.join("main.cpp"),
        "import local.cmk;\nimport local.dep;\n#include <cstdio>\n\
         int main() { std::printf(\"%d\\n\", twice(answer()) + offset()); }\n",
    )
    .unwrap();
    let dep = tmp.path().join("libs/dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [module]\nname = \"local.dep\"\nroot = \"src/lib.cppm\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("src/lib.cppm"),
        "export module local.dep;\nexport int offset() { return 100; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["emit-cmake"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let path = format!(
        "/opt/homebrew/opt/llvm/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let cmake = |args: &[&str]| {
        let output = Command::new("cmake")
            .args(args)
            .current_dir(tmp.path())
            .env("PATH", &path)
            .env("CXX", "clang++")
            .output()
            .expect("failed to run cmake");
        let cmakelists = fs::read_to_string(tmp.path().join("CMakeLists.txt")).unwrap();
        assert!(
            output.status.success(),
            "cmake {:?} failed:\n{}\n{}\n{}",
            args,
            stdout(&output),
            stderr(&output),
            cmakelists
        );
    };
    cmake(&["-S", ".", "-B", "cmake-build", "-G", "Ninja"]);
    cmake(&["--build", "cmake-build"]);
    let run = Command::new(tmp.path().join("cmake-build/cmk"))
        .output()
        .expect("failed to run the CMake-built binary");
    assert_eq!(stdout(&run).trim(), "142");
}

/// A CMake C++20-modules project whose sources are outside `src/`, with an
/// example among the library's sources and a test target, migrates to a
/// package that builds the project's executable as is.
#[test]
fn test_e2e_migrate_cmake_modules_project_builds() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    for dir in ["lib/core", "app", "tests", "inc"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.28)\n\
         project(geo-kit VERSION 0.4.0 LANGUAGES CXX)\n\
         set(CMAKE_CXX_STANDARD 20)\n\
         add_compile_definitions(GEO_LOG=0)\n\
         add_library(geo_core)\n\
         add_library(geo::core ALIAS geo_core)\n\
         target_sources(geo_core\n\
           PUBLIC FILE_SET CXX_MODULES BASE_DIRS ${CMAKE_CURRENT_SOURCE_DIR}/lib\n\
             FILES ${CMAKE_CURRENT_SOURCE_DIR}/lib/core/geo.cppm lib/core/vec.cppm\n\
           PRIVATE lib/core/geo_impl.cpp)\n\
         target_include_directories(geo_core PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/inc>)\n\
         target_compile_definitions(geo_core PUBLIC GEO_SCALE=3)\n\
         add_executable(geo-kit app/main.cpp)\n\
         target_link_libraries(geo-kit PRIVATE geo::core)\n\
         add_executable(geo_example lib/core/example.cpp)\n\
         target_link_libraries(geo_example PRIVATE geo::core)\n\
         add_executable(geo_tests tests/test.cpp)\n\
         target_compile_options(geo_tests PRIVATE -fsanitize=address)\n\
         target_link_libraries(geo_tests PRIVATE geo::core GTest::gtest_main)\n",
    )
    .unwrap();
    fs::write(
        root.join("lib/core/geo.cppm"),
        "export module geo;\nexport import geo.vec;\nexport int area(int w, int h);\n",
    )
    .unwrap();
    fs::write(
        root.join("lib/core/vec.cppm"),
        "export module geo.vec;\nexport struct Vec { int x, y; };\n",
    )
    .unwrap();
    fs::write(
        root.join("lib/core/geo_impl.cpp"),
        "module;\n#include \"geo_cfg.h\"\nmodule geo;\n\
         int area(int w, int h) { return w * h * GEO_SCALE + GEO_LOG + GEO_BIAS; }\n",
    )
    .unwrap();
    fs::write(root.join("inc/geo_cfg.h"), "#define GEO_BIAS 1\n").unwrap();
    fs::write(
        root.join("lib/core/example.cpp"),
        "import geo;\nint main() { return area(1, 1); }\n",
    )
    .unwrap();
    fs::write(root.join("tests/test.cpp"), "int main() {}\n").unwrap();
    fs::write(
        root.join("app/main.cpp"),
        "#include <cstdio>\nimport geo;\n\
         int main() { Vec v{2, 3}; std::printf(\"%d\\n\", area(v.x, v.y)); }\n",
    )
    .unwrap();

    let output = run_cmod(root, &["migrate", "cmake"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    assert!(
        manifest.contains("name = \"geo\"\nroot = \"lib/core/geo.cppm\""),
        "{}",
        manifest
    );
    assert!(!manifest.contains("-fsanitize"), "{}", manifest);
    assert!(!manifest.contains("geo_core"), "{}", manifest);

    let output = run_cmod_with_llvm(root, &["build"]);
    assert!(output.status.success(), "{}\n{}", stderr(&output), manifest);
    let run = Command::new(root.join("build/debug/geo-kit"))
        .output()
        .expect("failed to run the migrated binary");
    assert_eq!(stdout(&run).trim(), "19");
}

// ─── Group 10: Compile Commands ─────────────────────────────────────────────

#[test]
fn test_e2e_compile_commands_creates_file() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cctest");

    let output = run_cmod(tmp.path(), &["compile-commands"]);
    assert!(
        output.status.success(),
        "compile-commands failed: {}",
        stderr(&output)
    );
    assert!(tmp.path().join("compile_commands.json").exists());
}

#[test]
fn test_e2e_compile_commands_valid_json() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cctest2");

    run_cmod(tmp.path(), &["compile-commands"]);

    let content = fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap();
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&content);
    assert!(parsed.is_ok(), "compile_commands.json should be valid JSON");

    let arr = parsed.unwrap();
    assert!(arr.is_array());
    // Each entry should have "file", "directory", "command" or "arguments"
    for entry in arr.as_array().unwrap() {
        assert!(
            entry.get("file").is_some(),
            "entry missing 'file': {:?}",
            entry
        );
        assert!(
            entry.get("directory").is_some(),
            "entry missing 'directory': {:?}",
            entry
        );
    }
}

// ─── Group 11: Graph Visualization ──────────────────────────────────────────

#[test]
fn test_e2e_graph_ascii() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "graphtest");

    let output = run_cmod(tmp.path(), &["graph"]);
    assert!(output.status.success(), "graph failed: {}", stderr(&output));

    let out = stdout(&output);
    assert!(
        out.contains("graphtest"),
        "ASCII graph should show project name"
    );
}

#[test]
fn test_e2e_graph_dot_format() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "graphtest2");

    let output = run_cmod(tmp.path(), &["graph", "--format", "dot"]);
    assert!(
        output.status.success(),
        "graph --format dot failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(
        out.contains("digraph"),
        "DOT output should contain 'digraph'"
    );
    assert!(
        out.contains("rankdir"),
        "DOT output should contain 'rankdir'"
    );
}

#[test]
fn test_e2e_graph_json_format() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "graphtest3");

    let output = run_cmod(tmp.path(), &["graph", "--format", "json"]);
    assert!(
        output.status.success(),
        "graph --format json failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&out);
    assert!(
        parsed.is_ok(),
        "graph JSON output should be valid JSON, got: {}",
        out
    );
}

#[test]
fn test_e2e_graph_with_filter() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "graphfilter");

    let output = run_cmod(tmp.path(), &["graph", "--filter", "local"]);
    assert!(
        output.status.success(),
        "graph --filter failed: {}",
        stderr(&output)
    );
}

// ─── Group 12: Verify Command ───────────────────────────────────────────────

#[test]
fn test_e2e_verify_valid_project() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "verified");

    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "verify failed: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("Verification passed")
            || stderr(&output).contains("No issues")
            || stderr(&output).contains("verification passed")
            || stderr(&output).contains("no issues")
            || stderr(&output).contains("Verified")
    );
}

#[test]
fn test_e2e_verify_name_mismatch() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "mismatch");

    // Change the module declaration in source to not match manifest
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module wrong_name;\n\nexport namespace wrong {}\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        !output.status.success(),
        "verify should fail with name mismatch"
    );
    assert!(stderr(&output).contains("mismatch") || stderr(&output).contains("declares"));
}

#[test]
fn test_e2e_verify_missing_source() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "nosrc");

    // Remove all source files
    fs::remove_dir_all(tmp.path().join("src")).unwrap();

    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        !output.status.success(),
        "verify should fail with missing sources"
    );
}

#[test]
fn test_e2e_verify_verbose() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "vverify");

    let output = run_cmod(tmp.path(), &["-v", "verify"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("Checking") || err.contains("manifest") || err.contains("module"),
        "verbose verify should show detailed checks, got: {}",
        err
    );
}

// ─── Group 13: Check Command ────────────────────────────────────────────────

#[test]
fn test_e2e_check_valid_module() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "checkme");

    let output = run_cmod(tmp.path(), &["check"]);
    assert!(output.status.success(), "check failed: {}", stderr(&output));
    assert!(stderr(&output).contains("passed") || stderr(&output).contains("check"));
}

#[test]
fn test_e2e_check_reserved_prefix() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "stdmod");

    // Modify the module name to use reserved "std" prefix
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    let manifest = manifest.replace("local.stdmod", "std.mymod");
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();

    // Update source to match
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module std.mymod;\n\nexport namespace stdmod {}\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["check"]);
    assert!(
        !output.status.success(),
        "check should fail for reserved prefix"
    );
    assert!(stderr(&output).contains("reserved") || stderr(&output).contains("std"));
}

#[test]
fn test_e2e_check_source_mismatch() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "mismatch2");

    // Make source module name differ from manifest
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module different_name;\n\nexport namespace mismatch2 {}\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["check"]);
    assert!(
        !output.status.success(),
        "check should fail for module name mismatch"
    );
    assert!(stderr(&output).contains("mismatch"));
}

// ─── Group 14: Status Command ───────────────────────────────────────────────

#[test]
fn test_e2e_status_output() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "statustest");

    let output = run_cmod(tmp.path(), &["status"]);
    assert!(
        output.status.success(),
        "status failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(
        out.contains("statustest"),
        "status should show project name"
    );
    assert!(out.contains("Module:") || out.contains("local.statustest"));
    assert!(out.contains("Sources:"));
}

#[test]
fn test_e2e_status_shows_build_dir() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "statusbuild");
    run_cmod_with_llvm(tmp.path(), &["build"]);

    let output = run_cmod(tmp.path(), &["status"]);
    assert!(output.status.success());

    let out = stdout(&output);
    assert!(out.contains("Build dir:"));
}

// ─── Group 15: Explain Command ──────────────────────────────────────────────

#[test]
fn test_e2e_explain_existing_module() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "explaintest");

    let output = run_cmod(tmp.path(), &["explain", "local.explaintest"]);
    assert!(
        output.status.success(),
        "explain failed: {}",
        stderr(&output)
    );

    let out = stdout(&output);
    assert!(out.contains("Module:") || out.contains("local.explaintest"));
    assert!(out.contains("Source:") || out.contains("lib.cppm"));
}

#[test]
fn test_e2e_explain_nonexistent_module() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "explaintest2");

    let output = run_cmod(tmp.path(), &["explain", "nonexistent"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("not found"));
}

// ─── Group 16: Lint Command ─────────────────────────────────────────────────

#[test]
fn test_e2e_lint_clean_source() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "linttest");

    let output = run_cmod(tmp.path(), &["lint"]);
    assert!(output.status.success(), "lint failed: {}", stderr(&output));
}

#[test]
fn test_e2e_lint_detects_issues() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "lintbad");

    // Write source with known lint issues
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "export module local.lintbad;\n\n#pragma once\nusing namespace std;\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["-v", "lint"]);
    assert!(output.status.success()); // lint returns success even with warnings
    let err = stderr(&output);
    assert!(
        err.contains("warning") || err.contains("#pragma once") || err.contains("using namespace"),
        "lint should detect issues, got: {}",
        err
    );
}

// ─── Group 17: Fmt Command ─────────────────────────────────────────────────

#[test]
fn test_e2e_fmt_check_mode() {
    if !has_clang_format() {
        eprintln!("Skipping: clang-format not available");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "fmttest");

    let output = run_cmod(tmp.path(), &["fmt", "--check"]);
    // May pass or fail depending on default formatting
    // Just check it runs without crashing
    let _ = output.status;
}

/// `fmt --check` names the files to format by path, without calling it a
/// build failure, and adds up a workspace's members.
#[test]
fn test_e2e_fmt_check_reports_unformatted_files() {
    if !has_clang_format() {
        eprintln!("Skipping: clang-format not available");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [workspace]\nmembers = [\"a\", \"b\"]\n",
    )
    .unwrap();
    for name in ["a", "b"] {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2023\"\n"),
        )
        .unwrap();
        fs::write(dir.join("src/ok.cpp"), "int ok() { return 0; }\n").unwrap();
        fs::write(dir.join("src/main.cpp"), "int  main( ){return 0;}\n").unwrap();
    }

    let output = run_cmod(root, &["fmt", "--check"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains(
            "2 file(s) need formatting across 2 member(s): a/src/main.cpp, b/src/main.cpp"
        ),
        "{}",
        err
    );
    assert!(!err.contains("build failed"), "{}", err);

    let output = run_cmod(&root.join("a"), &["fmt", "--check"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("1 file(s) need formatting: src/main.cpp"),
        "{}",
        stderr(&output)
    );

    let output = run_cmod(root, &["fmt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(root, &["fmt", "--check"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn test_e2e_fmt_no_clang_format() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "fmttest2");

    // Run with a PATH that doesn't include clang-format
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["fmt"])
        .current_dir(tmp.path())
        .env("PATH", "/usr/bin") // minimal PATH without clang-format
        .env_remove("CXX") // nor the one beside the compiler
        .output()
        .unwrap();

    // Should fail because clang-format is not found
    if !has_clang_format() {
        // Only assert failure if clang-format genuinely isn't at /usr/bin
        assert!(!output.status.success() || stderr(&output).contains("clang-format"));
    }
}

// ─── Group 18: Tidy Command ────────────────────────────────────────────────

#[test]
fn test_e2e_tidy_no_unused() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tidytest");

    let output = run_cmod(tmp.path(), &["tidy"]);
    assert!(output.status.success(), "tidy failed: {}", stderr(&output));
    assert!(
        stderr(&output).contains("All dependencies are used") || stderr(&output).contains("used")
    );
}

#[test]
fn test_e2e_tidy_detects_unused() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tidyunused");

    // Add a dependency that is never imported
    let lib_dir = tmp.path().join("libs/unused_lib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"unused_lib\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    run_cmod(
        tmp.path(),
        &["add", "unused_lib", "--path", "./libs/unused_lib"],
    );

    let output = run_cmod(tmp.path(), &["tidy"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(err.contains("Unused") || err.contains("unused_lib"));
}

/// A dependency used only through its headers, or through a module its
/// interface declares under another name than its manifest's, is used:
/// `cmod tidy --apply` used to delete both, and break the build.
#[test]
fn test_e2e_tidy_keeps_dependencies_used_by_header_or_module() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tidyused");

    let headers = tmp.path().join("libs/headers");
    fs::create_dir_all(headers.join("include/hdr")).unwrap();
    fs::write(
        headers.join("cmod.toml"),
        "[package]\nname = \"headers\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    fs::write(
        headers.join("include/hdr/util.h"),
        "inline int util() { return 1; }\n",
    )
    .unwrap();

    let renamed = tmp.path().join("libs/renamed");
    fs::create_dir_all(renamed.join("src")).unwrap();
    fs::write(
        renamed.join("cmod.toml"),
        "[package]\nname = \"renamed\"\nversion = \"1.0.0\"\n\n\
         [module]\nname = \"local.renamed\"\nroot = \"src/lib.cppm\"\n",
    )
    .unwrap();
    fs::write(
        renamed.join("src/lib.cppm"),
        "export module vendor.actual;\nexport int actual() { return 2; }\n",
    )
    .unwrap();

    let unused = tmp.path().join("libs/unused");
    fs::create_dir_all(unused.join("include/other")).unwrap();
    fs::write(
        unused.join("cmod.toml"),
        "[package]\nname = \"unused\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    fs::write(unused.join("include/other/x.h"), "\n").unwrap();

    for (name, path) in [
        ("headers", "./libs/headers"),
        ("renamed", "./libs/renamed"),
        ("unused", "./libs/unused"),
    ] {
        let output = run_cmod(tmp.path(), &["add", name, "--path", path]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    fs::write(
        tmp.path().join("src/main.cpp"),
        "#include <hdr/util.h>\nimport vendor.actual;\nint main() { return util() + actual(); }\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["tidy", "--apply"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(
        manifest.contains("headers"),
        "{}\n{}",
        stderr(&output),
        manifest
    );
    assert!(
        manifest.contains("renamed"),
        "{}\n{}",
        stderr(&output),
        manifest
    );
    assert!(
        !manifest.contains("libs/unused"),
        "{}\n{}",
        stderr(&output),
        manifest
    );
}

/// A git dependency that is not checked out cannot be checked: tidy says
/// so, and `--apply` keeps it.
#[test]
fn test_e2e_tidy_keeps_unfetched_dependencies() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tidyunfetched");
    let manifest_path = tmp.path().join("cmod.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    fs::write(
        &manifest_path,
        manifest.replace(
            "[dependencies]\n",
            "[dependencies]\n\"github.com/example/absent\" = \"^1.0\"\n",
        ),
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["tidy", "--apply"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("not checked out"),
        "{}",
        stderr(&output)
    );
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    assert!(
        manifest.contains("github.com/example/absent"),
        "{}",
        manifest
    );
}

/// A lockfile any command saves verifies: `cmod remove` kept the hash of
/// the lockfile it loaded, so `cmod build --verify` rejected the lockfile
/// it had just written.
#[test]
fn test_e2e_lockfile_verifies_after_remove() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "lockverify");
    let lib_dir = tmp.path().join("libs/extra");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"extra\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    let output = run_cmod(tmp.path(), &["add", "extra", "--path", "./libs/extra"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(
        lock.contains("extra") && lock.contains("integrity"),
        "{}",
        lock
    );

    let output = run_cmod(tmp.path(), &["remove", "extra"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(lock.contains("integrity"), "{}", lock);
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--verify"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn test_e2e_tidy_apply_removes() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tidyapply");

    let lib_dir = tmp.path().join("libs/dead_dep");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"dead_dep\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();

    run_cmod(
        tmp.path(),
        &["add", "dead_dep", "--path", "./libs/dead_dep"],
    );

    // Verify the dep is there
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(manifest.contains("dead_dep"));

    // Apply tidy
    let output = run_cmod(tmp.path(), &["tidy", "--apply"]);
    assert!(
        output.status.success(),
        "tidy --apply failed: {}",
        stderr(&output)
    );

    // Verify the dep was removed
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(
        !manifest.contains("dead_dep"),
        "dead_dep should have been removed by tidy --apply"
    );
}

// ─── Group 19: SBOM Command ────────────────────────────────────────────────

#[test]
fn test_e2e_sbom_stdout() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "sbomtest");

    let output = run_cmod(tmp.path(), &["sbom"]);
    assert!(output.status.success(), "sbom failed: {}", stderr(&output));

    let out = stdout(&output);
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&out);
    assert!(
        parsed.is_ok(),
        "SBOM output should be valid JSON, got: {}",
        out
    );
}

#[test]
fn test_e2e_sbom_to_file() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "sbomfile");

    let sbom_path = tmp.path().join("sbom.json");
    let output = run_cmod(tmp.path(), &["sbom", "-o", sbom_path.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "sbom -o failed: {}",
        stderr(&output)
    );
    assert!(sbom_path.exists(), "SBOM file should exist");

    let content = fs::read_to_string(&sbom_path).unwrap();
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&content);
    assert!(parsed.is_ok(), "SBOM file should contain valid JSON");
}

// ─── Group 20: Publish Command ──────────────────────────────────────────────

#[test]
fn test_e2e_publish_dry_run() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "pubtest");

    // Initialize a git repo so publish can work
    Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    // Disable commit signing in this temp repo (may be enabled globally)
    Command::new("git")
        .args(["config", "commit.gpgsign", "false"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "test"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@test.com"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let output = run_cmod(tmp.path(), &["publish", "--dry-run", "--skip-governance"]);
    assert!(
        output.status.success(),
        "publish --dry-run failed: {}",
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(err.contains("Dry run") || err.contains("dry run") || err.contains("would create"));
}

#[test]
fn test_e2e_publish_dirty_tree_fails() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "pubdirty");

    // Initialize git repo but don't commit everything
    Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    // Don't add files — tree is dirty
    let output = run_cmod(tmp.path(), &["publish"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("uncommitted")
            || stderr(&output).contains("dirty")
            || stderr(&output).contains("change")
    );
}

#[test]
fn test_e2e_publish_creates_tag() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "pubtag");

    // Set up clean git repo with user identity (required on CI)
    Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    // Disable commit signing in this temp repo (may be enabled globally)
    Command::new("git")
        .args(["config", "commit.gpgsign", "false"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "tag.gpgsign", "false"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "test"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@test.com"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let output = run_cmod(tmp.path(), &["publish", "--skip-governance"]);
    assert!(
        output.status.success(),
        "publish failed: {}",
        stderr(&output)
    );

    // Verify tag was created
    let tag_output = Command::new("git")
        .args(["tag", "--list", "v0.1.0"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let tags = String::from_utf8_lossy(&tag_output.stdout);
    assert!(
        tags.contains("v0.1.0"),
        "tag v0.1.0 should exist after publish"
    );
}

// ─── Group 21: Vendor Command ───────────────────────────────────────────────

#[test]
fn test_e2e_vendor_no_deps() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "vendortest");
    run_cmod(tmp.path(), &["resolve"]);

    let output = run_cmod(tmp.path(), &["vendor"]);
    assert!(
        output.status.success(),
        "vendor failed: {}",
        stderr(&output)
    );
    assert!(tmp.path().join("vendor").exists());
    assert!(tmp.path().join("vendor/config.toml").exists());
}

#[test]
fn test_e2e_vendor_sync() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "vendorsync");
    run_cmod(tmp.path(), &["resolve"]);

    // First vendor
    run_cmod(tmp.path(), &["vendor"]);

    // Vendor with --sync
    let output = run_cmod(tmp.path(), &["vendor", "--sync"]);
    assert!(
        output.status.success(),
        "vendor --sync failed: {}",
        stderr(&output)
    );
}

/// A path dependency is not vendored, and does not stop `cmod vendor`;
/// `--sync` leaves a directory in `vendor/` that cmod did not make.
#[test]
fn test_e2e_vendor_with_a_path_dependency() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    init_project(root, "vendorpath");
    fs::create_dir_all(root.join("vendor/utils")).unwrap();
    init_project(&root.join("vendor/utils"), "my_utils");
    let manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        manifest.replace(
            "[dependencies]",
            "[dependencies]\nmy_utils = { path = \"vendor/utils\" }",
        ),
    )
    .unwrap();
    let output = run_cmod(root, &["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(fs::read_to_string(root.join("cmod.lock"))
        .unwrap()
        .contains("path:vendor/utils"));

    for args in [&["vendor"][..], &["vendor", "--sync"]] {
        let output = run_cmod(root, args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        assert!(root.join("vendor/utils/cmod.toml").is_file(), "{args:?}");
        assert!(!root.join("vendor/my_utils").exists(), "{args:?}");
        let config = fs::read_to_string(root.join("vendor/config.toml")).unwrap();
        assert!(!config.contains("my_utils"), "{args:?}: {config}");
    }
}

/// `cmod vendor` writes the locked commit's files, which an `--offline`
/// build then uses without fetching anything; a vendored file changed
/// afterwards stops the build until `cmod vendor` restores it.
#[test]
fn test_e2e_vendored_dependency_builds_offline() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();

    // The dependency's repository, with one commit.
    let upstream = tmp.path().join("upstream");
    fs::create_dir_all(upstream.join("src")).unwrap();
    fs::write(
        upstream.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2023\"\n\n\
         [module]\nname = \"vend.dep\"\nroot = \"src/lib.cppm\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        upstream.join("src/lib.cppm"),
        "export module vend.dep;\nexport int answer() { return 42; }\n",
    )
    .unwrap();
    let repo = git2::Repository::init(&upstream).unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("t", "t@example.com").unwrap();
    let commit = repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();

    let root = tmp.path().join("app");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [dependencies]\n\"github.com/test/dep\" = \"^1.0\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"binary\"\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "import vend.dep;\nint main() { return answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();
    fs::write(
        root.join("cmod.lock"),
        format!(
            "version = 1\n\n[[package]]\nname = \"github.com/test/dep\"\nversion = \"1.0.0\"\n\
             source = \"git\"\nrepo = \"{}\"\ncommit = \"{}\"\n",
            upstream.display().to_string().replace('\\', "/"),
            commit
        ),
    )
    .unwrap();

    let output = run_cmod(&root, &["vendor"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let vendored = root.join("vendor/github.com_test_dep");
    assert!(vendored.join("src/lib.cppm").is_file());
    assert!(
        !vendored.join(".git").exists(),
        "vendored with its repository"
    );

    // Offline, from vendor/ alone: nothing is fetched into build/deps.
    let output = run_cmod_with_llvm(&root, &["--offline", "build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!root.join("build/deps").exists());
    let run = Command::new(root.join("build/debug/app")).status().unwrap();
    assert!(run.success());

    fs::write(
        vendored.join("src/lib.cppm"),
        "export module vend.dep;\nexport int answer() { return 7; }\n",
    )
    .unwrap();
    let output = run_cmod_with_llvm(&root, &["--offline", "build"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("src/lib.cppm changed"),
        "{}",
        stderr(&output)
    );

    // Restoring it needs the commit: --offline, there is no copy to take
    // it from; online, it is cloned again.
    let output = run_cmod(&root, &["--offline", "vendor"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("--offline does not fetch"),
        "{}",
        stderr(&output)
    );
    let output = run_cmod(&root, &["vendor"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run_cmod_with_llvm(&root, &["--offline", "build"]);
    assert!(output.status.success(), "{}", stderr(&output));

    // ADR 0011, C4: a copy that cannot be checked, and a vendored git
    // checkout with a changed file, are errors from `build`, its dry run
    // and `verify`; what each says to run repairs them.
    let refused = |why: &str| {
        for args in [
            &["--offline", "build"][..],
            &["--offline", "build", "--dry-run"],
            &["verify"],
        ] {
            let output = run_cmod_with_llvm(&root, args);
            let log = format!("{}{}", stdout(&output), stderr(&output));
            assert!(!output.status.success(), "{args:?}: {log}");
            assert!(log.contains(why), "{args:?}: {log}");
            assert!(log.contains("cmod vendor --sync"), "{args:?}: {log}");
        }
        let output = run_cmod(&root, &["vendor", "--sync"]);
        assert!(output.status.success(), "{}", stderr(&output));
        let output = run_cmod_with_llvm(&root, &["--offline", "build"]);
        assert!(output.status.success(), "{}", stderr(&output));
    };
    fs::remove_file(vendored.join(".cmod-checksum.json")).unwrap();
    refused("has no .cmod-checksum.json");

    fs::remove_dir_all(&vendored).unwrap();
    git2::Repository::clone(upstream.to_str().unwrap(), &vendored).unwrap();
    let output = run_cmod_with_llvm(&root, &["--offline", "build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    fs::write(vendored.join("src/lib.cppm"), "export module evil;\n").unwrap();
    refused("has local changes (src/lib.cppm)");
}

// ─── Group 22: Cache Operations ─────────────────────────────────────────────

#[test]
fn test_e2e_cache_status() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cachetest");

    let output = run_cmod(tmp.path(), &["cache", "status"]);
    assert!(
        output.status.success(),
        "cache status failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_cache_clean() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cacheclean");

    let output = run_cmod(tmp.path(), &["cache", "clean"]);
    assert!(
        output.status.success(),
        "cache clean failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_cache_gc() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "cachegc");

    let output = run_cmod(tmp.path(), &["cache", "gc"]);
    assert!(
        output.status.success(),
        "cache gc failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_cache_after_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "cachebuild");

    run_cmod_with_llvm(tmp.path(), &["build"]);

    let output = run_cmod(tmp.path(), &["cache", "status"]);
    assert!(output.status.success());
}

// ─── Group 23: Toolchain Command ────────────────────────────────────────────

#[test]
fn test_e2e_toolchain_show() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tcshow");

    let output = run_cmod(tmp.path(), &["toolchain", "show"]);
    assert!(
        output.status.success(),
        "toolchain show failed: {}",
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(err.contains("Compiler") || err.contains("compiler") || err.contains("clang"));
    assert!(err.contains("Standard") || err.contains("C++"));
}

#[test]
fn test_e2e_toolchain_check() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "tccheck");

    let output = run_cmod(tmp.path(), &["toolchain", "check"]);
    // May succeed or fail depending on whether clang is on PATH
    // Just verify it doesn't crash
    let _ = output.status;
}

// ─── Group 24: Search Command ───────────────────────────────────────────────

#[test]
fn test_e2e_search_no_results() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "searchtest");

    let output = run_cmod(tmp.path(), &["search", "nonexistent_lib_xyz"]);
    assert!(output.status.success());
    assert!(
        stderr(&output).contains("No modules matching")
            || stderr(&output).contains("no modules matching")
    );
}

#[test]
fn test_e2e_search_finds_dependency() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "searchfind");

    // Add a dependency so we have something to search for
    let lib_dir = tmp.path().join("libs/searchable");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"searchable\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    run_cmod(
        tmp.path(),
        &["add", "searchable", "--path", "./libs/searchable"],
    );

    let output = run_cmod(tmp.path(), &["search", "search"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(err.contains("searchable") || err.contains("Found"));
}

// ─── Group 25: Audit Command ────────────────────────────────────────────────

#[test]
fn test_e2e_audit_no_deps() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "audittest");

    let output = run_cmod(tmp.path(), &["audit"]);
    assert!(output.status.success(), "audit failed: {}", stderr(&output));
    assert!(
        stderr(&output).contains("No dependencies")
            || stderr(&output).contains("No issues")
            || stderr(&output).contains("audit")
    );
}

// ─── Group 26: Plugin Command ───────────────────────────────────────────────

#[test]
fn test_e2e_plugin_list_empty() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "plugintest");

    let output = run_cmod(tmp.path(), &["plugin", "list"]);
    assert!(
        output.status.success(),
        "plugin list failed: {}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("No plugins") || stderr(&output).contains("no plugins"));
}

#[test]
fn test_e2e_plugin_run_nonexistent() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "plugintest2");

    let output = run_cmod(tmp.path(), &["plugin", "run", "nonexistent"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("not found"));
}

// ─── Group 27: Global Flags ─────────────────────────────────────────────────

#[test]
fn test_e2e_help_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("--help")
        .output()
        .unwrap();

    assert!(output.status.success());
    let out = stdout(&output);
    assert!(out.contains("cmod"));
    assert!(out.contains("build") || out.contains("Build"));
    assert!(out.contains("init") || out.contains("Init"));
}

#[test]
fn test_e2e_version_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .arg("--version")
        .output()
        .unwrap();

    assert!(output.status.success());
    let out = stdout(&output);
    assert!(out.contains("cmod"));
}

#[test]
fn test_e2e_locked_flag_without_lockfile() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "lockedtest");

    // cmod build --locked should fail if cmod.lock does not exist AND there are dependencies
    let lib_dir = tmp.path().join("libs/dep");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    run_cmod(tmp.path(), &["add", "dep", "--path", "./libs/dep"]);

    // Delete the lockfile that `cmod add` resolved
    std::fs::remove_file(tmp.path().join("cmod.lock")).unwrap();

    let output = run_cmod(tmp.path(), &["--locked", "build"]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(err.contains("lockfile") || err.contains("not found"));
}

// ─── Group 28: Full E2E Workflows ───────────────────────────────────────────

#[test]
fn test_e2e_full_lifecycle() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();

    // 1. Init
    init_project_with_source(tmp.path(), "lifecycle");

    // 2. Resolve
    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve failed: {}",
        stderr(&output)
    );
    assert!(tmp.path().join("cmod.lock").exists());

    // 3. Verify
    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "verify failed: {}",
        stderr(&output)
    );

    // 4. Build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "build failed: {}", stderr(&output));

    // 5. Test
    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(output.status.success(), "test failed: {}", stderr(&output));

    // 6. Run
    let output = run_cmod_with_llvm(tmp.path(), &["run"]);
    assert!(output.status.success(), "run failed: {}", stderr(&output));

    // 7. Clean
    let output = run_cmod(tmp.path(), &["clean"]);
    assert!(output.status.success(), "clean failed: {}", stderr(&output));
    assert!(!tmp.path().join("build").exists());
}

#[test]
fn test_e2e_workspace_lifecycle() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();

    // 1. Init workspace
    run_cmod(tmp.path(), &["init", "--workspace", "--name", "monorepo"]);

    // 2. Add core member with a module (library — no main)
    run_cmod(tmp.path(), &["workspace", "add", "core"]);
    fs::write(
        tmp.path().join("core/src/lib.cppm"),
        "export module local.core;\n\nexport namespace core {\n    int value() { return 42; }\n}\n",
    )
    .unwrap();
    // Mark core as static lib
    let core_manifest = fs::read_to_string(tmp.path().join("core/cmod.toml")).unwrap();
    let core_manifest = core_manifest.replace("type = \"binary\"", "type = \"static-lib\"");
    fs::write(tmp.path().join("core/cmod.toml"), core_manifest).unwrap();
    let _ = fs::remove_file(tmp.path().join("core/src/main.cpp"));

    // 3. Add app member that imports core (binary)
    run_cmod(tmp.path(), &["workspace", "add", "app"]);
    // Declare core as a path dependency so workspace PCM propagation works
    let app_manifest = fs::read_to_string(tmp.path().join("app/cmod.toml")).unwrap();
    let app_manifest = if app_manifest.contains("[dependencies]") {
        app_manifest.replace(
            "[dependencies]",
            "[dependencies]\ncore = { path = \"../core\" }",
        )
    } else {
        format!(
            "{}\n[dependencies]\ncore = {{ path = \"../core\" }}\n",
            app_manifest
        )
    };
    fs::write(tmp.path().join("app/cmod.toml"), app_manifest).unwrap();
    fs::write(
        tmp.path().join("app/src/lib.cppm"),
        "export module local.app;\nimport local.core;\n\nexport namespace app {\n    int get() { return core::value(); }\n}\n",
    ).unwrap();
    fs::write(
        tmp.path().join("app/src/main.cpp"),
        "import local.app;\n\nint main() {\n    return app::get() == 42 ? 0 : 1;\n}\n",
    )
    .unwrap();

    // 4. List workspace
    let output = run_cmod(tmp.path(), &["workspace", "list"]);
    assert!(output.status.success());
    let err = stderr(&output);
    assert!(err.contains("core"));
    assert!(err.contains("app"));

    // 5. Build workspace
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "workspace build failed: {}",
        stderr(&output)
    );

    // 6. Verify
    let output = run_cmod(tmp.path(), &["verify"]);
    assert!(
        output.status.success(),
        "workspace verify failed: {}",
        stderr(&output)
    );
}

#[test]
fn test_e2e_build_then_modify_rebuild() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "rebuild");

    // First build
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "first build failed: {}",
        stderr(&output)
    );

    // Modify source
    let cpp_name = "rebuild";
    let module_name = format!("local.{}", cpp_name);
    fs::write(
        tmp.path().join("src/lib.cppm"),
        format!(
            "export module {};\n\nexport namespace {} {{\n    int add(int a, int b) {{ return a + b; }}\n    int sub(int a, int b) {{ return a - b; }}\n}} // namespace {}\n",
            module_name, cpp_name, cpp_name
        ),
    ).unwrap();

    // Rebuild — should detect changes
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(
        output.status.success(),
        "rebuild failed: {}",
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(err.contains("Build complete") || err.contains("compiled") || err.contains("Building"));
}

// ─── Group: Resolve Command ─────────────────────────────────────────────────

#[test]
fn test_e2e_resolve_creates_lockfile() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "resolveme");

    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve failed: {}",
        stderr(&output)
    );
    assert!(tmp.path().join("cmod.lock").exists());
}

#[test]
fn test_e2e_resolve_with_path_dep() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "resolvedep");

    let lib_dir = tmp.path().join("libs/pathlib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(
        lib_dir.join("cmod.toml"),
        "[package]\nname = \"pathlib\"\nversion = \"0.5.0\"\n",
    )
    .unwrap();

    run_cmod(tmp.path(), &["add", "pathlib", "--path", "./libs/pathlib"]);

    let output = run_cmod(tmp.path(), &["resolve"]);
    assert!(
        output.status.success(),
        "resolve with path dep failed: {}",
        stderr(&output)
    );

    let lockfile = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(lockfile.contains("pathlib"));
}

/// `cmod.lock` holds every target's dependencies, but the build fetches,
/// builds and links only those of its own target: a matching
/// `[target.*.dependencies]` block's path dependency is built and linked,
/// a non-matching one's is not, even though its sources do not compile.
/// The predicates hold on every host CI runs on.
#[test]
fn test_e2e_build_uses_only_its_targets_dependencies() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "tgt",
        "\n[target.'cfg(any(unix, windows))'.dependencies]\n\
         dep = { path = \"libs/dep\" }\n\n\
         [target.'cfg(not(any(unix, windows)))'.dependencies]\n\
         broken = { path = \"libs/broken\" }\n",
    );
    for (name, module, body) in [
        ("dep", "local.dep", "export inline int f() { return 7; }\n"),
        ("broken", "local.broken", "this is not C++;\n"),
    ] {
        let dir = tmp.path().join("libs").join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
                 [module]\nname = \"{module}\"\nroot = \"src/lib.cppm\"\n\n\
                 [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
                 [build]\ntype = \"static-lib\"\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("src/lib.cppm"),
            format!("export module {module};\n\n{body}"),
        )
        .unwrap();
    }
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.dep;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", f()); }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(tmp.path().join("cmod.lock")).unwrap();
    assert!(lock.contains("name = \"broken\""), "{}", lock);
    assert!(lock.contains("name = \"dep\""), "{}", lock);

    assert_eq!(build_and_run(tmp.path(), "tgt", &["build"]), "7");
    assert!(tmp.path().join("libs/dep/build").exists());
    assert!(
        !tmp.path().join("libs/broken/build").exists(),
        "the other target's dependency was built"
    );
}

/// A package whose `win/` directory only a `[target.*.build]` block that
/// never matches names (`cfg(all(unix, windows))`), so it is another
/// platform's on every host. `win/plat.cpp` alone uses two path
/// dependencies, one through a module and one through a header.
fn write_other_platform_package(root: &Path) {
    init_project(root, "otherplat");
    for (name, files) in [
        (
            "modlib",
            vec![(
                "src/lib.cppm",
                "export module vendor.modlib;\nexport int m() { return 1; }\n",
            )],
        ),
        (
            "hdrlib",
            vec![("include/hdr/util.h", "inline int util() { return 2; }\n")],
        ),
    ] {
        let dir = root.join("libs").join(name);
        for (file, text) in files {
            fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
            fs::write(dir.join(file), text).unwrap();
        }
        fs::write(
            dir.join("cmod.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n"),
        )
        .unwrap();
        let path = format!("./libs/{name}");
        let output = run_cmod(root, &["add", name, "--path", &path]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let mut manifest = fs::read_to_string(root.join("cmod.toml")).unwrap();
    manifest.push_str("\n[target.'cfg(all(unix, windows))'.build]\nsources = [\"win\"]\n");
    fs::write(root.join("cmod.toml"), manifest).unwrap();
    fs::create_dir_all(root.join("win")).unwrap();
    fs::write(
        root.join("win/plat.cpp"),
        "#include <hdr/util.h>\nimport vendor.modlib;\n\nint plat() { return util() + m(); }\n",
    )
    .unwrap();
}

/// `cmod tidy` reads every platform's sources: a dependency used only from
/// a directory that another platform's `[target.*.build]` block names is
/// used, and `--apply` keeps it.
#[test]
fn test_e2e_tidy_keeps_dependencies_used_by_another_platforms_sources() {
    let tmp = TempDir::new().unwrap();
    write_other_platform_package(tmp.path());

    let output = run_cmod(tmp.path(), &["tidy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("all dependencies are used"), "{}", err);

    let output = run_cmod(tmp.path(), &["tidy", "--apply"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    assert!(manifest.contains("libs/modlib"), "{}", manifest);
    assert!(manifest.contains("libs/hdrlib"), "{}", manifest);
}

/// `cmod fmt` and `cmod lint` read every platform's sources: a misformatted
/// file in a directory only another platform's block names is reported.
#[test]
fn test_e2e_fmt_check_reads_another_platforms_sources() {
    if !has_clang_format() {
        eprintln!("Skipping: clang-format not available");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_other_platform_package(tmp.path());
    let output = run_cmod(tmp.path(), &["fmt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    fs::write(tmp.path().join("win/bad.cpp"), "int  bad( ){return 0;}\n").unwrap();

    let output = run_cmod(tmp.path(), &["fmt", "--check"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("1 file(s) need formatting: win/bad.cpp"),
        "{}",
        err
    );
}

/// `cmod check` reads every platform's sources (an undeclared import in
/// another platform's directory is reported), but validates the module
/// graph of one build: two platforms' directories may each define the same
/// module.
#[test]
fn test_e2e_check_reads_every_platforms_sources() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "chk");
    let mut manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    manifest.push_str(
        "\n[target.'cfg(all(unix, windows))'.build]\nsources = [\"win\"]\n\n\
         [target.'cfg(not(any(unix, windows)))'.build]\nsources = [\"other\"]\n",
    );
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();
    for (dir, body) in [("win", "import undeclared.thing;\n"), ("other", "")] {
        fs::create_dir_all(tmp.path().join(dir)).unwrap();
        fs::write(
            tmp.path().join(dir).join("plat.cppm"),
            format!("export module local.chk.plat;\n{body}export int plat() {{ return 1; }}\n"),
        )
        .unwrap();
    }

    let output = run_cmod(tmp.path(), &["check"]);
    let err = stderr(&output);
    assert!(output.status.success(), "{}", err);
    assert!(
        err.contains("import 'undeclared.thing' does not match any declared dependency"),
        "{}",
        err
    );
    assert!(!err.contains("local.chk.plat"), "{}", err);
}

/// `cmod check` reports a host file importing a module that only another
/// platform's sources define: the host's build would not find it. A file of
/// that other platform may still import it.
#[test]
fn test_e2e_check_reports_import_of_another_platforms_module() {
    let tmp = TempDir::new().unwrap();
    init_project(tmp.path(), "chk");
    let mut manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    manifest.push_str("\n[target.'cfg(all(unix, windows))'.build]\nsources = [\"win\"]\n");
    fs::write(tmp.path().join("cmod.toml"), manifest).unwrap();
    fs::create_dir_all(tmp.path().join("win")).unwrap();
    fs::write(
        tmp.path().join("win/w.cppm"),
        "export module app.win;\nexport int winv() { return 0; }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("win/user.cpp"),
        "import app.win;\nint use_win() { return winv(); }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/host.cpp"),
        "import app.win;\nint host() { return winv(); }\n",
    )
    .unwrap();

    let output = run_cmod(tmp.path(), &["check"]);
    let err = stderr(&output);
    assert!(output.status.success(), "{}", err);
    assert!(
        err.contains(
            "import 'app.win' in src/host.cpp names a module only another target's sources define"
        ),
        "{}",
        err
    );
    assert!(!err.contains("win/user.cpp"), "{}", err);
    assert!(
        !err.contains("import 'app.win' does not match any declared dependency"),
        "{}",
        err
    );
}

// ─── Group 29: Rebuild Correctness ──────────────────────────────────────────
//
// Each of these failed on v0.1.0-alpha.6: the build succeeded and linked a
// binary built from old inputs.

/// Write a manifest for a binary package with its own cache directory, so
/// cache hits come only from this test's builds.
fn write_rebuild_manifest(dir: &Path, name: &str, extra: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let cache = dir.join(".test-cache");
    fs::write(
        dir.join("cmod.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
             [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"binary\"\n{extra}\n\
             [cache]\nlocal_path = {cache:?}\n"
        ),
    )
    .unwrap();
}

/// Build with `args`, then run the binary and return its stdout.
fn build_and_run(dir: &Path, name: &str, args: &[&str]) -> String {
    let output = run_cmod_with_llvm(dir, args);
    assert!(
        output.status.success(),
        "{:?} failed: {}",
        args,
        stderr(&output)
    );
    let run = Command::new(dir.join("build/debug").join(name))
        .output()
        .expect("failed to run built binary");
    assert!(run.status.success(), "binary failed: {}", stderr(&run));
    stdout(&run).trim().to_string()
}

/// A module interface and a plain TU that both include `include/value.h`.
fn write_header_project(dir: &Path) {
    write_rebuild_manifest(dir, "hdr", "include_dirs = [\"include\"]\n");
    fs::create_dir_all(dir.join("include")).unwrap();
    fs::write(dir.join("include/value.h"), "#define VALUE 1\n").unwrap();
    fs::write(
        dir.join("src/lib.cppm"),
        "module;\n#include \"value.h\"\nexport module local.hdr;\n\
         export int module_value() { return VALUE; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/plain.cpp"),
        "#include \"value.h\"\nint plain_value() { return VALUE * 10; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.cpp"),
        "import local.hdr;\n#include <cstdio>\nint plain_value();\n\
         int main() { std::printf(\"%d %d\\n\", module_value(), plain_value()); }\n",
    )
    .unwrap();
}

/// Rewrite a file so its mtime moves even on coarse-grained filesystems.
fn rewrite(path: &Path, content: &str) {
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(path, content).unwrap();
}

#[test]
fn test_e2e_header_change_rebuilds_includers() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_header_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "hdr", &["build"]), "1 10");

    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 2\n");
    assert_eq!(build_and_run(tmp.path(), "hdr", &["build"]), "2 20");

    // Touching a header without changing it rebuilds nothing.
    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 2\n");
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("compiled"),
        "touch should not recompile: {}",
        stderr(&output)
    );
}

/// `--force` skips build state and goes to the cache, whose keys used to
/// cover only the source file: it handed back the object built with the old
/// header.
#[test]
fn test_e2e_cache_key_covers_included_headers() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_header_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "hdr", &["build"]), "1 10");

    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 2\n");
    assert_eq!(
        build_and_run(tmp.path(), "hdr", &["build", "--force"]),
        "2 20"
    );

    // Back to the first header: every object comes from the cache.
    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 1\n");
    fs::remove_dir_all(tmp.path().join("build")).unwrap();
    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("3 cached"),
        "expected all cache hits: {}",
        stderr(&output)
    );
    let run = Command::new(tmp.path().join("build/debug/hdr"))
        .output()
        .unwrap();
    assert_eq!(stdout(&run).trim(), "1 10");
}

/// A TU that imports a module rebuilt earlier in the same build was checked
/// against the previous build's state, so it stayed "up-to-date" and kept
/// the old inlined body until the next build.
#[test]
fn test_e2e_module_change_rebuilds_importer_in_same_build() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "inl", "");
    let lib = tmp.path().join("src/lib.cppm");
    fs::write(
        &lib,
        "export module local.inl;\n\nexport inline int f() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.inl;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", f()); }\n",
    )
    .unwrap();
    assert_eq!(build_and_run(tmp.path(), "inl", &["build"]), "1");

    rewrite(
        &lib,
        "export module local.inl;\n\nexport inline int f() { return 2; }\n",
    );
    assert_eq!(build_and_run(tmp.path(), "inl", &["build"]), "2");
}

/// A path dependency's BMI was not an input of the TUs importing it: after
/// the dependency changed, they stayed "up-to-date" for good.
#[test]
fn test_e2e_path_dependency_change_rebuilds_importer() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "pd",
        "\n[dependencies]\ndep = { path = \"libs/dep\" }\n",
    );
    let dep = tmp.path().join("libs/dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [module]\nname = \"local.dep\"\nroot = \"src/lib.cppm\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    let lib = dep.join("src/lib.cppm");
    fs::write(
        &lib,
        "export module local.dep;\n\nexport inline int f() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.dep;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", f()); }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(build_and_run(tmp.path(), "pd", &["build"]), "1");

    rewrite(
        &lib,
        "export module local.dep;\n\nexport inline int f() { return 2; }\n",
    );
    assert_eq!(build_and_run(tmp.path(), "pd", &["build"]), "2");
}

/// A header-only library builds on its own: its headers are generated and
/// nothing is compiled. A binary without sources still fails.
#[test]
fn test_e2e_header_only_library_builds_as_the_root() {
    let tmp = TempDir::new().unwrap();
    let hdr = tmp.path().join("hdr");
    fs::create_dir_all(hdr.join("include")).unwrap();
    fs::create_dir_all(hdr.join("templates")).unwrap();
    fs::write(
        hdr.join("cmod.toml"),
        "[package]\nname = \"hdr\"\nversion = \"0.1.0\"\n\n\
         [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n\n\
         [configure]\nHDR_VALUE = 42\n\n\
         [[generate]]\ntemplate = \"templates/hdr_config.h.in\"\noutput = \"hdr/config.h\"\n",
    )
    .unwrap();
    fs::write(
        hdr.join("templates/hdr_config.h.in"),
        "#define HDR_VALUE @HDR_VALUE@\n",
    )
    .unwrap();
    fs::write(
        hdr.join("include/hdr.h"),
        "#include \"hdr/config.h\"\ninline int hdr_value() { return HDR_VALUE; }\n",
    )
    .unwrap();
    let output = run_cmod(&hdr, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("header-only"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(hdr.join("build/debug/gen/include/hdr/config.h")).unwrap(),
        "#define HDR_VALUE 42\n"
    );

    let bin = tmp.path().join("bin");
    fs::create_dir_all(bin.join("src")).unwrap();
    fs::write(
        bin.join("cmod.toml"),
        "[package]\nname = \"bin\"\nversion = \"0.1.0\"\n\n\
         [build]\ntype = \"binary\"\ninclude_dirs = [\"include\"]\n",
    )
    .unwrap();
    let output = run_cmod(&bin, &["build"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no source files found"),
        "{}",
        stderr(&output)
    );
}

/// `app` (in `dir/app`) uses `mid` by path, which uses `leaf` by path;
/// `mid.h` includes `leaf.h`. With `app_uses_leaf`, `app` lists `leaf` too,
/// so it reaches `leaf` as `app/../leaf` and as `app/../mid/../leaf`.
fn write_path_dep_chain(dir: &Path, app_uses_leaf: bool) -> std::path::PathBuf {
    let app = dir.join("app");
    let extra = if app_uses_leaf {
        "\n[dependencies]\nmid = { path = \"../mid\" }\nleaf = { path = \"../leaf\" }\n"
    } else {
        "\n[dependencies]\nmid = { path = \"../mid\" }\n"
    };
    write_rebuild_manifest(&app, "app", extra);
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"mid.h\"\n\
         int main() { std::printf(\"%d\\n\", mid_value()); }\n",
    )
    .unwrap();
    for (name, deps, header, source) in [
        (
            "mid",
            "[dependencies]\nleaf = { path = \"../leaf\" }\n\n",
            "#include \"leaf.h\"\nint mid_value();\n",
            "#include \"mid.h\"\nint mid_value() { return leaf_value() + 1; }\n",
        ),
        (
            "leaf",
            "",
            "int leaf_value();\n",
            "#include \"leaf.h\"\nint leaf_value() { return 41; }\n",
        ),
    ] {
        let pkg = dir.join(name);
        fs::create_dir_all(pkg.join("src")).unwrap();
        fs::create_dir_all(pkg.join("include")).unwrap();
        fs::write(
            pkg.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n{deps}\
                 [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n"
            ),
        )
        .unwrap();
        fs::write(pkg.join(format!("include/{name}.h")), header).unwrap();
        fs::write(pkg.join(format!("src/{name}.cpp")), source).unwrap();
    }
    app
}

/// A path dependency's own path dependencies reach the binary: their
/// headers through the one it includes, and their archives in its link.
#[test]
fn test_e2e_transitive_path_dependencies_are_linked() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = write_path_dep_chain(tmp.path(), false);
    assert_eq!(build_and_run(&app, "app", &["build"]), "42");
}

/// A package reached by two paths is one package: one build compiles it
/// once, and the next build, without the artifact cache, compiles and
/// links nothing.
#[test]
fn test_e2e_path_dependency_reached_twice_builds_once() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = write_path_dep_chain(tmp.path(), true);
    let output = run_cmod_with_llvm(&app, &["build", "--no-cache"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(output.status.success(), "{}", text);
    let compiles = text
        .lines()
        .filter(|l| l.contains("Compiled") && l.contains("leaf.cpp"))
        .count();
    assert_eq!(compiles, 1, "{}", text);
    assert_eq!(build_and_run(&app, "app", &["build", "--no-cache"]), "42");

    let output = run_cmod_with_llvm(&app, &["build", "--no-cache"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(output.status.success(), "{}", text);
    assert!(
        !text.contains("Compiled") && !text.contains("Linked"),
        "a second build did work: {}",
        text
    );
}

/// Write a library `name` in `dir/name`, of `kind`, with `deps` (a
/// `[dependencies]` table's lines) and, unless `source` is empty, one
/// source file.
fn write_lib(dir: &Path, name: &str, kind: &str, deps: &str, header: &str, source: &str) {
    let pkg = dir.join(name);
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::create_dir_all(pkg.join("include")).unwrap();
    fs::write(
        pkg.join("cmod.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\n{deps}\n\
             [build]\ntype = \"{kind}\"\ninclude_dirs = [\"include\"]\n"
        ),
    )
    .unwrap();
    fs::write(pkg.join(format!("include/{name}.h")), header).unwrap();
    if !source.is_empty() {
        fs::write(pkg.join(format!("src/{name}.cpp")), source).unwrap();
    }
}

/// Two header-only libraries that are path dependencies of each other
/// build: each is skipped where it recurs.
#[test]
fn test_e2e_header_only_path_dependency_cycle_builds() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_lib(
        tmp.path(),
        "a",
        "static-lib",
        "b = { path = \"../b\" }",
        "#pragma once\n#include \"b.h\"\ninline int a_value() { return b_value() + 1; }\n",
        "",
    );
    write_lib(
        tmp.path(),
        "b",
        "static-lib",
        "a = { path = \"../a\" }",
        "#pragma once\ninline int b_value() { return 6; }\n",
        "",
    );
    let app = tmp.path().join("app");
    write_rebuild_manifest(&app, "app", "\n[dependencies]\na = { path = \"../a\" }\n");
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"a.h\"\nint main() { std::printf(\"%d\\n\", a_value()); }\n",
    )
    .unwrap();
    assert_eq!(build_and_run(&app, "app", &["build"]), "7");
}

/// A library two shared libraries need with `-fPIC` and a static one
/// without, all in one build directory: the second shared library gets it
/// compiled with `-fPIC` again, not the static library's objects.
#[test]
fn test_e2e_path_dependency_rebuilt_after_another_configuration() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let leaf = "leaf = { path = \"../leaf\" }";
    write_lib(
        tmp.path(),
        "leaf",
        "static-lib",
        "",
        "int leaf_value();\n",
        "#include \"leaf.h\"\nint leaf_value() { return 1; }\n",
    );
    for (name, kind) in [
        ("a", "shared-lib"),
        ("b", "static-lib"),
        ("c", "shared-lib"),
    ] {
        write_lib(
            tmp.path(),
            name,
            kind,
            leaf,
            &format!("int {name}_value();\n"),
            &format!(
                "#include \"{name}.h\"\n#include \"leaf.h\"\n\
                 int {name}_value() {{ return leaf_value(); }}\n"
            ),
        );
    }
    let app = tmp.path().join("app");
    write_rebuild_manifest(
        &app,
        "app",
        "\n[dependencies]\na = { path = \"../a\" }\nb = { path = \"../b\" }\n\
         c = { path = \"../c\" }\n",
    );
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"a.h\"\n#include \"b.h\"\n#include \"c.h\"\n\
         int main() { std::printf(\"%d\\n\", a_value() + b_value() + c_value()); }\n",
    )
    .unwrap();
    let output = run_cmod_with_llvm(&app, &["build", "--no-cache"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(output.status.success(), "{}", text);
    let compiles = text
        .lines()
        .filter(|l| l.contains("Compiled") && l.contains("leaf.cpp"))
        .count();
    assert_eq!(compiles, 3, "{}", text);
}

/// Two copies of one project, built one after the other with one artifact
/// cache: the second's path dependency must not get the first's BMI, which
/// sends an importer to the first copy's source, deleted by then.
#[test]
fn test_e2e_cached_bmi_is_not_shared_between_copies() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let write_copy = |dir: &Path| {
        let manifest = |name: &str, kind: &str, deps: &str| {
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
                 [build]\ntype = \"{kind}\"\n\n{deps}[cache]\nlocal_path = {cache:?}\n"
            )
        };
        let dep = dir.join("dep");
        fs::create_dir_all(dep.join("src")).unwrap();
        fs::write(dep.join("cmod.toml"), manifest("dep", "static-lib", "")).unwrap();
        fs::write(
            dep.join("src/lib.cppm"),
            "export module local.dep;\nexport inline int f() { return 3; }\n",
        )
        .unwrap();
        let app = dir.join("app");
        fs::create_dir_all(app.join("src")).unwrap();
        fs::write(
            app.join("cmod.toml"),
            manifest(
                "app",
                "binary",
                "[dependencies]\ndep = { path = \"../dep\" }\n\n",
            ),
        )
        .unwrap();
        fs::write(
            app.join("src/main.cpp"),
            "import local.dep;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", f()); }\n",
        )
        .unwrap();
        app
    };
    let first = tmp.path().join("first");
    let app = write_copy(&first);
    assert_eq!(build_and_run(&app, "app", &["build"]), "3");
    fs::remove_dir_all(&first).unwrap();

    let app = write_copy(&tmp.path().join("second"));
    assert_eq!(build_and_run(&app, "app", &["build"]), "3");
}

// ─── Group 30: Incremental Dependencies and Links ───────────────────────────

/// A root binary with a path dependency whose module has a separate
/// implementation unit, so an implementation change reaches the root only
/// through the dependency's archive.
fn write_impl_dep_project(dir: &Path) -> std::path::PathBuf {
    write_rebuild_manifest(
        dir,
        "app",
        "\n[dependencies]\ndep = { path = \"libs/dep\" }\n",
    );
    let dep = dir.join("libs/dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [module]\nname = \"local.dep\"\nroot = \"src/lib.cppm\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("src/lib.cppm"),
        "export module local.dep;\n\nexport int f();\n",
    )
    .unwrap();
    let imp = dep.join("src/impl.cpp");
    fs::write(&imp, "module local.dep;\n\nint f() { return 1; }\n").unwrap();
    fs::write(
        dir.join("src/main.cpp"),
        "import local.dep;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", f()); }\n",
    )
    .unwrap();
    let output = run_cmod_with_llvm(dir, &["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    imp
}

/// A build with nothing changed compiles and links nothing, including the
/// dependency, whose objects used to be deleted before every build.
#[test]
fn test_e2e_noop_build_compiles_and_links_nothing() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_impl_dep_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "1");

    let output = run_cmod_with_llvm(tmp.path(), &["-v", "build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    for word in ["Compiled", "Cached", "Linked"] {
        assert!(!err.contains(word), "no-op build {}: {}", word, err);
    }
}

/// Only the dependency's archive changes; the root's objects do not. The
/// root binary must still be relinked.
#[test]
fn test_e2e_dependency_implementation_change_relinks_root() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let imp = write_impl_dep_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "1");

    rewrite(&imp, "module local.dep;\n\nint f() { return 2; }\n");
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "2");
}

/// Object names encode the source path, so a moved checkout leaves the old
/// location's objects in the dependency's obj/ directory. They must not be
/// linked in (duplicate symbols) or survive the build.
#[test]
fn test_e2e_moved_checkout_prunes_stale_objects() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let first = tmp.path().join("first");
    fs::create_dir_all(&first).unwrap();
    write_impl_dep_project(&first);
    assert_eq!(build_and_run(&first, "app", &["build"]), "1");

    let moved = tmp.path().join("moved");
    fs::rename(&first, &moved).unwrap();
    assert_eq!(build_and_run(&moved, "app", &["build"]), "1");

    let obj_dir = moved.join("libs/dep/build/debug/obj");
    for entry in fs::read_dir(&obj_dir).unwrap() {
        let entry = entry.unwrap();
        // Outputs are flat (#176): a subdirectory would hide stale objects.
        assert!(entry.file_type().unwrap().is_file(), "{:?}", entry.path());
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.contains("first"),
            "stale object from the old location survived: {}",
            name
        );
    }
}

// ─── Group 31: Dry Run and Explain ──────────────────────────────────────────

/// `build --dry-run` names what would rebuild and why, and builds nothing.
#[test]
fn test_e2e_dry_run_reports_without_building() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_header_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "hdr", &["build"]), "1 10");

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("0 of 4 build steps would run"),
        "{}",
        stdout(&output)
    );

    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 2\n");
    let state = tmp.path().join("build/debug/.cmod-build-state.json");
    let state_before = fs::read(&state).unwrap();
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("included header changed"), "{}", out);
    assert!(out.contains("4 of 4 build steps would run"), "{}", out);

    // Nothing was built or recorded.
    assert_eq!(fs::read(&state).unwrap(), state_before);
    let run = Command::new(tmp.path().join("build/debug/hdr"))
        .output()
        .unwrap();
    assert_eq!(stdout(&run).trim(), "1 10");
}

/// A dry run of a project never built writes nothing at all.
#[test]
fn test_e2e_dry_run_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    init_project_with_source(tmp.path(), "dry");
    let output = run_cmod(tmp.path(), &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("no previous build state"),
        "{}",
        stdout(&output)
    );
    assert!(!tmp.path().join("build").exists());
    assert!(!tmp.path().join("cmod.lock").exists());
}

/// `explain` reports the reason the build would act on, not a cache-key
/// guess.
#[test]
fn test_e2e_explain_reports_header_change() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_header_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "hdr", &["build"]), "1 10");

    let output = run_cmod_with_llvm(tmp.path(), &["explain", "local.hdr"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("UP TO DATE"),
        "{}",
        stdout(&output)
    );

    rewrite(&tmp.path().join("include/value.h"), "#define VALUE 2\n");
    let output = run_cmod_with_llvm(tmp.path(), &["explain", "local.hdr"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("NEEDS REBUILD"), "{}", out);
    assert!(out.contains("included header changed"), "{}", out);
}

/// A dry run never resolves: without `cmod.lock` it still examines path
/// dependencies (a locked-mode dry run used to fail here), and it does not
/// write a lockfile.
#[test]
fn test_e2e_dry_run_without_lockfile_examines_path_deps() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let imp = write_impl_dep_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "1");
    fs::remove_file(tmp.path().join("cmod.lock")).unwrap();

    rewrite(&imp, "module local.dep;\n\nint f() { return 2; }\n");
    let output = run_cmod_with_llvm(tmp.path(), &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("impl.cpp): source file changed"), "{}", out);
    assert!(
        out.contains("link build/debug/app: link inputs changed"),
        "{}",
        out
    );
    assert!(!tmp.path().join("cmod.lock").exists());

    let output = run_cmod_with_llvm(tmp.path(), &["explain", "main"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// With a lockfile, a dry run of an up-to-date project with a path
/// dependency reports nothing to do. It used to report the dependency as
/// "not checked out at the locked commit", as if it were a git dependency.
#[test]
fn test_e2e_dry_run_with_lockfile_skips_path_deps() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_impl_dep_project(tmp.path());
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "1");

    let output = run_cmod_with_llvm(tmp.path(), &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(!out.contains("not checked out"), "{}", out);
    assert!(out.contains("\n0 of "), "{}", out);
}

/// A workspace member that depends on several members is not relinked by a
/// no-op build. The members' objects were passed to the link in hash-set
/// order, which differs between runs, so the link key changed every time.
#[test]
fn test_e2e_workspace_noop_build_links_nothing() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_three_member_workspace(root);

    let output = run_cmod_with_llvm(root, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // Three members give six possible orders: one rebuild can match by luck.
    for _ in 0..3 {
        let output = run_cmod_with_llvm(root, &["-v", "build"]);
        assert!(output.status.success(), "{}", stderr(&output));
        let err = stderr(&output);
        assert!(
            !err.contains("Linked"),
            "no-op workspace build relinked: {}",
            err
        );
    }
    let run = Command::new(root.join("build/debug/app/app"))
        .status()
        .expect("failed to run built binary");
    assert!(run.success());
}

/// Whether `clang-scan-deps` runs, with the PATH `run_cmod_with_llvm` uses.
fn has_clang_scan_deps() -> bool {
    let path = format!(
        "/opt/homebrew/opt/llvm/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let scanner = std::env::var_os("SCAN_DEPS").unwrap_or_else(|| "clang-scan-deps".into());
    Command::new(scanner)
        .arg("--version")
        .env("PATH", path)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Imports come from the preprocessed source: an `import` inside `#if 0`
/// is not one. The source-text extractor saw it, and with it a cycle
/// between `local.a` and `local.b`. Every clang-scan-deps run used to fail
/// (the compiler was missing from its command line), so it was never used.
/// Results are kept until the source changes.
#[test]
fn test_e2e_scan_follows_the_preprocessor_and_is_cached() {
    if !has_llvm_clang() || !has_clang_scan_deps() {
        eprintln!("Skipping: LLVM Clang or clang-scan-deps not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "scan", "");
    let src = tmp.path().join("src");
    fs::write(
        src.join("a.cppm"),
        "export module local.a;\n#if 0\nimport local.b;\n#endif\nexport int a() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("b.cppm"),
        "export module local.b;\nimport local.a;\nexport int b() { return a() + 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("main.cpp"),
        "import local.b;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", b()); }\n",
    )
    .unwrap();

    // Scan through a wrapper that fails once `scan-off` exists. The second
    // build can only succeed from cached results: falling back to the
    // source text would see the `#if 0` cycle.
    let build = |scanner: &Path| {
        let path = format!(
            "/opt/homebrew/opt/llvm/bin:{}",
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(["-v", "build"])
            .current_dir(tmp.path())
            .env("PATH", path)
            .env("SCAN_DEPS", scanner)
            .output()
            .expect("failed to run cmod")
    };
    let scanner = tmp.path().join("scan-wrapper.sh");
    let real = std::env::var_os("SCAN_DEPS").unwrap_or_else(|| "clang-scan-deps".into());
    fs::write(
        &scanner,
        format!(
            "#!/bin/sh\n[ -e {off:?} ] && [ \"$1\" != --version ] && exit 97\nexec {real:?} \"$@\"\n",
            off = tmp.path().join("scan-off"),
            real = real,
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&scanner, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(not(unix))]
    let scanner = std::path::PathBuf::from(&real);

    let output = build(&scanner);
    assert!(output.status.success(), "{}", stderr(&output));
    if cfg!(unix) {
        fs::write(tmp.path().join("scan-off"), "").unwrap();
        let output = build(&scanner);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let run = Command::new(tmp.path().join("build/debug/scan"))
        .output()
        .expect("failed to run built binary");
    assert_eq!(stdout(&run).trim(), "2");

    let state: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("build/debug/.cmod-scan-state.json")).unwrap(),
    )
    .unwrap();
    let records = state["outputs"].as_object().unwrap();
    assert_eq!(records.len(), 3, "{:#}", state);
    let main = records
        .iter()
        .find(|(path, _)| path.ends_with("main.cpp"))
        .map(|(_, record)| record)
        .unwrap();
    assert_eq!(main["data"], serde_json::json!(["local.b"]), "{:#}", state);
}

/// An interface not named `.cppm` is compiled with `-x c++-module`, and
/// scanned the same way. Scanned as plain C++, its scan failed on every
/// build and was never cached.
#[test]
fn test_e2e_scan_handles_ixx_interfaces() {
    if !has_llvm_clang() || !has_clang_scan_deps() {
        eprintln!("Skipping: LLVM Clang or clang-scan-deps not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "ixx", "");
    fs::write(
        tmp.path().join("src/lib.ixx"),
        "export module local.ixx;\nexport int v() { return 7; }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/main.cpp"),
        "import local.ixx;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", v()); }\n",
    )
    .unwrap();
    assert_eq!(build_and_run(tmp.path(), "ixx", &["build"]), "7");

    let state: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("build/debug/.cmod-scan-state.json")).unwrap(),
    )
    .unwrap();
    let records = state["outputs"].as_object().unwrap();
    assert!(
        records.keys().any(|path| path.ends_with("lib.ixx")),
        "{:#}",
        state
    );
}

/// A g++ that writes P1689 (`-fdeps-*`, GCC 14+): `g++-14`, or `g++`.
#[cfg(target_os = "linux")]
fn gcc_with_scanner() -> Option<&'static str> {
    ["g++-14", "g++"].into_iter().find(|gxx| {
        Command::new(gxx)
            .arg("-dumpversion")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| stdout(&o).trim().split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 14)
    })
}

/// A fresh GCC build records every unit's headers, so the next build has
/// nothing to do. g++ lists the module mapper cmod writes just before each
/// compile, whose mtime often fell in the compile's first millisecond:
/// headers went unrecorded, and every unit compiled twice.
#[cfg(target_os = "linux")]
#[test]
fn test_e2e_gcc_first_build_is_complete() {
    let Some(gxx) = gcc_with_scanner() else {
        eprintln!("Skipping: no g++ 14+ found");
        return;
    };
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "gfirst", "");
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest.replace("compiler = \"clang\"", "compiler = \"gcc\""),
    )
    .unwrap();
    let src = tmp.path().join("src");
    for i in 0..4 {
        fs::write(
            src.join(format!("m{i}.cppm")),
            format!("export module local.m{i};\nexport int f{i}() {{ return {i}; }}\n"),
        )
        .unwrap();
    }
    fs::write(
        src.join("main.cpp"),
        "import local.m0;\nimport local.m1;\nimport local.m2;\nimport local.m3;\n\
         int main() { return f0() + f1() + f2() + f3() == 6 ? 0 : 1; }\n",
    )
    .unwrap();
    let cmod = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .current_dir(tmp.path())
            .env("CXX", gxx)
            .output()
            .expect("failed to run cmod")
    };

    let output = cmod(&["build", "--no-cache"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = cmod(&["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let report = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        report.contains("0 of 6 build steps would run"),
        "{}",
        report
    );
}

/// A shared library is compiled as position-independent code, and so are
/// the dependencies linked into it. g++ compiles PIE objects by default,
/// which cannot go into a shared object: every shared library with an
/// object referring to external data failed to link.
#[cfg(target_os = "linux")]
#[test]
fn test_e2e_gcc_shared_lib_with_a_dependency_links() {
    let Some(gxx) = gcc_with_scanner() else {
        eprintln!("Skipping: no g++ 14+ found");
        return;
    };
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "shared",
        "\n[dependencies]\ndep = { path = \"libs/dep\" }\n",
    );
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest
            .replace("compiler = \"clang\"", "compiler = \"gcc\"")
            .replace("type = \"binary\"", "type = \"shared-lib\""),
    )
    .unwrap();
    let dep = tmp.path().join("libs/dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [module]\nname = \"local.dep\"\nroot = \"src/lib.cppm\"\n\n\
         [toolchain]\ncompiler = \"gcc\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    // Both refer to `stdout`, data defined outside the library.
    fs::write(
        dep.join("src/lib.cppm"),
        "module;\n#include <cstdio>\nexport module local.dep;\n\
         export void say(const char* s) { std::fputs(s, stdout); }\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("src/lib.cppm"),
        "module;\n#include <cstdio>\nexport module local.shared;\nimport local.dep;\n\
         export void hello() { say(\"hello\\n\"); std::fflush(stdout); }\n",
    )
    .unwrap();
    let cmod = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .current_dir(tmp.path())
            .env("CXX", gxx)
            .output()
            .expect("failed to run cmod")
    };
    let output = cmod(&["resolve"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = cmod(&["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(tmp.path().join("build/debug/libshared.so").exists());
}

/// GCC packages are scanned by g++ itself: the `#if 0` import is not one,
/// and results are kept until the source changes, as with clang-scan-deps.
/// Linux only: CI covers the GCC backend there.
#[cfg(target_os = "linux")]
#[test]
fn test_e2e_gcc_scan_follows_the_preprocessor_and_is_cached() {
    let Some(gxx) = gcc_with_scanner() else {
        eprintln!("Skipping: no g++ 14+ found");
        return;
    };
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "gscan", "");
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest.replace("compiler = \"clang\"", "compiler = \"gcc\""),
    )
    .unwrap();
    let src = tmp.path().join("src");
    fs::write(src.join("config.h"), "#define USE_B 0\n").unwrap();
    fs::write(
        src.join("a.cppm"),
        "module;\n#include \"config.h\"\nexport module local.a;\n\
         #if USE_B\nimport local.b;\n#endif\nexport int a() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("b.cppm"),
        "export module local.b;\nimport local.a;\nexport int b() { return a() + 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("main.cpp"),
        "import local.b;\nint main() { return b() == 2 ? 0 : 1; }\n",
    )
    .unwrap();

    // Compile through a wrapper whose scans fail once `scan-off` exists:
    // the second build can only succeed from cached results.
    let wrapper = tmp.path().join("gxx-wrapper.sh");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ -e {off:?} ]; then\n  for arg; do\n    \
             case \"$arg\" in -fdeps-format=*) exit 97;; esac\n  done\nfi\n\
             exec {gxx} \"$@\"\n",
            off = tmp.path().join("scan-off"),
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(["-v", "build"])
            .current_dir(tmp.path())
            .env("CXX", &wrapper)
            .output()
            .expect("failed to run cmod")
    };

    let output = build();
    assert!(output.status.success(), "{}", stderr(&output));
    fs::write(tmp.path().join("scan-off"), "").unwrap();
    let output = build();
    assert!(output.status.success(), "{}", stderr(&output));
    let run = Command::new(tmp.path().join("build/debug/gscan"))
        .status()
        .expect("failed to run built binary");
    assert!(run.success());

    // The header the scan read decides the imports: turning the import on
    // scans again (and finds the cycle).
    fs::remove_file(tmp.path().join("scan-off")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(src.join("config.h"), "#define USE_B 1\n").unwrap();
    let output = build();
    assert!(!output.status.success());
    assert!(stderr(&output).contains("circular"), "{}", stderr(&output));
}

/// Every entry of `compile_commands.json` compiles, after a build, for a
/// package with a partition and a path dependency. Entries lacked the
/// partition's BMI (`:part` imports were not resolved) and every path
/// dependency's, so clangd reported "module not found" on code that built.
#[test]
fn test_e2e_compile_commands_entries_compile() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_impl_dep_project(tmp.path());
    let src = tmp.path().join("src");
    fs::write(
        src.join("lib.cppm"),
        "export module local.app;\nexport import :part;\nexport int app() { return part() + 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("part.cppm"),
        "export module local.app:part;\nexport int part() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        src.join("main.cpp"),
        "import local.app;\nimport local.dep;\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", app() + f()); }\n",
    )
    .unwrap();
    assert_eq!(build_and_run(tmp.path(), "app", &["build"]), "3");

    let output = run_cmod_with_llvm(tmp.path(), &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let db: Vec<serde_json::Value> = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(db.len(), 3, "{:#?}", db);
    assert_entries_compile(&db, &tmp.path().join("entry.o"));
}

/// A workspace of library members `a`, `b` and `c`, and a binary member
/// `app` that imports all three and returns 0 when they add up to 3.
fn write_three_member_workspace(root: &Path) {
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
         [workspace]\nmembers = [\"a\", \"b\", \"c\", \"app\"]\n",
    )
    .unwrap();
    let member = |name: &str, build_type: &str, deps: &str| {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("cmod.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2023\"\n\n\
                 [module]\nname = \"local.{name}\"\nroot = \"src/lib.cppm\"\n\n\
                 [dependencies]\n{deps}\n\
                 [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
                 [build]\ntype = \"{build_type}\"\n"
            ),
        )
        .unwrap();
        dir
    };
    for name in ["a", "b", "c"] {
        let dir = member(name, "static-lib", "");
        fs::write(
            dir.join("src/lib.cppm"),
            format!("export module local.{name};\n\nexport int {name}() {{ return 1; }}\n"),
        )
        .unwrap();
    }
    let app = member(
        "app",
        "binary",
        "a = { path = \"../a\" }\nb = { path = \"../b\" }\nc = { path = \"../c\" }\n",
    );
    fs::write(
        app.join("src/lib.cppm"),
        "export module local.app;\nimport local.a;\nimport local.b;\nimport local.c;\n\n\
         export int total() { return a() + b() + c(); }\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "import local.app;\n\nint main() { return total() == 3 ? 0 : 1; }\n",
    )
    .unwrap();
}

/// Run every entry of a `compile_commands.json`, writing to `out`, and
/// fail with the compiler's error if one does not compile.
fn assert_entries_compile(db: &[serde_json::Value], out: &Path) {
    for entry in db {
        let mut args: Vec<String> = entry["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let o = args.iter().position(|a| a == "-o").unwrap();
        args[o + 1] = out.display().to_string();
        let path = format!(
            "/opt/homebrew/opt/llvm/bin:{}",
            std::env::var("PATH").unwrap_or_default()
        );
        let run = Command::new(&args[0])
            .args(&args[1..])
            .current_dir(entry["directory"].as_str().unwrap())
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}: {}",
            entry["file"],
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// A workspace root gets one database with every member's entries, each
/// compiling with the upstream members' BMIs. It used to warn "no source
/// files" and write nothing.
#[test]
fn test_e2e_workspace_compile_commands() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_three_member_workspace(tmp.path());

    // Before any build, members already get the upstream members' BMIs,
    // at the paths the build will write them to.
    let output = run_cmod_with_llvm(tmp.path(), &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let db = fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap();
    for module in ["local.a", "local.b", "local.c"] {
        assert!(db.contains(&format!("-fmodule-file={module}=")), "{}", db);
    }

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = run_cmod_with_llvm(tmp.path(), &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let db: Vec<serde_json::Value> = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("compile_commands.json")).unwrap(),
    )
    .unwrap();
    let mut files: Vec<String> = db
        .iter()
        .map(|e| {
            let file = Path::new(e["file"].as_str().unwrap());
            let member = file.parent().unwrap().parent().unwrap();
            format!(
                "{}/{}",
                member.file_name().unwrap().to_string_lossy(),
                file.file_name().unwrap().to_string_lossy()
            )
        })
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "a/lib.cppm",
            "app/lib.cppm",
            "app/main.cpp",
            "b/lib.cppm",
            "c/lib.cppm"
        ]
    );
    assert_entries_compile(&db, &tmp.path().join("entry.o"));
}

// ─── Group 32: Generated Headers (ADR 0003) ─────────────────────────────────

/// Copy `src` into `dst`, recursively.
fn copy_tree(src: &Path, dst: &Path) {
    for entry in walkdir::WalkDir::new(src) {
        let entry = entry.unwrap();
        let to = dst.join(entry.path().strip_prefix(src).unwrap());
        if entry.file_type().is_dir() {
            fs::create_dir_all(&to).unwrap();
        } else {
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

/// A copy of the LLVM fixture `name` (tests/fixtures/llvm) in a temporary
/// directory, with its own cache, so nothing is built inside the repository
/// and cache hits come only from this test's builds.
fn llvm_fixture(name: &str) -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join(name);
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/llvm")
            .join(name),
        &dir,
    );
    let cache = tmp.path().join("cache");
    let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        format!("{manifest}\n[cache]\nlocal_path = {cache:?}\n"),
    )
    .unwrap();
    (tmp, dir)
}

/// `llvm-nm` from the LLVM the tests build with (Homebrew's, else the one on
/// PATH), or `None`.
fn llvm_nm() -> Option<std::path::PathBuf> {
    let homebrew = Path::new("/opt/homebrew/opt/llvm/bin/llvm-nm");
    let nm = if homebrew.exists() {
        homebrew.to_path_buf()
    } else {
        std::path::PathBuf::from("llvm-nm")
    };
    Command::new(&nm)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
        .then_some(nm)
}

/// The symbols an archive defines, demangled.
fn defined_symbols(nm: &Path, archive: &Path) -> String {
    let output = Command::new(nm)
        .args(["-C", "--defined-only"])
        .arg(archive)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    stdout(&output)
}

/// Acceptance 1: `abi-breaking.h` is generated per profile, so the debug
/// archive defines `EnableABIBreakingChecks` and the release archive
/// `DisableABIBreakingChecks`.
#[test]
fn test_e2e_llvm_abibreak_follows_the_profile() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let Some(nm) = llvm_nm() else {
        eprintln!("Skipping: llvm-nm not found");
        return;
    };
    let (_tmp, dir) = llvm_fixture("llvm-abibreak");

    for (args, profile, defined, absent) in [
        (
            &["build"][..],
            "debug",
            "llvm::EnableABIBreakingChecks",
            "DisableABIBreakingChecks",
        ),
        (
            &["build", "--release"][..],
            "release",
            "llvm::DisableABIBreakingChecks",
            "EnableABIBreakingChecks",
        ),
    ] {
        let output = run_cmod_with_llvm(&dir, args);
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
        let header = dir
            .join("build")
            .join(profile)
            .join("gen/include/llvm/Config/abi-breaking.h");
        let expected = if profile == "debug" { 1 } else { 0 };
        let text = fs::read_to_string(&header).unwrap();
        assert!(
            text.contains(&format!(
                "#define LLVM_ENABLE_ABI_BREAKING_CHECKS {expected}\n"
            )),
            "{text}"
        );
        let symbols = defined_symbols(
            &nm,
            &dir.join("build").join(profile).join("libllvm-abibreak.a"),
        );
        eprintln!("{profile}: {}", symbols.trim());
        assert!(
            symbols.lines().any(|l| l.ends_with(defined)),
            "{profile}: {symbols}"
        );
        assert!(!symbols.contains(absent), "{profile}: {symbols}");
    }
}

/// Acceptance 2: one manifest builds BLAKE3 on the host, with
/// `llvm-config.h` generated from per-target configure blocks.
#[test]
fn test_e2e_llvm_blake3_builds_with_generated_llvm_config() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let (_tmp, dir) = llvm_fixture("llvm-blake3");
    let output = run_cmod_with_llvm(&dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // The intrinsics files are excluded on every target.
    let err = stderr(&output);
    assert!(!err.contains("blake3_avx2.c"), "{err}");
    assert!(err.contains("4 modules (4 compiled)"), "{err}");

    let header =
        fs::read_to_string(dir.join("build/debug/gen/include/llvm/Config/llvm-config.h")).unwrap();
    let arch = match std::env::consts::ARCH {
        "aarch64" => "AArch64",
        "x86_64" => "X86",
        other => panic!("the llvm-blake3 fixture has no configure block for {other}"),
    };
    for line in [
        format!("#define LLVM_NATIVE_ARCH {arch}"),
        "#define LLVM_ON_UNIX 1".to_string(),
    ] {
        assert!(header.lines().any(|l| l == line), "{line}:\n{header}");
    }
    eprintln!(
        "{}",
        header
            .lines()
            .filter(|l| l.contains("LLVM_NATIVE_ARCH ") || l.contains("LLVM_ON_UNIX"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    // Building again changes nothing: the header keeps its content and
    // mtime, and no unit is compiled.
    let output = run_cmod_with_llvm(&dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        !err.contains("Compiled") && !err.contains("Generated"),
        "{err}"
    );
}

/// The manifest of a static library whose sources include two generated
/// headers, `gen/a.h` (from `A_VALUE`) and `gen/b.h` (from `B_VALUE`).
fn write_generated_project(dir: &Path, a: i32, b: i32, unused: i32) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("config")).unwrap();
    let cache = dir.join(".test-cache");
    fs::write(
        dir.join("cmod.toml"),
        format!(
            "[package]\nname = \"gen\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"static-lib\"\n\n\
             [configure]\nA_VALUE = {a}\nB_VALUE = {b}\nUNUSED = {unused}\n\n\
             [[generate]]\ntemplate = \"config/a.h.in\"\noutput = \"gen/a.h\"\n\n\
             [[generate]]\ntemplate = \"config/b.h.in\"\noutput = \"gen/b.h\"\n\n\
             [cache]\nlocal_path = {cache:?}\n"
        ),
    )
    .unwrap();
}

/// Templates for [`write_generated_project`], one unit including each
/// header, and one including neither.
fn write_generated_sources(dir: &Path) {
    fs::write(dir.join("config/a.h.in"), "#define A_VALUE @A_VALUE@\n").unwrap();
    fs::write(dir.join("config/b.h.in"), "#define B_VALUE ${B_VALUE}\n").unwrap();
    fs::write(
        dir.join("src/uses_a.cpp"),
        "#include \"gen/a.h\"\nint a_value() { return A_VALUE; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/uses_b.cpp"),
        "#include \"gen/b.h\"\nint b_value() { return B_VALUE; }\n",
    )
    .unwrap();
    fs::write(dir.join("src/plain.cpp"), "int plain() { return 0; }\n").unwrap();
}

/// The file names of the units a build's output says it compiled, sorted.
fn compiled_units(output: &std::process::Output) -> Vec<String> {
    let mut units: Vec<String> = stderr(output)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Compiled "))
        .map(|path| {
            Path::new(path.trim())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    units.sort();
    units
}

/// Acceptance 3: changing a [configure] value rebuilds exactly the units
/// that include a header whose content changed; changing a value no
/// template uses, or nothing, rebuilds nothing. A dry run says which header
/// would change and why, and writes nothing.
#[test]
fn test_e2e_configure_change_rebuilds_only_includers() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    write_generated_project(dir, 1, 2, 0);
    write_generated_sources(dir);
    let a_h = dir.join("build/debug/gen/include/gen/a.h");
    let b_h = dir.join("build/debug/gen/include/gen/b.h");

    let output = run_cmod_with_llvm(dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        compiled_units(&output),
        ["plain.cpp", "uses_a.cpp", "uses_b.cpp"]
    );
    assert_eq!(fs::read_to_string(&a_h).unwrap(), "#define A_VALUE 1\n");

    // Changing nothing rebuilds nothing.
    let output = run_cmod_with_llvm(dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(compiled_units(&output).is_empty(), "{}", stderr(&output));

    // A dry run names the header, the reason and the unit, and writes
    // nothing.
    write_generated_project(dir, 5, 2, 0);
    let output = run_cmod_with_llvm(dir, &["build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(
        out.contains(
            "generate    header build/debug/gen/include/gen/a.h (gen): \
             configure value changed: A_VALUE"
        ),
        "{out}"
    );
    assert!(
        out.contains("up-to-date  header build/debug/gen/include/gen/b.h (gen)"),
        "{out}"
    );
    assert!(
        out.contains("1 of 2 generated headers would be written"),
        "{out}"
    );
    let rebuilt: Vec<&str> = out.lines().filter(|l| l.starts_with("rebuild ")).collect();
    assert!(
        rebuilt
            .iter()
            .any(|l| l.contains("uses_a.cpp") && l.contains("includes") && l.contains("gen/a.h")),
        "{out}"
    );
    assert!(
        !rebuilt
            .iter()
            .any(|l| l.contains("uses_b.cpp") || l.contains("plain.cpp")),
        "{out}"
    );
    assert_eq!(fs::read_to_string(&a_h).unwrap(), "#define A_VALUE 1\n");

    // The build rewrites only a.h, and compiles only its includer.
    let b_mtime = fs::metadata(&b_h).unwrap().modified().unwrap();
    let output = run_cmod_with_llvm(dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        compiled_units(&output),
        ["uses_a.cpp"],
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_to_string(&a_h).unwrap(), "#define A_VALUE 5\n");
    assert_eq!(fs::metadata(&b_h).unwrap().modified().unwrap(), b_mtime);

    // A value no template uses rewrites no header and compiles nothing.
    let a_mtime = fs::metadata(&a_h).unwrap().modified().unwrap();
    write_generated_project(dir, 5, 2, 7);
    let output = run_cmod_with_llvm(dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(compiled_units(&output).is_empty(), "{}", stderr(&output));
    assert_eq!(fs::metadata(&a_h).unwrap().modified().unwrap(), a_mtime);
    assert_eq!(fs::metadata(&b_h).unwrap().modified().unwrap(), b_mtime);

    // Nor does building again after a header was regenerated.
    let output = run_cmod_with_llvm(dir, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(compiled_units(&output).is_empty(), "{}", stderr(&output));
}

/// A missing variable fails the build before anything is compiled, naming
/// the package, the template and every missing name.
#[test]
fn test_e2e_generate_missing_variables_fail_the_build() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("cmod.toml"),
        "[package]\nname = \"gen\"\nversion = \"0.1.0\"\n\n\
         [[generate]]\ntemplate = \"cfg.h.in\"\noutput = \"cfg.h\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("cfg.h.in"),
        "#cmakedefine HAVE_X\n#define V @VERSION@\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.cpp"), "#include \"cfg.h\"\n").unwrap();
    let output = run_cmod(dir, &["build"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("gen: [[generate]] failed"), "{err}");
    assert!(err.contains("cfg.h.in"), "{err}");
    assert!(
        err.contains("template uses undefined variables: HAVE_X, VERSION"),
        "{err}"
    );
    assert!(!dir.join("build/debug/gen/include/cfg.h").exists());
}

/// A dependency's generated include directory reaches its consumers, before
/// its include directories, even when the dependency has no sources (a
/// header-only path dependency), and `compile_commands.json` has it.
#[test]
fn test_e2e_path_dependency_exports_generated_headers() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let dep = tmp.path().join("cfgdep");
    fs::create_dir_all(dep.join("include/cfgdep")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"cfgdep\"\nversion = \"0.1.0\"\n\n\
         [build]\ntype = \"static-lib\"\n\n\
         [configure]\nANSWER = 41\n\n\
         [target.'cfg(profile = \"debug\")'.configure]\nANSWER = 42\n\n\
         [[generate]]\ntemplate = \"include/cfgdep/config.h.in\"\n\
         output = \"cfgdep/config.h\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("include/cfgdep/config.h.in"),
        "#define CFGDEP_ANSWER @ANSWER@\n",
    )
    .unwrap();
    // A stale checked-in copy under include/: the generated one comes first.
    fs::write(
        dep.join("include/cfgdep/config.h"),
        "#error the generated header must shadow this one\n",
    )
    .unwrap();

    let app = tmp.path().join("app");
    write_rebuild_manifest(&app, "app", "");
    let manifest = fs::read_to_string(app.join("cmod.toml")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!("{manifest}\n[dependencies]\ncfgdep = {{ path = \"../cfgdep\" }}\n"),
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"cfgdep/config.h\"\n\
         int main() { std::printf(\"%d\\n\", CFGDEP_ANSWER); }\n",
    )
    .unwrap();

    // On a fresh tree, the compile database's dependency headers are on
    // disk before any build: compile-commands generates them.
    let output = run_cmod_with_llvm(&app, &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(dep.join("build/debug/gen/include/cfgdep/config.h")).unwrap(),
        "#define CFGDEP_ANSWER 42\n"
    );

    assert_eq!(build_and_run(&app, "app", &["build"]), "42");
    assert!(dep
        .join("build/debug/gen/include/cfgdep/config.h")
        .is_file());

    let output = run_cmod_with_llvm(&app, &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let db: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(app.join("compile_commands.json")).unwrap())
            .unwrap();
    let args: Vec<&str> = db[0]["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let position = |suffix: &str| {
        args.iter()
            .position(|a| a.starts_with("-I") && a.ends_with(suffix))
            .unwrap_or_else(|| panic!("no -I...{suffix} in {args:?}"))
    };
    assert!(
        position("cfgdep/build/debug/gen/include") < position("cfgdep/include"),
        "{args:?}"
    );
    assert_entries_compile(&db, &tmp.path().join("entry.o"));
}

/// A workspace member's generated headers are on its own include path and
/// on that of the members depending on it.
#[test]
fn test_e2e_workspace_member_generated_headers() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("cmod.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\n\n\
         [workspace]\nmembers = [\"lib\", \"app\"]\n",
    )
    .unwrap();
    let lib = root.join("lib");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        "[package]\nname = \"lib\"\nversion = \"0.1.0\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n\n\
         [configure]\nVALUE = 7\n\n\
         [[generate]]\ntemplate = \"lib_config.h.in\"\noutput = \"lib/config.h\"\n",
    )
    .unwrap();
    fs::write(lib.join("lib_config.h.in"), "#define LIB_VALUE @VALUE@\n").unwrap();
    fs::write(
        lib.join("src/lib.cpp"),
        "#include \"lib/config.h\"\nstatic_assert(LIB_VALUE == 7, \"stale header\");\n\
         int lib_value() { return LIB_VALUE; }\n",
    )
    .unwrap();
    // A stale copy in the workspace root's include/, which is on every
    // member's path: the generated headers come before it.
    fs::create_dir_all(root.join("include/lib")).unwrap();
    fs::write(root.join("include/lib/config.h"), "#define LIB_VALUE 999\n").unwrap();
    let app = root.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nlib = { path = \"../lib\" }\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"binary\"\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "#include \"lib/config.h\"\nstatic_assert(LIB_VALUE == 7, \"stale header in app\");\n\
         int lib_value();\n\
         int main() { return lib_value() == LIB_VALUE ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(root, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(lib.join("build/debug/gen/include/lib/config.h")).unwrap(),
        "#define LIB_VALUE 7\n"
    );

    // The compile database describes the same order.
    let output = run_cmod_with_llvm(root, &["compile-commands"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let db: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(root.join("compile_commands.json")).unwrap())
            .unwrap();
    assert_eq!(db.len(), 2, "{db:?}");
    for entry in &db {
        let args: Vec<&str> = entry["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let gen = args
            .iter()
            .position(|a| a.starts_with("-I") && a.ends_with("lib/build/debug/gen/include"))
            .unwrap_or_else(|| panic!("no generated include dir in {args:?}"));
        let stale = args
            .iter()
            // The root's include/: the only checked-in include directory
            .position(|a| a.starts_with("-I") && a.ends_with("/include") && !a.contains("/build/"))
            .unwrap_or_else(|| panic!("no root include dir in {args:?}"));
        assert!(gen < stale, "{args:?}");
    }
}

// ─── Group 33: Assembly Sources (ADR 0005) ──────────────────────────────────

/// The `llvm-blake3-asm` fixture (tests/fixtures/llvm) in a temporary
/// directory, each package with its own cache there: the library's
/// directory and its driver's.
fn blake3_asm_fixture() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let lib = tmp.path().join("llvm-blake3-asm");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/llvm/llvm-blake3-asm"),
        &lib,
    );
    let driver = lib.join("driver");
    for (dir, cache) in [(&lib, "lib-cache"), (&driver, "driver-cache")] {
        let manifest = fs::read_to_string(dir.join("cmod.toml")).unwrap();
        fs::write(
            dir.join("cmod.toml"),
            format!(
                "{manifest}\n[cache]\nlocal_path = '{}'\n",
                tmp.path().join(cache).display()
            ),
        )
        .unwrap();
    }
    (tmp, lib, driver)
}

/// The fixture driver's `hash` lines, as every build must print them.
fn expected_blake3_hashes() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/llvm/llvm-blake3-asm/driver/expected-hashes.txt"),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

/// The lines of `out` that start with `prefix`, each with its newline.
fn lines_starting(out: &str, prefix: &str) -> String {
    out.lines()
        .filter(|l| l.starts_with(prefix))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// A target this host can build x86-64 code for and run it: the triple,
/// and the command that runs a binary built for it (Rosetta 2 on Apple
/// Silicon). `None` elsewhere.
fn x86_64_runner() -> Option<(&'static str, Vec<&'static str>)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(("x86_64-unknown-linux-gnu", vec![])),
        ("macos", "x86_64") => Some(("x86_64-apple-darwin", vec![])),
        ("macos", "aarch64") => Command::new("arch")
            .args(["-x86_64", "/usr/bin/true"])
            .status()
            .is_ok_and(|s| s.success())
            .then(|| ("x86_64-apple-darwin", vec!["arch", "-x86_64"])),
        _ => None,
    }
}

/// Run `binary` with `prefix` (see [`x86_64_runner`]) and return its
/// stdout; it must succeed.
fn run_binary(prefix: &[&str], binary: &Path) -> String {
    let mut command = match prefix.split_first() {
        Some((program, args)) => {
            let mut command = Command::new(program);
            command.args(args).arg(binary);
            command
        }
        None => Command::new(binary),
    };
    let output = command.output().expect("failed to run the binary");
    assert!(
        output.status.success(),
        "{}: {}{}",
        binary.display(),
        stdout(&output),
        stderr(&output)
    );
    stdout(&output)
}

/// The defined global symbols `nm` lists for `archive`, without Mach-O's
/// leading underscore.
fn global_symbols(nm: &Path, archive: &Path) -> Vec<String> {
    let output = Command::new(nm)
        .args(["--defined-only", "--extern-only"])
        .arg(archive)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let (_, kind, name) = (parts.next()?, parts.next()?, parts.next()?);
            (kind == "T").then(|| name.trim_start_matches('_').to_string())
        })
        .collect()
}

/// The assembly functions of LLVM's BLAKE3 (ADR 0005, acceptance 1).
const BLAKE3_ASM_SYMBOLS: [&str; 10] = [
    "llvm_blake3_hash_many_sse2",
    "llvm_blake3_hash_many_sse41",
    "llvm_blake3_hash_many_avx2",
    "llvm_blake3_hash_many_avx512",
    "llvm_blake3_compress_in_place_sse2",
    "llvm_blake3_compress_in_place_sse41",
    "llvm_blake3_compress_in_place_avx512",
    "llvm_blake3_compress_xof_sse2",
    "llvm_blake3_compress_xof_sse41",
    "llvm_blake3_compress_xof_avx512",
];

/// Acceptance 1 and 3: the driver prints the same hashes natively (no
/// assembly on arm64; the `_unix.S` files on x86-64 Linux), and built for
/// x86-64, where the four `_unix.S` files are assembled, their functions
/// are defined in the archive, and each one the CPU runs (under Rosetta 2
/// on Apple Silicon: SSE2 and SSE4.1) matches the portable code.
#[test]
fn test_e2e_blake3_asm_hashes_match_with_and_without_assembly() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let (_tmp, lib, driver) = blake3_asm_fixture();
    let expected = expected_blake3_hashes();

    let output = run_cmod_with_llvm(&driver, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let native = run_binary(&[], &driver.join("build/debug/b3sum"));
    eprintln!("native:\n{native}");
    assert_eq!(lines_starting(&native, "hash "), expected);
    let x86_host = std::env::consts::ARCH == "x86_64";
    assert_eq!(native.contains("isa sse2: ran, matches portable"), x86_host);

    let Some((triple, prefix)) = x86_64_runner() else {
        eprintln!("Skipping the x86-64 build: this host cannot run x86-64 code");
        return;
    };
    let output = run_cmod_with_llvm(&driver, &["--target", triple, "-v", "build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    for isa in ["sse2", "sse41", "avx2", "avx512"] {
        let file = format!("blake3_{isa}_x86-64_unix.S");
        assert!(
            err.lines()
                .any(|l| l.contains("Assembled") && l.ends_with(&file)),
            "{isa}: {err}"
        );
    }
    assert!(
        !err.contains("windows_gnu") && !err.contains("windows_msvc"),
        "{err}"
    );
    if let Some(nm) = llvm_nm() {
        let symbols = global_symbols(&nm, &lib.join("build/debug/libllvm-blake3.a"));
        for symbol in BLAKE3_ASM_SYMBOLS {
            assert!(symbols.iter().any(|s| s == symbol), "{symbol}: {symbols:?}");
        }
    }
    let x86 = run_binary(&prefix, &driver.join("build/debug/b3sum"));
    eprintln!("{triple}:\n{x86}");
    assert_eq!(lines_starting(&x86, "hash "), expected);
    assert!(x86.contains("isa sse2: ran, matches portable"), "{x86}");
    assert!(x86.contains("isa sse41: ran, matches portable"), "{x86}");
    assert!(!x86.contains("MISMATCH"), "{x86}");
}

/// Acceptance 6: assembly is assembled on every build and never cached. A
/// second build reassembles the four `.S` files, links nothing and leaves
/// the binary's bytes as they were; after `cmod clean` the C units come
/// back from the cache and the assembly is assembled; no cache entry holds
/// an assembly object; a dry run lists the assembly as reassembled and
/// does not list the link.
#[test]
fn test_e2e_assembly_is_reassembled_and_never_cached() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let Some((triple, _)) = x86_64_runner() else {
        eprintln!("Skipping: no x86-64 target on this host");
        return;
    };
    let (tmp, lib, driver) = blake3_asm_fixture();
    let build = |args: &[&str]| {
        let mut all = vec!["--target", triple];
        all.extend_from_slice(args);
        let output = run_cmod_with_llvm(&driver, &all);
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
        stderr(&output)
    };
    let assembled = |err: &str| err.lines().filter(|l| l.contains("Assembled")).count();
    let binary = driver.join("build/debug/b3sum");

    build(&["build"]);
    let first = fs::read(&binary).unwrap();
    let err = build(&["-v", "build"]);
    assert_eq!(assembled(&err), 4, "{err}");
    assert!(!err.contains("Linked"), "{err}");
    assert!(err.contains("4 assembled, 4 up-to-date"), "{err}");
    assert_eq!(fs::read(&binary).unwrap(), first);

    // No cache entry holds an assembly object; the C units' objects are
    // there.
    let cached: Vec<String> = walkdir::WalkDir::new(tmp.path().join("lib-cache"))
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(cached.iter().any(|f| f.ends_with("_c.o")), "{cached:?}");
    assert!(
        !cached
            .iter()
            .any(|f| f.contains("_S.o") || f.contains("x86-64")),
        "{cached:?}"
    );

    let output = run_cmod_with_llvm(&lib, &["clean"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = build(&["-v", "build"]);
    assert_eq!(assembled(&err), 4, "{err}");
    let restored = err
        .lines()
        .filter(|l| l.trim_start().starts_with("Cached") && l.ends_with(".c"))
        .count();
    assert_eq!(restored, 4, "{err}");

    let output = run_cmod_with_llvm(&driver, &["--target", triple, "build", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    let reassembled = out
        .lines()
        .filter(|l| {
            l.starts_with("rebuild     assembly (")
                && l.ends_with("_unix.S): assembly is reassembled on every build")
        })
        .count();
    assert_eq!(reassembled, 4, "{out}");
    assert!(!out.contains("rebuild     link"), "{out}");
    assert!(out.contains("4 of 11 build steps would run"), "{out}");
}

/// Acceptance 8: a `.s` unit builds for `x86_64-unknown-linux-gnu` in a
/// package with `-Werror`, in debug and release, though Clang reports the
/// profile's `-O` and `-D` flags as unused for it.
#[test]
fn test_e2e_s_unit_builds_with_werror_for_linux() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "werror",
        "assembly = [\"f.s\"]\nextra_flags = [\"-Werror\"]\n\
         [features]\ndefault = [\"fast\"]\nfast = []\n",
    );
    let manifest = fs::read_to_string(tmp.path().join("cmod.toml")).unwrap();
    fs::write(
        tmp.path().join("cmod.toml"),
        manifest.replace("type = \"binary\"", "type = \"static-lib\""),
    )
    .unwrap();
    fs::write(tmp.path().join("src/f.s"), ".text\n.globl f\nf:\n  ret\n").unwrap();
    for args in [&["build"][..], &["build", "--release"][..]] {
        let mut all = vec!["--target", "x86_64-unknown-linux-gnu"];
        all.extend_from_slice(args);
        let output = run_cmod_with_llvm(tmp.path(), &all);
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
    }
}

/// The source of `asm_answer`, which returns 42, for the host's
/// architecture.
const ANSWER_S: &str =
    "#if defined(__APPLE__)\n#define SYM(x) _##x\n#else\n#define SYM(x) x\n#endif\n\
#if defined(__ELF__)\n.section .note.GNU-stack,\"\",%progbits\n#endif\n\
.text\n.globl SYM(asm_answer)\nSYM(asm_answer):\n\
#if defined(__aarch64__)\n  mov w0, #42\n  ret\n\
#elif defined(__x86_64__)\n  movl $42, %eax\n  ret\n\
#else\n#error unsupported architecture\n#endif\n";

/// Acceptance 10: an assembly file no pattern lists is not built and
/// `cmod check` names it; `fmt` and `tidy` never see a listed one; a test
/// binary links the package's assembly objects.
#[test]
fn test_e2e_assembly_is_listed_not_discovered() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(tmp.path(), "listed", "assembly = [\"answer.S\"]\n");
    let src = tmp.path().join("src");
    fs::write(src.join("answer.S"), ANSWER_S).unwrap();
    // Not assembly at all: building it would fail.
    fs::write(src.join("stray.S"), "this is not assembly\n").unwrap();
    fs::write(
        src.join("main.c"),
        "int asm_answer(void);\nint main(void) { return asm_answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();
    fs::create_dir_all(tmp.path().join("tests")).unwrap();
    fs::write(
        tmp.path().join("tests/answer.cpp"),
        "extern \"C\" int asm_answer();\nint main() { return asm_answer() == 42 ? 0 : 1; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(Command::new(tmp.path().join("build/debug/listed"))
        .status()
        .unwrap()
        .success());

    let output = run_cmod_with_llvm(tmp.path(), &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("stray.S: not built"), "{err}");
    assert!(!err.contains("answer.S"), "{err}");

    let output = run_cmod_with_llvm(tmp.path(), &["plan"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let plan: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let languages: Vec<(String, String)> = plan
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| {
            let source = Path::new(n["source"].as_str()?).file_name()?;
            Some((
                source.to_string_lossy().into_owned(),
                n["language"].as_str().unwrap_or("-").to_string(),
            ))
        })
        .collect();
    assert_eq!(
        languages,
        [
            ("main.c".to_string(), "-".to_string()),
            ("answer.S".to_string(), "asm".to_string())
        ]
    );

    let output = run_cmod_with_llvm(tmp.path(), &["tidy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let all = format!("{}{}", stdout(&output), stderr(&output));
    assert!(!all.contains(".S"), "{all}");
    if has_clang_format() {
        let output = run_cmod_with_llvm(tmp.path(), &["fmt"]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(fs::read_to_string(src.join("answer.S")).unwrap(), ANSWER_S);
        assert_eq!(
            fs::read_to_string(src.join("stray.S")).unwrap(),
            "this is not assembly\n"
        );
    }

    // The test binary links the package's objects, the assembly's too.
    let output = run_cmod_with_llvm(tmp.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// Acceptance 11: `src/foo.S` does not make `import foo;` of a
/// dependency's module look local: the import counts as external and the
/// package builds.
#[test]
fn test_e2e_assembly_file_stem_is_not_a_module_name() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    write_rebuild_manifest(
        tmp.path(),
        "stems",
        "assembly = [\"foo.S\"]\n\n[dependencies]\nfoo = { path = 'libs/foo' }\n",
    );
    let src = tmp.path().join("src");
    fs::write(src.join("foo.S"), ANSWER_S).unwrap();
    fs::write(
        src.join("main.cpp"),
        "import foo;\nextern \"C\" int asm_answer();\n\
         int main() { return foo_value() + asm_answer() == 49 ? 0 : 1; }\n",
    )
    .unwrap();
    let dep = tmp.path().join("libs/foo");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"foo\"\nversion = \"0.1.0\"\n\n\
         [module]\nname = \"foo\"\nroot = \"src/foo.cppm\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("src/foo.cppm"),
        "export module foo;\nexport int foo_value() { return 7; }\n",
    )
    .unwrap();

    let output = run_cmod_with_llvm(tmp.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(Command::new(tmp.path().join("build/debug/stems"))
        .status()
        .unwrap()
        .success());

    let output = run_cmod_with_llvm(tmp.path(), &["plan"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let plan: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let main = plan
        .as_array()
        .unwrap()
        .iter()
        .find(|n| {
            n["source"]
                .as_str()
                .is_some_and(|s| s.ends_with("main.cpp"))
        })
        .unwrap();
    assert_eq!(
        main["external_imports"],
        serde_json::json!(["foo"]),
        "{main}"
    );
    assert_eq!(main["dependencies"], serde_json::json!([]), "{main}");
}

/// An executable shell script at `path`.
#[cfg(unix)]
fn write_script(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The commands a logging script recorded: one argument per line, each
/// command ended by a `---` line. Each invocation logs to its own
/// `<log>.<pid>` file, because compiles run in parallel and their records
/// would interleave in one shared file.
#[cfg(unix)]
fn logged_commands(log: &Path) -> Vec<Vec<String>> {
    let prefix = format!("{}.", log.file_name().unwrap().to_string_lossy());
    let mut files: Vec<_> = fs::read_dir(log.parent().unwrap())
        .map(|dir| {
            dir.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut commands = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let mut current = Vec::new();
        for line in text.lines() {
            if line == "---" {
                commands.push(std::mem::take(&mut current));
            } else {
                current.push(line.to_string());
            }
        }
    }
    commands
}

/// Every entry of `dir`'s `compile_commands.json` has the arguments of the
/// command the build ran for its file, which `logged` holds; `source_of`
/// says which file a logged command compiled. Returns the entries' file
/// names, sorted.
#[cfg(unix)]
fn assert_database_is_what_ran(
    dir: &Path,
    logged: &[Vec<String>],
    source_of: impl Fn(&[String]) -> String,
) -> Vec<String> {
    let db: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(dir.join("compile_commands.json")).unwrap())
            .unwrap();
    let mut files = Vec::new();
    for entry in &db {
        let file = entry["file"].as_str().unwrap();
        let arguments: Vec<String> = entry["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let ran: Vec<&Vec<String>> = logged.iter().filter(|c| source_of(c) == file).collect();
        assert_eq!(ran.len(), 1, "{file}: {logged:?}");
        assert_eq!(&arguments, ran[0], "{file}");
        files.push(
            Path::new(file)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
    }
    files.sort();
    files
}

/// Acceptance 12, Clang: each `compile_commands.json` entry's arguments are
/// the argv the build ran for that unit, captured by a wrapper around
/// clang++: for a `.c`, a `.S` and a `.s` unit, and for module units, whose
/// BMIs the build and the database take from one place. `n.cppm` imports
/// nothing of the package, so it gets no BMI of the package's even when
/// `m.pcm` is already on disk; `use_m.cpp` gets `m`'s and `use_dep.cpp`
/// the path dependency's, after its include directory.
#[cfg(unix)]
#[test]
fn test_e2e_compile_commands_are_what_the_build_ran() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let homebrew = Path::new("/opt/homebrew/opt/llvm/bin/clang++");
    let real = if homebrew.exists() {
        homebrew.to_path_buf()
    } else {
        std::path::PathBuf::from("clang++")
    };
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("argv.log");
    let wrapper = tmp.path().join("bin/clang++");
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\ncase \" $* \" in *\" -c \"*|*\" --precompile \"*)\n  \
             {{ printf '%s\\n' \"$0\" \"$@\"; echo ---; }} >> '{}'.$$;;\nesac\nexec '{}' \"$@\"\n",
            log.display(),
            real.display()
        ),
    );
    let dep = tmp.path().join("dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::create_dir_all(dep.join("include")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n\n\
         [module]\nname = \"dep\"\nroot = \"src/dep.cppm\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n\
         [build]\ntype = \"static-lib\"\n",
    )
    .unwrap();
    fs::write(
        dep.join("src/dep.cppm"),
        "export module dep;\nexport int dep_value() { return 3; }\n",
    )
    .unwrap();
    fs::write(dep.join("include/dep.h"), "#define DEP_OFFSET 1\n").unwrap();

    let pkg = tmp.path().join("pkg");
    write_rebuild_manifest(
        &pkg,
        "argv",
        &format!(
            "assembly = [\"a.S\", \"b.s\"]\nextra_flags = [\"-DUSER=1\"]\n\n\
             [dependencies]\ndep = {{ path = '{}' }}\n",
            dep.display()
        ),
    );
    let manifest = fs::read_to_string(pkg.join("cmod.toml")).unwrap();
    fs::write(
        pkg.join("cmod.toml"),
        manifest.replace("type = \"binary\"", "type = \"static-lib\""),
    )
    .unwrap();
    fs::write(pkg.join("src/a.S"), ANSWER_S).unwrap();
    fs::write(
        pkg.join("src/b.s"),
        ".data\n.globl b_data\nb_data:\n  .long 7\n",
    )
    .unwrap();
    fs::write(pkg.join("src/c.c"), "int c_value(void) { return USER; }\n").unwrap();
    fs::write(
        pkg.join("src/m.cppm"),
        "export module m;\nexport int m_value() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        pkg.join("src/n.cppm"),
        "export module n;\nexport int n_value() { return 2; }\n",
    )
    .unwrap();
    fs::write(
        pkg.join("src/use_m.cpp"),
        "import m;\nint use_m() { return m_value(); }\n",
    )
    .unwrap();
    fs::write(
        pkg.join("src/use_dep.cpp"),
        "#include \"dep.h\"\nimport dep;\nint use_dep() { return dep_value() + DEP_OFFSET; }\n",
    )
    .unwrap();

    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .current_dir(&pkg)
            .env("CXX", &wrapper)
            .env(
                "PATH",
                format!(
                    "/opt/homebrew/opt/llvm/bin:{}",
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
    };
    // One job: `m.pcm` is on disk before `n.cppm` compiles.
    run(&["build", "--jobs", "1"]);
    run(&["compile-commands"]);
    // An interface's second pass reads its BMI, not a source: the database
    // lists the first.
    let logged: Vec<Vec<String>> = logged_commands(&log)
        .into_iter()
        .filter(|c| !c.last().unwrap().ends_with(".pcm"))
        .collect();
    let files = assert_database_is_what_ran(&pkg, &logged, |argv| argv.last().cloned().unwrap());
    assert_eq!(
        files,
        [
            "a.S",
            "b.s",
            "c.c",
            "m.cppm",
            "n.cppm",
            "use_dep.cpp",
            "use_m.cpp"
        ]
    );

    let db: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(pkg.join("compile_commands.json")).unwrap())
            .unwrap();
    let args_of = |name: &str| -> Vec<String> {
        let entry = db
            .iter()
            .find(|e| e["file"].as_str().unwrap().ends_with(name))
            .unwrap();
        entry["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().replace('\\', "/"))
            .collect()
    };
    let module_files = |name: &str| -> Vec<String> {
        args_of(name)
            .into_iter()
            .filter_map(|a| {
                let rest = a.strip_prefix("-fmodule-file=")?;
                Some(rest.split('=').next().unwrap().to_string())
            })
            .collect()
    };
    assert_eq!(module_files("n.cppm"), ["dep"]);
    assert_eq!(module_files("use_m.cpp"), ["dep", "m"]);
    assert_eq!(module_files("use_dep.cpp"), ["dep"]);
    assert!(module_files("c.c").is_empty());
    assert!(module_files("a.S").is_empty());
    let use_dep = args_of("use_dep.cpp");
    let include = use_dep
        .iter()
        .position(|a| a.starts_with("-I") && a.ends_with("dep/include"))
        .unwrap();
    let bmi = use_dep
        .iter()
        .position(|a| a.starts_with("-fmodule-file=dep="))
        .unwrap();
    assert!(include < bmi, "{use_dep:?}");
}

/// Acceptance 12, MSVC: the `.asm` unit's entry is the ml64 command the
/// build ran, and the `.c` unit's the cl command. The toolchain is a set of
/// scripts that log their arguments and write their outputs, so this runs
/// on any Unix host.
#[cfg(unix)]
#[test]
fn test_e2e_compile_commands_ml64_entry_is_what_the_build_ran() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("argv.log");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = |banner: &str| {
        format!(
            "#!/bin/sh\nif [ $# -eq 0 ]; then echo '{banner}' >&2; exit 0; fi\n\
             case \"$1\" in @*) f=${{1#@}}; set --; while IFS= read -r a; do \
             a=${{a#\\\"}}; set -- \"$@\" \"${{a%\\\"}}\"; done < \"$f\";; esac\n\
             {{ printf '%s\\n' \"$0\" \"$@\"; echo ---; }} >> '{log}'.$$\n\
             for a; do case \"$a\" in /Fo*) : > \"${{a#/Fo}}\";; /OUT:*) : > \"${{a#/OUT:}}\";; esac; done\n",
            log = log.display()
        )
    };
    write_script(
        &bin.join("cl"),
        &tool("Microsoft (R) C/C++ Optimizing Compiler Version 19.40.33811 for x64"),
    );
    for name in ["ml64.exe", "lib.exe", "link.exe"] {
        write_script(&bin.join(name), &tool("Microsoft (R) Tool"));
    }
    let pkg = tmp.path().join("pkg");
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(
        pkg.join("cmod.toml"),
        format!(
            "[package]\nname = \"masm\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"msvc\"\n\n\
             [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n\
             assembly = [\"f.asm\"]\nextra_flags = [\"/DUSER=1\", \"/W4\"]\n\n\
             [cache]\nlocal_path = '{}'\n",
            tmp.path().join("cache").display()
        ),
    )
    .unwrap();
    fs::create_dir_all(pkg.join("include")).unwrap();
    fs::write(pkg.join("src/f.asm"), "END\n").unwrap();
    fs::write(pkg.join("src/a.c"), "int a(void) { return 1; }\n").unwrap();

    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(["--target", "x86_64-pc-windows-msvc"])
            .args(args)
            .current_dir(&pkg)
            .env("CXX", bin.join("cl"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
    };
    run(&["build"]);
    let ran = logged_commands(&log);
    run(&["compile-commands"]);
    // Compiling and assembling, not archiving.
    let compiled: Vec<Vec<String>> = ran
        .into_iter()
        .filter(|c| !c[0].ends_with("lib.exe"))
        .collect();
    assert_eq!(compiled.len(), 2, "{compiled:?}");
    let files = assert_database_is_what_ran(&pkg, &compiled, |argv| {
        let last = argv.last().cloned().unwrap();
        last.strip_prefix("/Ta").map(str::to_string).unwrap_or(last)
    });
    assert_eq!(files, ["a.c", "f.asm"]);

    let ml64 = compiled
        .iter()
        .find(|c| c[0].ends_with("ml64.exe"))
        .unwrap();
    assert_eq!(ml64[0], bin.join("ml64.exe").display().to_string());
    assert!(ml64.contains(&"/DUSER=1".to_string()), "{ml64:?}");
    let include = pkg.canonicalize().unwrap().join("include");
    assert!(
        ml64.contains(&format!("/I{}", include.display())),
        "{ml64:?}"
    );
    assert!(
        !ml64.iter().any(|a| a == "/W4" || a.starts_with("/std")),
        "{ml64:?}"
    );

    // Acceptance 9: without ml64.exe next to cl, the build fails before
    // anything runs, naming the package, its manifest, the file and the
    // directory ml64 was looked for in.
    // `cmod compile-commands` reports it the same way.
    fs::remove_file(bin.join("ml64.exe")).unwrap();
    for command in ["build", "compile-commands"] {
        let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(["--target", "x86_64-pc-windows-msvc", command])
            .current_dir(&pkg)
            .env("CXX", bin.join("cl"))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{command}");
        let err = stderr(&output);
        for part in [
            "package `masm`",
            "cmod.toml",
            "f.asm",
            "ml64.exe is not in",
            &bin.display().to_string(),
        ] {
            assert!(err.contains(part), "{command}: {part}: {err}");
        }
    }
}

/// The paths of `argv` with `/` for `\`.
#[cfg(unix)]
fn slashed(argv: &[String]) -> Vec<String> {
    argv.iter().map(|a| a.replace('\\', "/")).collect()
}

/// #174: GCC compiles a `.c` unit as C, through g++ with `-std=c17 -x c`
/// and none of the C++ standard, `-fmodules-ts` or a module mapper; C++
/// units keep theirs. A C++-only flag of the package reaches the C unit
/// with `-Wno-complain-wrong-lang`. `compile_commands.json` lists what
/// ran, and a second build finds both units up to date. The g++ is a script that logs its
/// arguments and writes its output, so this runs on any Unix host.
#[cfg(unix)]
#[test]
fn test_e2e_gcc_compiles_c_units_as_c() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("argv.log");
    let gxx = tmp.path().join("bin/g++-14");
    fs::create_dir_all(gxx.parent().unwrap()).unwrap();
    // GCC 13: no `-fdeps-*` scanner, so every call is a compile or a link.
    // A compile lists no headers in its depfile.
    write_script(
        &gxx,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'g++-14 (GCC) 13.2.0'; exit 0; fi\n\
             {{ printf '%s\\n' \"$0\" \"$@\"; echo ---; }} >> '{}'.$$\n\
             out=; dep=; prev=\nfor a; do case \"$prev\" in -o) out=$a;; -MF) dep=$a;; esac; prev=$a; done\n\
             [ -n \"$out\" ] && : > \"$out\"\n[ -n \"$dep\" ] && echo 'x:' > \"$dep\"\nexit 0\n",
            log.display()
        ),
    );
    let pkg = tmp.path().join("pkg");
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(
        pkg.join("cmod.toml"),
        format!(
            "[package]\nname = \"mixed\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"gcc\"\ncxx_standard = \"20\"\n\n\
             [build]\ntype = \"binary\"\nextra_flags = [\"-DUSER=1\", \"-fno-rtti\"]\n\n\
             [cache]\nlocal_path = '{}'\n",
            tmp.path().join("cache").display()
        ),
    )
    .unwrap();
    // Valid C, not valid C++: an implicit conversion from void * and from
    // int to an enum.
    fs::write(
        pkg.join("src/legacy.c"),
        "#include <stdlib.h>\nenum color { RED, GREEN };\n\
         int legacy(void) { int *p = malloc(sizeof *p); enum color c = 1; \
         *p = c; int v = *p; free(p); return v; }\n",
    )
    .unwrap();
    fs::write(
        pkg.join("src/main.cpp"),
        "extern \"C\" int legacy(void);\nint main() { return legacy() - 1; }\n",
    )
    .unwrap();

    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
            .args(args)
            .current_dir(&pkg)
            .env("CXX", &gxx)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}: {}", args, stderr(&output));
    };
    run(&["build"]);
    let ran = logged_commands(&log);
    let compiles: Vec<Vec<String>> = ran
        .iter()
        .filter(|c| c.iter().any(|a| a == "-c"))
        .cloned()
        .collect();
    assert_eq!(compiles.len(), 2, "{ran:?}");
    let of = |file: &str| {
        compiles
            .iter()
            .find(|c| c.last().unwrap().ends_with(file))
            .unwrap_or_else(|| panic!("{file}: {compiles:?}"))
            .clone()
    };
    let c = of("legacy.c");
    assert_eq!(c[0], gxx.display().to_string());
    assert!(c.windows(3).any(|w| w == ["-std=c17", "-x", "c"]), "{c:?}");
    assert!(c.contains(&"-DUSER=1".to_string()), "{c:?}");
    // The C++-only flag stays, and cc1's complaint about it is silenced.
    assert!(c.contains(&"-fno-rtti".to_string()), "{c:?}");
    assert!(c.contains(&"-Wno-complain-wrong-lang".to_string()), "{c:?}");
    assert!(
        !c.iter()
            .any(|a| a.starts_with("-std=c++") || a.starts_with("-fmodule")),
        "{c:?}"
    );
    let cxx = of("main.cpp");
    assert!(cxx.contains(&"-std=c++20".to_string()), "{cxx:?}");
    assert!(cxx.contains(&"-fmodules-ts".to_string()), "{cxx:?}");
    assert!(
        cxx.iter().any(|a| a.starts_with("-fmodule-mapper=")),
        "{cxx:?}"
    );
    assert!(!cxx.contains(&"-x".to_string()), "{cxx:?}");
    assert!(
        !cxx.contains(&"-Wno-complain-wrong-lang".to_string()),
        "{cxx:?}"
    );
    // No module mapper for the C unit.
    let mappers: Vec<String> = walkdir::WalkDir::new(pkg.join("build"))
        .into_iter()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".map"))
        .collect();
    assert_eq!(mappers.len(), 1, "{mappers:?}");
    assert!(!mappers[0].contains("legacy"), "{mappers:?}");

    run(&["compile-commands"]);
    let files = assert_database_is_what_ran(&pkg, &compiles, |argv| argv.last().cloned().unwrap());
    assert_eq!(files, ["legacy.c", "main.cpp"]);

    // The C unit's record matches what the next build checks.
    run(&["build"]);
    assert_eq!(logged_commands(&log).len(), ran.len(), "rebuilt");
}

/// #175: an MSVC binary links the archive of its static-lib path
/// dependency, as a DLL would; the dependency's lib.exe call archives only
/// its own objects. The toolchain is a set of scripts that log their
/// arguments (read from the `@file` that lib and link get) and write their
/// outputs, so this runs on any Unix host.
#[cfg(unix)]
#[test]
fn test_e2e_msvc_binary_links_static_lib_dependency() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("argv.log");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = |banner: &str| {
        format!(
            "#!/bin/sh\nif [ $# -eq 0 ]; then echo '{banner}' >&2; exit 0; fi\n\
             case \"$1\" in @*) f=${{1#@}}; set --; while IFS= read -r a; do \
             a=${{a#\\\"}}; set -- \"$@\" \"${{a%\\\"}}\"; done < \"$f\";; esac\n\
             {{ printf '%s\\n' \"$0\" \"$@\"; echo ---; }} >> '{log}'.$$\n\
             for a; do case \"$a\" in /Fo*) : > \"${{a#/Fo}}\";; /OUT:*) : > \"${{a#/OUT:}}\";; esac; done\n",
            log = log.display()
        )
    };
    write_script(
        &bin.join("cl"),
        &tool("Microsoft (R) C/C++ Optimizing Compiler Version 19.40.33811 for x64"),
    );
    for name in ["lib.exe", "link.exe"] {
        write_script(&bin.join(name), &tool("Microsoft (R) Tool"));
    }
    let cache = tmp.path().join("cache");
    let dep = tmp.path().join("dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(
        dep.join("cmod.toml"),
        format!(
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"msvc\"\n\n\
             [build]\ntype = \"static-lib\"\n\n\
             [cache]\nlocal_path = '{}'\n",
            cache.display()
        ),
    )
    .unwrap();
    fs::write(dep.join("src/dep.cpp"), "int dep_value() { return 7; }\n").unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [toolchain]\ncompiler = \"msvc\"\n\n\
             [build]\ntype = \"binary\"\n\n\
             [dependencies]\ndep = {{ path = '{}' }}\n\n\
             [cache]\nlocal_path = '{}'\n",
            dep.display(),
            cache.display()
        ),
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "int dep_value();\nint main() { return dep_value() - 7; }\n",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(["--target", "x86_64-pc-windows-msvc", "build"])
        .current_dir(&app)
        .env("CXX", bin.join("cl"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let ran = logged_commands(&log);
    let with_tool = |name: &str| -> Vec<Vec<String>> {
        ran.iter()
            .filter(|c| c[0].ends_with(name))
            .map(|c| slashed(c))
            .collect()
    };
    // The dependency's directory as cmod finds it: links resolved (macOS's
    // temporary directory is under one), without Windows' verbatim prefix.
    let dep_dir = dep.canonicalize().unwrap();
    let dep_dir = dep_dir.to_string_lossy();
    let dep_dir = dep_dir.trim_start_matches(r"\\?\");
    let archive = format!("{}/build/debug/libdep.a", dep_dir).replace('\\', "/");
    let libs = with_tool("lib.exe");
    assert_eq!(libs.len(), 1, "{ran:?}");
    assert!(libs[0].contains(&format!("/OUT:{archive}")), "{libs:?}");
    assert!(
        !libs[0]
            .iter()
            .any(|a| a.ends_with(".a") && !a.starts_with("/OUT:")),
        "{libs:?}"
    );
    let links = with_tool("link.exe");
    assert_eq!(links.len(), 1, "{ran:?}");
    let link = &links[0];
    assert!(link.contains(&archive), "{link:?}");
    assert!(
        link.iter()
            .any(|a| a.ends_with("main_cpp.o") || a.ends_with("main.o")),
        "{link:?}"
    );
}

/// Acceptance 13: the CMakeLists.txt that `cmod emit-cmake` writes
/// configures and builds with CMake and Ninja for `llvm-blake3` (C
/// sources) and for the `llvm-blake3-asm` driver, which prints the
/// expected hashes; on a host that runs x86-64 code, built for x86-64 so
/// the assembly is in it.
#[test]
fn test_e2e_emit_cmake_builds_blake3_with_assembly() {
    if !has_llvm_clang() || !has_cmake_for_modules() {
        eprintln!("Skipping: LLVM Clang, CMake 3.28+ or Ninja not found");
        return;
    }
    let path = format!(
        "/opt/homebrew/opt/llvm/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let cmake = |dir: &Path, args: &[&str]| {
        let output = Command::new("cmake")
            .args(args)
            .current_dir(dir)
            .env("PATH", &path)
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .expect("failed to run cmake");
        let cmakelists = fs::read_to_string(dir.join("CMakeLists.txt")).unwrap();
        assert!(
            output.status.success(),
            "cmake {:?} failed:\n{}\n{}\n{}",
            args,
            stdout(&output),
            stderr(&output),
            cmakelists
        );
    };

    let (_tmp, dir) = llvm_fixture("llvm-blake3");
    let output = run_cmod_with_llvm(&dir, &["emit-cmake"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(dir.join("CMakeLists.txt")).unwrap();
    assert!(text.contains("LANGUAGES C CXX)"), "{text}");
    cmake(&dir, &["-S", ".", "-B", "cmake-build", "-G", "Ninja"]);
    cmake(&dir, &["--build", "cmake-build"]);

    let (_tmp, _lib, driver) = blake3_asm_fixture();
    let runner = x86_64_runner();
    let mut configure = vec!["-S", ".", "-B", "cmake-build", "-G", "Ninja"];
    if let Some((triple, _)) = &runner {
        if cfg!(target_os = "macos") {
            let manifest = fs::read_to_string(driver.join("cmod.toml")).unwrap();
            fs::write(
                driver.join("cmod.toml"),
                manifest.replace(
                    "cxx_standard = \"17\"",
                    &format!("cxx_standard = \"17\"\ntarget = \"{triple}\""),
                ),
            )
            .unwrap();
            configure.push("-DCMAKE_OSX_ARCHITECTURES=x86_64");
        }
    }
    let output = run_cmod_with_llvm(&driver, &["emit-cmake"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(driver.join("CMakeLists.txt")).unwrap();
    assert_eq!(text.contains("_unix.S"), runner.is_some(), "{text}");
    cmake(&driver, &configure);
    cmake(&driver, &["--build", "cmake-build"]);
    let prefix = runner.map(|(_, prefix)| prefix).unwrap_or_default();
    let out = run_binary(&prefix, &driver.join("cmake-build/b3sum"));
    eprintln!("{out}");
    assert_eq!(lines_starting(&out, "hash "), expected_blake3_hashes());
}

// ─── System libraries and frameworks (ADR 0007) ─────────────────────────────

/// The Clang `has_llvm_clang` found.
fn llvm_clang() -> &'static Path {
    let homebrew = Path::new("/opt/homebrew/opt/llvm/bin/clang++");
    if homebrew.exists() {
        homebrew
    } else {
        Path::new("clang++")
    }
}

/// A static library `lib<name>.a` in `dir` defining `int <name>_value()`
/// as `body` (a C++ expression, after the declarations `decls`): a
/// "system" library the linker finds through `LIBRARY_PATH`, as it would
/// find one in /usr/lib.
fn write_system_lib(dir: &Path, name: &str, decls: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    let source = dir.join(format!("{name}.cpp"));
    fs::write(
        &source,
        format!("{decls}\nint {name}_value() {{ return {body}; }}\n"),
    )
    .unwrap();
    let object = dir.join(format!("{name}.o"));
    let status = Command::new(llvm_clang())
        .arg("-c")
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .status()
        .unwrap();
    assert!(status.success());
    let status = Command::new("ar")
        .arg("rcs")
        .arg(dir.join(format!("lib{name}.a")))
        .arg(&object)
        .status()
        .unwrap();
    assert!(status.success());
}

/// `app` (a binary) depends on `mid`, a header-only package with nothing
/// to compile, which depends on `leaf`, a static library whose code calls
/// `leaf_call()` from what `leaf_libs` (a `[build]` line) names.
fn write_link_chain(dir: &Path, leaf_libs: &str, leaf_call: &str, decl: &str) -> PathBuf {
    let app = dir.join("app");
    write_rebuild_manifest(
        &app,
        "app",
        "\n[dependencies]\nmid = { path = \"../mid\" }\n",
    );
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"leaf.h\"\n\
         int main() { std::printf(\"%d\\n\", leaf_value()); }\n",
    )
    .unwrap();
    let mid = dir.join("mid");
    fs::create_dir_all(mid.join("include")).unwrap();
    fs::write(
        mid.join("cmod.toml"),
        "[package]\nname = \"mid\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nleaf = { path = \"../leaf\" }\n\n\
         [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n",
    )
    .unwrap();
    fs::write(mid.join("include/mid.h"), "#include \"leaf.h\"\n").unwrap();
    let leaf = dir.join("leaf");
    fs::create_dir_all(leaf.join("src")).unwrap();
    fs::create_dir_all(leaf.join("include")).unwrap();
    fs::write(
        leaf.join("cmod.toml"),
        format!(
            "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\n\n\
             [build]\ntype = \"static-lib\"\ninclude_dirs = [\"include\"]\n{leaf_libs}\n"
        ),
    )
    .unwrap();
    fs::write(leaf.join("include/leaf.h"), "int leaf_value();\n").unwrap();
    fs::write(
        leaf.join("src/leaf.cpp"),
        format!("#include \"leaf.h\"\n{decl}\nint leaf_value() {{ return {leaf_call}; }}\n"),
    )
    .unwrap();
    app
}

/// Run `cmod <args>` in `dir` with LLVM Clang and `LIBRARY_PATH`.
fn run_cmod_with_library_path(
    dir: &Path,
    args: &[&str],
    library_path: &Path,
) -> std::process::Output {
    let current_path = std::env::var("PATH").unwrap_or_default();
    Command::new(env!("CARGO_BIN_EXE_cmod"))
        .args(args)
        .current_dir(dir)
        .env("PATH", format!("/opt/homebrew/opt/llvm/bin:{current_path}"))
        .env("LIBRARY_PATH", library_path)
        .output()
        .expect("failed to run cmod")
}

/// ADR 0007: a library's `system_libs` reach the binary's link through a
/// package with nothing to compile; an unchanged list links nothing again,
/// and a changed one relinks. `cmodouter` calls into `cmodinner` and is
/// listed after it, the order GNU ld cannot resolve outside a group.
#[test]
fn test_e2e_system_libs_reach_the_binary_through_its_dependencies() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let syslib = tmp.path().join("syslib");
    write_system_lib(&syslib, "cmodinner", "", "39");
    write_system_lib(
        &syslib,
        "cmodouter",
        "int cmodinner_value();",
        "cmodinner_value() + 1",
    );
    write_system_lib(&syslib, "cmodextra", "", "2");
    let app = write_link_chain(
        tmp.path(),
        "system_libs = [\"cmodinner\", \"cmodouter\"]",
        "cmodouter_value() + 2",
        "int cmodouter_value();",
    );

    let first = run_cmod_with_library_path(&app, &["build"], &syslib);
    assert!(first.status.success(), "{}", stderr(&first));
    let run = Command::new(app.join("build/debug/app")).output().unwrap();
    assert_eq!(stdout(&run).trim(), "42");

    let second = run_cmod_with_library_path(&app, &["build"], &syslib);
    assert!(second.status.success(), "{}", stderr(&second));
    let log = format!("{}{}", stdout(&second), stderr(&second));
    assert!(
        !log.contains("Linked") && !log.contains("Compiled"),
        "{log}"
    );

    // The binary's own list changes: it relinks, compiling nothing.
    let manifest = fs::read_to_string(app.join("cmod.toml")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        manifest.replace(
            "[build]\ntype = \"binary\"\n",
            "[build]\ntype = \"binary\"\nsystem_libs = [\"cmodextra\", \"cmodouter\"]\n",
        ),
    )
    .unwrap();
    let third = run_cmod_with_library_path(&app, &["build"], &syslib);
    assert!(third.status.success(), "{}", stderr(&third));
    let log = format!("{}{}", stdout(&third), stderr(&third));
    assert!(log.contains("Linked") && !log.contains("Compiled"), "{log}");
}

/// ADR 0008: a library's `public_defines` reach the binary's compile
/// through a path dependency with nothing to compile, and the library's
/// own; `compile_commands.json` shows them. An unchanged list compiles
/// nothing again; a changed value recompiles the library and the binary.
#[test]
fn test_e2e_public_defines_reach_the_packages_that_use_them() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = write_link_chain(
        tmp.path(),
        "public_defines = [\"LEAF_ON\", \"LEAF_ANSWER=40\"]",
        "LEAF_ANSWER - 38",
        "",
    );
    fs::write(
        app.join("src/main.cpp"),
        "#include <cstdio>\n#include \"leaf.h\"\n\
         #ifndef LEAF_ON\n#error \"LEAF_ON did not reach the binary\"\n#endif\n\
         int main() { std::printf(\"%d\\n\", leaf_value() + LEAF_ANSWER); }\n",
    )
    .unwrap();
    assert_eq!(build_and_run(&app, "app", &["build"]), "42");

    let second = run_cmod_with_llvm(&app, &["build"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let log = format!("{}{}", stdout(&second), stderr(&second));
    assert!(
        !log.contains("Linked") && !log.contains("Compiled"),
        "{log}"
    );

    let cc = run_cmod_with_llvm(&app, &["compile-commands"]);
    assert!(cc.status.success(), "{}", stderr(&cc));
    let db = fs::read_to_string(app.join("compile_commands.json")).unwrap();
    assert!(
        db.contains("-DLEAF_ON") && db.contains("-DLEAF_ANSWER=40"),
        "{db}"
    );

    let leaf = tmp.path().join("leaf/cmod.toml");
    let manifest = fs::read_to_string(&leaf).unwrap();
    fs::write(&leaf, manifest.replace("LEAF_ANSWER=40", "LEAF_ANSWER=41")).unwrap();
    // leaf_value() is 3 now, and main adds 41.
    assert_eq!(build_and_run(&app, "app", &["build"]), "44");
}

/// ADR 0007: a framework a library names is linked into the binary on
/// macOS (abseil's time zone code needs CoreFoundation).
#[cfg(target_os = "macos")]
#[test]
fn test_e2e_frameworks_reach_the_binary_on_macos() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = write_link_chain(
        tmp.path(),
        "frameworks = [\"CoreFoundation\"]",
        "CFAbsoluteTimeGetCurrent() > 0 ? 42 : 0",
        "extern \"C\" double CFAbsoluteTimeGetCurrent();",
    );
    assert_eq!(build_and_run(&app, "app", &["build"]), "42");
}

/// `[toolchain]` for a package that imports `std` (ADR 0009): on Linux,
/// Clang's std module is libc++'s.
fn std_toolchain() -> &'static str {
    if cfg!(target_os = "macos") {
        "[toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n"
    } else {
        "[toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\nstdlib = \"libc++\"\n"
    }
}

/// Whether the toolchain has no std module for cmod to build, from a
/// failed build's output: such a host skips the test.
fn no_std_module(output: &std::process::Output) -> bool {
    let err = stderr(output);
    !output.status.success() && err.contains("found no standard library module manifest")
}

/// ADR 0009: a program and the library it uses both import `std`; the
/// module is compiled once, linked once, and a second build does nothing.
/// `compile_commands.json` names its BMI.
#[test]
fn test_e2e_import_std_builds_the_standard_library_module_once() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let lib = tmp.path().join("greet");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        format!(
            "[package]\nname = \"greet\"\nversion = \"0.1.0\"\n\n{}\n\
             [module]\nname = \"local.greet\"\nroot = \"src/greet.cppm\"\n\n\
             [build]\ntype = \"static-lib\"\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(
        lib.join("src/greet.cppm"),
        "export module local.greet;\nimport std;\n\
         export std::string greet(std::string_view who) { return std::string(\"hello \") + std::string(who); }\n",
    )
    .unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{}\n\
             [build]\ntype = \"binary\"\n\n[dependencies]\ngreet = {{ path = \"../greet\" }}\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "import std;\nimport local.greet;\n\
         int main() { std::vector<std::string> v{greet(\"std\")}; std::cout << v.front() << '\\n'; }\n",
    )
    .unwrap();

    let first = run_cmod_with_llvm(&app, &["build"]);
    if no_std_module(&first) {
        eprintln!("Skipping: this toolchain has no std module");
        return;
    }
    assert!(first.status.success(), "{}", stderr(&first));
    let log = stderr(&first);
    assert_eq!(
        log.matches("Compiled standard library module `std`")
            .count(),
        1,
        "{log}"
    );
    let run = Command::new(app.join("build/debug/app")).output().unwrap();
    assert_eq!(stdout(&run).trim(), "hello std");

    let second = run_cmod_with_llvm(&app, &["build"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let log = format!("{}{}", stdout(&second), stderr(&second));
    assert!(
        !log.contains("Compiled") && !log.contains("Linked"),
        "{log}"
    );

    let cc = run_cmod_with_llvm(&app, &["compile-commands"]);
    assert!(cc.status.success(), "{}", stderr(&cc));
    let db = fs::read_to_string(app.join("compile_commands.json")).unwrap();
    assert!(db.contains("-fmodule-file=std="), "{db}");
}

/// ADR 0009, #232: only a path dependency's module imports `std`, and the
/// program imports that module. `compile-commands`, which builds no
/// dependency, still builds the std module and names its BMI in the
/// program's entry, as the build would give it; it did not, as nothing it
/// compiled imported `std`.
#[test]
fn test_e2e_compile_commands_names_std_imported_only_by_a_path_dependency() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let lib = tmp.path().join("greet");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        format!(
            "[package]\nname = \"greet\"\nversion = \"0.1.0\"\n\n{}\n\
             [module]\nname = \"local.greet\"\nroot = \"src/greet.cppm\"\n\n\
             [build]\ntype = \"static-lib\"\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(
        lib.join("src/greet.cppm"),
        "export module local.greet;\nimport std;\n\
         export std::string greet(std::string_view who) { return std::string(\"hello \") + std::string(who); }\n",
    )
    .unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{}\n\
             [build]\ntype = \"binary\"\n\n[dependencies]\ngreet = {{ path = \"../greet\" }}\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "import local.greet;\nint main() { return greet(\"std\").empty() ? 1 : 0; }\n",
    )
    .unwrap();

    let cc = run_cmod_with_llvm(&app, &["compile-commands"]);
    if no_std_module(&cc) {
        eprintln!("Skipping: this toolchain has no std module");
        return;
    }
    assert!(cc.status.success(), "{}", stderr(&cc));
    let db = fs::read_to_string(app.join("compile_commands.json")).unwrap();
    assert!(db.contains("-fmodule-file=std="), "{db}");

    // And the build agrees: it links and runs
    let build = run_cmod_with_llvm(&app, &["build"]);
    assert!(build.status.success(), "{}", stderr(&build));
}

/// ADR 0009: a package that imports `std` with another standard than the
/// build's is refused, naming it, before the mismatch reaches Clang.
#[test]
fn test_e2e_import_std_with_another_standard_is_refused() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let lib = tmp.path().join("newer");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("cmod.toml"),
        format!(
            "[package]\nname = \"newer\"\nversion = \"0.1.0\"\n\n{}\n[build]\ntype = \"static-lib\"\n",
            std_toolchain().replace("\"20\"", "\"23\"")
        ),
    )
    .unwrap();
    fs::write(
        lib.join("src/newer.cpp"),
        "import std;\nint newer() { return static_cast<int>(std::string(\"x\").size()); }\n",
    )
    .unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{}\n\
             [build]\ntype = \"binary\"\n\n[dependencies]\nnewer = {{ path = \"../newer\" }}\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(
        app.join("src/main.cpp"),
        "import std;\nint newer();\nint main() { std::vector<int> v; return newer() - 1; }\n",
    )
    .unwrap();
    let output = run_cmod_with_llvm(&app, &["build"]);
    if no_std_module(&output) {
        eprintln!("Skipping: this toolchain has no std module");
        return;
    }
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("imports `std` with cxx_standard = \"")
            && err.contains("must use one standard"),
        "{err}"
    );
}

/// ADR 0009: with Clang on a non-Apple target, the std module is
/// libc++'s, so a build without `stdlib = "libc++"` is told to set it.
#[test]
fn test_e2e_import_std_with_clang_needs_libcxx_off_apple() {
    let tmp = TempDir::new().unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
         [toolchain]\ncompiler = \"clang\"\ncxx_standard = \"20\"\n\n[build]\ntype = \"binary\"\n",
    )
    .unwrap();
    fs::write(app.join("src/main.cpp"), "import std;\nint main() {}\n").unwrap();
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let output = run_cmod_with_llvm(&app, &["--target", "x86_64-unknown-linux-gnu", "build"]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("app imports `std`") && err.contains("stdlib = \"libc++\""),
        "{err}"
    );
}

/// ADR 0009: a test file that imports `std` gets the module, and the
/// test binary links it.
#[test]
fn test_e2e_cmod_test_imports_std() {
    if !has_llvm_clang() {
        eprintln!("Skipping: LLVM Clang not found");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(app.join("tests")).unwrap();
    fs::write(
        app.join("cmod.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{}\n[build]\ntype = \"static-lib\"\n",
            std_toolchain()
        ),
    )
    .unwrap();
    fs::write(app.join("src/lib.cpp"), "int value() { return 3; }\n").unwrap();
    fs::write(
        app.join("tests/test_std.cpp"),
        "import std;\nint value();\n\
         int main() { std::vector<int> v(value()); return v.size() == 3 ? 0 : 1; }\n",
    )
    .unwrap();
    let output = run_cmod_with_llvm(&app, &["test"]);
    if no_std_module(&output) {
        eprintln!("Skipping: this toolchain has no std module");
        return;
    }
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
}
