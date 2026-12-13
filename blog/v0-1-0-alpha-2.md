---
title: "cmod 0.1.0-alpha.2: audit fixes and a compiler-aware cache key"
version: "0.1.0-alpha.2"
date: 2026-04-21
summary: "Fixes seven bugs found by a test pass over every command, among them `cmod vendor` rejecting every Git-URL dependency. Cache keys now include the Clang version, and `cmod cache push` and `pull` take a `--remote` URL."
---

cmod 0.1.0-alpha.2 is a stability release. A test pass over the whole command surface, recorded in `docs/TEST_REPORT.md`, found seven bugs. This release fixes all of them and adds the compiler version to the cache key.

## What's new

### `--remote` for `cmod cache push` and `pull`

Both commands take a remote cache URL for one run. It overrides `[cache] shared_url` from `cmod.toml`, which helps in CI and for checking a cache by hand.

```sh
cmod cache push --remote https://cache.example.com
cmod cache pull --remote https://cache.example.com
```

## Changes in behaviour

- **Cache keys include the compiler version.** cmod runs `clang --version` once per build and puts the result in every cache key and in the artifact metadata. BMIs from different Clang versions no longer share a cache entry, so the "module file uses an older format" errors after a Clang upgrade stop. The first build after upgrading misses the cache once. `cmod cache clean` frees the space the old entries use.
- **Release builds rebuild path dependencies in release mode.** `cmod build --release` used to link a path dependency's debug library, for example `libs/<dep>/build/debug/libX.a`, into the release binary. The profile, `--locked`, `--offline` and `--target` now pass from the parent build into each path dependency. The first release build after upgrading recompiles path dependencies from scratch.

The manifest, the lockfile and the rest of the CLI did not change.

## Fixes

- `cmod vendor` accepts Git-URL dependency names. Its path check rejected every name with a `/`, which is every `github.com/owner/repo` dependency. Vendored copies now go to `vendor/github.com_owner_repo/`, the same form the resolver uses, and `vendor/config.toml` keeps the Git-URL key. (BUG-01)
- `cmod verify --signatures` opens each dependency at the directory the resolver writes, `build/deps/github.com_owner_repo`, not `build/deps/github.com/owner/repo`. (BUG-02)
- `cmod workspace add <dir>` registers an existing directory that has its own `cmod.toml`. A missing directory is still scaffolded, a directory without a manifest is rejected with a clear error, and a duplicate member is caught. (BUG-03)
- `cmod run --release` runs the binary in `build/release/`. It looked in the debug directory. (BUG-04)
- Release builds no longer mix debug path dependencies into a release binary. (BUG-05)
- The integration test harness skips `build/`, `target/`, `vendor` and other local build output when it copies an example, so `cargo test` gives the same result on any checkout. (BUG-07)

The resolver, `cmod vendor`, `cmod verify` and the security policy now share one pair of helpers for naming dependency directories on disk, `is_acceptable_package_name` and `sanitize_package_name_for_path` in `cmod_core::types`.

## How it was tested

Each of the seven bugs was reproduced by hand and checked again after the fix. The workspace test suite passed with 828 tests, and `cargo fmt` and `cargo clippy -D warnings` were clean.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.2](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.2)
- [Test report](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.2/docs/TEST_REPORT.md)
- [#31, the seven fixes and the compiler-version cache key](https://github.com/satishbabariya/cmod/pull/31)
- [#33, the release PR](https://github.com/satishbabariya/cmod/pull/33)
- [Full diff from v0.1.0-alpha.1](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.1...v0.1.0-alpha.2)
