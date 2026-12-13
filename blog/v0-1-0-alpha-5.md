---
title: "cmod 0.1.0-alpha.5: `cmod test` fails when a test does not compile"
version: "0.1.0-alpha.5"
date: 2026-09-30
summary: "`cmod test` now counts a test that does not compile as failed and exits non-zero, and builds tests with the configured compiler. Branch, rev and tag dependencies keep their locked commit, `install.sh` installs the newest cmod, and `cmod registry validate` checks a registry index."
---

cmod 0.1.0-alpha.5 exists to ship one correctness fix. Alpha.4, the newest binary `install.sh` installed, exited 0 from `cmod test` when every test failed to compile. This release ships the fix, with everything else merged to `main` since alpha.4.

## Changes in behaviour

### `cmod test` fails when a test does not compile

A compile failure was printed as a warning and never reached the summary. A run where no test compiled printed `test result: ok. 0 passed, 0 failed` and exited 0. A run where some tests compiled left the others out of the counts. Each test that fails to compile now counts as failed, in human, JSON, JUnit and TAP output, and the exit code is non-zero. This happened with Clang as well as GCC. ([#120](https://github.com/satishbabariya/cmod/pull/120), [#113](https://github.com/satishbabariya/cmod/issues/113))

```text
test result: FAILED. 0 passed, 1 failed, 0 skipped; finished in …s
```

If your CI has been passing with tests that do not compile, it will now fail.

### Branch, rev and tag dependencies keep their locked commit

For a pinned dependency such as `{ version = "^0.1", branch = "cmod-support" }`, lock reuse compared `^0.1` with the locked pseudo-version (`0.0.0-<date>-<sha>`). They never match, so every `cmod resolve` moved the dependency to the upstream head, and `cmod.lock` gave branch dependencies no reproducibility. ([#118](https://github.com/satishbabariya/cmod/pull/118))

A pinned dependency now reuses its lock entry when it still matches the pin:

| Pin | Lock reused when | Otherwise |
|---|---|---|
| `rev = "<hex>"` | the locked commit starts with `rev` | re-resolved |
| `tag = "v1.2.0"` (semver) | the locked version equals the tag's version | re-resolved |
| `branch = "..."` | the locked commit is the branch head or an ancestor of it | re-resolved to the head |

A moved branch head reaches `cmod.lock` only when you run `cmod update` or `cmod update <name>`. `--offline` reuses the lock for a pin that only Git can check, such as a branch, where it used to fail. `--locked` accepts those pins and rejects a proven `rev` or `tag` mismatch. The lock format did not change.

### `cmod test` builds tests with the configured compiler

Test binaries were built with a hand-written Clang command line, so under `compiler = "gcc"` g++ rejected `--target=` and no test compiled. Tests now build through the compiler backend, like `cmod build`. GCC gets `-fmodules-ts` and a module mapper for the `.gcm` files, and the Clang command line is the same as before. ([#122](https://github.com/satishbabariya/cmod/pull/122), [#112](https://github.com/satishbabariya/cmod/issues/112), [ADR 0001](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0001-compile-tests-through-compiler-backend.md))

Two cases now stop with an error instead of passing a Clang command line to another compiler:

- `cmod test --coverage` with `gcc` or `msvc`. Coverage flags come from the backend, and only Clang has them. The error names the compiler.
- `cmod test` with `compiler = "msvc"`, which reports that it is not supported yet.

## What's new

### `cmod registry validate`

`cmod registry validate <path>` checks a whole registry `index.json` against the same rules a submission faces (banned names, semver, license, description) and its structure. With `--against <base>`, it also checks that no listing or version row was removed: a yank sets a flag, it never deletes. It exits 1 and prints each violation. The `cmod-registry/index` repository runs it on every submission PR. ([#102](https://github.com/satishbabariya/cmod/pull/102), [#79](https://github.com/satishbabariya/cmod/issues/79))

```sh
cmod registry validate index.json --against base/index.json
```

### `cmod publish` explains what it did

- Without push access to the registry, `cmod publish` prints a ready-made registry entry in JSON and how to submit it as a PR. The fragment is built by the same code as a direct publish, so the two cannot differ. ([#102](https://github.com/satishbabariya/cmod/pull/102))
- Without `[publish] registry` in `cmod.toml`, `cmod publish` creates only the Git tag. It used to say nothing about the skipped listing. It now says that the release is tag-only, and how to opt in: ([#103](https://github.com/satishbabariya/cmod/pull/103), [#101](https://github.com/satishbabariya/cmod/issues/101))

```toml
[publish]
registry = "https://github.com/cmod-registry/index"
```

## Fixes

- `install.sh` installs the newest cmod release. Every `v*` release is marked as a prerelease, so GitHub's `/releases/latest` skipped them and returned the VS Code extension's `vscode-v0.1.0`. The script now lists all releases and takes the first `v[0-9]*` tag. The release workflow also sets `make_latest: false` on the VS Code extension's tag, so it no longer takes GitHub's "latest" slot. ([#109](https://github.com/satishbabariya/cmod/pull/109))
- The cmod-ecosystem fmt port builds with Homebrew LLVM 23 (clang 23.1.0). Two upstream fmt fixes were cherry-picked onto the port's `cmod-support` branch. ([#125](https://github.com/satishbabariya/cmod/pull/125))

## Security

The VS Code extension's dependencies have no `npm audit` findings and no open Dependabot alerts. `markdown-it` is at 14.3.2 (GHSA-253c-mchw-3w2r), and 16 alerts in transitive dependencies were cleared within their parents' declared ranges. CI now runs `npm audit --audit-level=moderate` on the extension. ([#110](https://github.com/satishbabariya/cmod/pull/110), [#121](https://github.com/satishbabariya/cmod/pull/121))

## Not in this release

Building ecosystem ports under GCC in CI found two more GCC bugs: dependencies were built with their own `[toolchain]` compiler ([#111](https://github.com/satishbabariya/cmod/issues/111)), and a dependency's BMI was looked up only as `.pcm` ([#114](https://github.com/satishbabariya/cmod/issues/114)). They change dependency cache keys and touch several places, so they ship in [0.1.0-alpha.6](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.6).

## How it was tested

- The GCC CI job builds the fmt, nlohmann/json, spdlog and Catch2 ports through `init`, `add`, `resolve`, `build` and `run` under `compiler = "gcc"` on every PR ([#108](https://github.com/satishbabariya/cmod/pull/108)). The MSVC job does the same with the json, CLI11 and rapidjson ports ([#105](https://github.com/satishbabariya/cmod/pull/105), [#99](https://github.com/satishbabariya/cmod/issues/99)).
- Two end-to-end tests cover the `cmod test` fix: one where the only test does not compile, and one where one test passes and one does not compile. Both fail without the fix.
- With the backend change, the GCC job's `cmod test` step compiles and runs its test: `1 passed, 0 failed`, where it used to print `0 passed, 0 failed`.
- `scripts/test-install.sh` runs `install.sh` against a local list of releases in the order that caused the bug, and fails without the fix.
- `CI` and `Examples` passed on `main` at `6cf2bdd` ([#125](https://github.com/satishbabariya/cmod/pull/125)), the commit the release PR was based on.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.5](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.5)
- [ADR 0001: compile test binaries through `CompilerBackend`](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0001-compile-tests-through-compiler-backend.md)
- [Pinned dependencies in the dependencies guide](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.5/docs/guide/dependencies.md#pinned-dependencies-branch-rev-tag)
- [#126, the release PR](https://github.com/satishbabariya/cmod/pull/126)
- [Full diff from v0.1.0-alpha.4](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.4...v0.1.0-alpha.5)
