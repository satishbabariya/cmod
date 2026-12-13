//! ADR 0010, B2: a project made by an earlier release keeps working.
//!
//! `tests/fixtures/upgrade/<version>/` holds a `cmod.toml` and a `cmod.lock`
//! that cmod `<version>` wrote, unedited. Every later cmod must load both,
//! and writing the lockfile back must give the same bytes, so an upgrade
//! never rewrites a committed `cmod.lock`. Each release adds a directory;
//! none is removed, so every earlier release stays covered.

use cmod_core::lockfile::Lockfile;
use cmod_core::manifest::Manifest;
use std::path::PathBuf;

fn fixtures() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upgrade");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "no fixtures under {}", root.display());
    dirs
}

/// A Windows checkout may have CRLF line endings; cmod writes LF.
fn read(path: &PathBuf) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

#[test]
fn earlier_manifests_load() {
    for dir in fixtures() {
        let path = dir.join("cmod.toml");
        if let Err(e) = Manifest::from_str(&read(&path)) {
            panic!("{}: {e}", path.display());
        }
    }
}

#[test]
fn earlier_lockfiles_load_verify_and_are_written_back_unchanged() {
    for dir in fixtures() {
        let path = dir.join("cmod.lock");
        let before = read(&path);
        let mut lock =
            Lockfile::from_str(&before).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        lock.verify_integrity()
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("cmod.lock");
        lock.save(&out).unwrap();
        let after = std::fs::read_to_string(&out).unwrap();
        assert_eq!(
            after,
            before,
            "{}: writing it back changed it",
            path.display()
        );
    }
}
