---
title: "cmod 0.1.0-alpha.3: remote cache fixes and compiler backend groundwork"
version: "0.1.0-alpha.3"
date: 2026-07-16
summary: "The `[cache]` settings now take effect, `cmod cache push` reports failures and works on Windows, and test discovery and `cmod vendor --sync` are fixed. `cmod cache export` and the JSON and JUnit test reports change shape, and the build now runs through a compiler backend interface."
---

cmod 0.1.0-alpha.3 closes the v0.1.0-alpha.3 milestone ([#36](https://github.com/satishbabariya/cmod/issues/36)): the bugs left over from the alpha.2 audit, a remote cache that works end to end, and a compiler backend interface for GCC and MSVC support to build on. It also clears 11 Dependabot security alerts.

## What's new

### `[cache]` settings that take effect

`auth_token_env`, `timeout` and `retries` were documented and parsed, but no HTTP client used them. Now `cmod build`, `cmod cache push` and `cmod cache pull` all build their remote-cache client the same way, with these settings. ([#63](https://github.com/satishbabariya/cmod/pull/63), [#45](https://github.com/satishbabariya/cmod/issues/45))

```toml
[cache]
shared_url = "https://cache.example.com"
auth_token_env = "CMOD_CACHE_AUTH_TOKEN"   # the environment variable that holds the token
timeout = 30                               # seconds per request
retries = 3
```

When `auth_token_env` is set, every request carries `Authorization: Bearer <token>`. The token stays in the environment, never in `cmod.toml`.

### A guide to running a cache server

`docs/guide/remote-cache.md` specifies the protocol (HEAD, GET and PUT) and gives recipes tested against real servers in Docker: nginx for a read-write cache, Caddy for a read-only one, and a Python standard-library server for development. ([#61](https://github.com/satishbabariya/cmod/pull/61))

### `cmod workspace add --scaffold`

`--scaffold` says that the member is new. The command fails if the directory already exists, so a script cannot register an existing directory by accident. Without the flag, the command behaves as before. ([#58](https://github.com/satishbabariya/cmod/pull/58))

```sh
cmod workspace add core --scaffold
```

### A compiler backend interface

The build now creates its compiler through `make_backend(Compiler, &BackendConfig)` and works only with `dyn CompilerBackend`. `BuildRunner` and `compile_commands` go through it. `compile_commands.json` now records the resolved compiler path rather than a literal `clang++`. An `MsvcBackend` skeleton maps MSVC flags and names BMIs `.ifc` through the new `bmi_extension()`, but does not compile yet. ([#66](https://github.com/satishbabariya/cmod/pull/66), [#67](https://github.com/satishbabariya/cmod/pull/67))

### For contributors

- `.githooks/` runs `cargo fmt` before a commit and `cargo clippy` before a push. Turn it on with `git config core.hooksPath .githooks`. ([#68](https://github.com/satishbabariya/cmod/pull/68))
- CI checks `--target` with a triple that is not the host's, through plan generation and the emitted flags, on every leg and in its own job. ([#70](https://github.com/satishbabariya/cmod/pull/70))
- CONTRIBUTING describes the commit conventions, the CI jobs, the release process and the eight crates. ([#69](https://github.com/satishbabariya/cmod/pull/69))

## Changes in behaviour

- **`cmod cache export` takes three positional arguments**: `cmod cache export <MODULE> <KEY> <OUTPUT>`. The `-o`/`--output` flag is gone, to match `cmod cache inspect`. Scripts that pass `-o` get an error. ([#57](https://github.com/satishbabariya/cmod/pull/57))
- **`cmod test --format json` and `--format junit` changed shape.** In JSON, `summary` gains `total` and `success`, `failed` no longer counts timeouts twice, and compile failures carry their reason. In JUnit, the suite element gains the `failures`, `errors`, `skipped` and `time` attributes that Jenkins and GitLab read, timeouts and compile failures are `<error>` elements, test cases gain `classname`, and control characters such as ANSI escapes are removed so the XML is valid. Tools that parse the old shapes need a one-time update. ([#60](https://github.com/satishbabariya/cmod/pull/60))
- **`[toolchain] compiler = "gcc"` and `"msvc"` stop with an error** that says the backend is not implemented. Before, cmod ignored the setting and built with Clang. Remove the line or set `"clang"`. ([#66](https://github.com/satishbabariya/cmod/pull/66))
- **Cache keys cover the full compiler configuration.** The LTO mode, the optimization level and the sysroot were missing from the key, so changing one of them could reuse a stale artifact. The first build after upgrading misses the cache once. ([#66](https://github.com/satishbabariya/cmod/pull/66))
- **Remote-cache downloads are atomic.** An artifact downloads to a `.part` file and is renamed into place, so an interrupted transfer cannot leave a broken entry. ([#63](https://github.com/satishbabariya/cmod/pull/63))
- **Building cmod from source needs Rust 1.80**, up from 1.74, because of the openssl security fix. ([#37](https://github.com/satishbabariya/cmod/pull/37))

## Fixes

- `cmod vendor --sync` can run a second time. It reuses the existing clones (fetch, then hard reset to the locked commit) instead of failing with "exists and is not an empty directory". ([#55](https://github.com/satishbabariya/cmod/pull/55), [#38](https://github.com/satishbabariya/cmod/issues/38))
- `[test] test_patterns` such as `["tests/**/*.cpp"]` match. The globs are now also matched against paths relative to the project root, so these projects stop reporting "No tests found". ([#56](https://github.com/satishbabariya/cmod/pull/56), [#39](https://github.com/satishbabariya/cmod/issues/39))
- `cmod cache push` counts and reports upload failures, and exits non-zero when nothing uploads. Before, every artifact was counted as pushed. ([#61](https://github.com/satishbabariya/cmod/pull/61))
- `cmod cache push` uploads from Windows. It split paths on `/` and uploaded nothing there. ([#61](https://github.com/satishbabariya/cmod/pull/61))
- `cmod graph` at a workspace root explains that graphs are per member and lists the members, instead of "no source files found". ([#59](https://github.com/satishbabariya/cmod/pull/59), [#42](https://github.com/satishbabariya/cmod/issues/42))

## Security

All 11 open Dependabot alerts are resolved: `openssl` 0.10.75 to 0.10.80 (eight alerts, five of them high) and `rustls-webpki` 0.103.10 to 0.103.13 (three alerts, among them a panic on CRL parsing). ([#37](https://github.com/satishbabariya/cmod/pull/37))

## Documentation

- `docs/guide/toolchains.md` gives the order cmod uses to find the compiler: `CXX` and `SCAN_DEPS`, then `PATH`, then the literal name. It also notes that Apple's Xcode `clang++` cannot build modules the way cmod drives them, and how to point cmod at a Homebrew LLVM instead. ([#64](https://github.com/satishbabariya/cmod/pull/64))
- Decision documents: a recommendation not to publish cmod's crates to crates.io for now, because the `cmod` and `cmod-core` names belong to an unrelated project ([#65](https://github.com/satishbabariya/cmod/pull/65)); a phased plan for the `cmod search` index ([#71](https://github.com/satishbabariya/cmod/pull/71)); and `editors/vscode/PUBLISHING.md`, the runbook for publishing the VS Code extension ([#72](https://github.com/satishbabariya/cmod/pull/72)).

## How it was tested

The workspace test suite passed with 857 tests, up from 828 in alpha.2, and clippy 1.97 was clean.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.3](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.3)
- [#36, the alpha.3 scope issue](https://github.com/satishbabariya/cmod/issues/36)
- [Remote cache guide](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.3/docs/guide/remote-cache.md)
- [#73, the release PR](https://github.com/satishbabariya/cmod/pull/73)
- [Full diff from v0.1.0-alpha.2](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.2...v0.1.0-alpha.3)
