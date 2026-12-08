//! Golden tests for `cmod_core::configure` against CMake's own output.
//!
//! Every expected file under `tests/fixtures/configure/` was written by
//! CMake 4.4.3 `configure_file` from the template and variable set next to it
//! (see the README there). The tests need no CMake.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use cmod_core::configure::{referenced_variables, render, ConfigValue};

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/configure")
        .join(name)
}

fn read(name: &str) -> String {
    let path = fixture_path(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn variables(name: &str) -> BTreeMap<String, ConfigValue> {
    toml::from_str(&read(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Render `template` with `vars` and compare byte for byte with `golden`.
/// Also check that the variable set defines exactly what the template
/// references, so a typo in either shows up as a failure.
fn check(template: &str, vars: &str, golden: &str) {
    let template_text = read(template);
    let vars_map = variables(vars);

    let referenced = referenced_variables(&template_text);
    let defined: BTreeSet<String> = vars_map.keys().cloned().collect();
    assert_eq!(
        referenced, defined,
        "{vars} must define exactly the variables {template} references"
    );

    let rendered = render(&template_text, &vars_map).unwrap_or_else(|e| panic!("{template}: {e}"));
    let expected = read(golden);
    assert!(
        rendered.as_bytes() == expected.as_bytes(),
        "{template} with {vars} differs from {golden}\n--- rendered ---\n{rendered}\n--- expected ---\n{expected}"
    );
}

#[test]
fn abi_breaking_checks_on() {
    check(
        "abi-breaking.h.cmake",
        "abi-breaking.on.toml",
        "abi-breaking.on.h",
    );
}

#[test]
fn abi_breaking_checks_off() {
    check(
        "abi-breaking.h.cmake",
        "abi-breaking.off.toml",
        "abi-breaking.off.h",
    );
}

#[test]
fn llvm_config_arm64_macos() {
    check(
        "llvm-config.h.cmake",
        "llvm-config.arm64-macos.toml",
        "llvm-config.arm64-macos.h",
    );
}

#[test]
fn llvm_config_x86_64_linux() {
    check(
        "llvm-config.h.cmake",
        "llvm-config.x86_64-linux.toml",
        "llvm-config.x86_64-linux.h",
    );
}

#[test]
fn edge_cases() {
    check("edge-cases.h.in", "edge-cases.toml", "edge-cases.h");
}

#[test]
fn crlf_template_keeps_crlf() {
    let template = read("crlf.h.in");
    assert!(template.contains("\r\n"), "crlf.h.in lost its CRLF endings");
    let golden = read("crlf.h");
    assert_eq!(
        golden.matches("\r\n").count(),
        golden.matches('\n').count(),
        "every line of crlf.h ends in CRLF"
    );
    check("crlf.h.in", "crlf.toml", "crlf.h");
}

#[test]
fn lf_goldens_have_no_carriage_returns() {
    for name in [
        "abi-breaking.h.cmake",
        "abi-breaking.on.h",
        "abi-breaking.off.h",
        "llvm-config.h.cmake",
        "llvm-config.arm64-macos.h",
        "llvm-config.x86_64-linux.h",
        "edge-cases.h.in",
        "edge-cases.h",
    ] {
        assert!(
            !read(name).contains('\r'),
            "{name} has a carriage return; check .gitattributes"
        );
    }
}
