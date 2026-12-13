---
title: "cmod 0.1.0-alpha.4: GCC and MSVC backends, a live registry, the VS Code extension"
version: "0.1.0-alpha.4"
date: 2026-07-22
summary: "`compiler = \"gcc\"` (GCC 14+) and `compiler = \"msvc\"` (VS 2022) now build modules, `cmod search` returns results from a live registry index, and the VS Code extension has its first release. `cmod add` accepts full URLs and `cmod publish` pushes what it publishes."
---

cmod 0.1.0-alpha.4 closes the v0.1.0-alpha.4 milestone ([#74](https://github.com/satishbabariya/cmod/issues/74)). Clang, GCC 14+ and MSVC from Visual Studio 2022 all build C++20 modules, each with its own end-to-end CI job. The module registry index exists, and the VS Code extension shipped as `vscode-v0.1.0`.

## What's new

### GCC backend (GCC 14+)

`compiler = "gcc"` builds modules with `-fmodules-ts`. A module mapper places each compiled module interface as a `.gcm` file, and `g++ -fdeps-format=p1689r5` scans dependencies, read by the same parser as the Clang path. cmod runs `$CXX` if it is set, otherwise the `g++` on `PATH`. ([#82](https://github.com/satishbabariya/cmod/pull/82), [#76](https://github.com/satishbabariya/cmod/issues/76))

```toml
[toolchain]
compiler = "gcc"
cxx_standard = "20"
```

```sh
CXX=g++-14 cmod build
```

### MSVC backend (Visual Studio 2022)

`compiler = "msvc"` compiles interfaces with `/interface /TP` and `/ifcOutput`, writes `.ifc` BMIs, passes dependencies with `/reference`, scans with `cl /scanDependencies`, and links with `lib.exe` and `link.exe`. The linker and archiver are found next to `cl.exe`, so the coreutils `link` in Git Bash cannot be picked up by mistake. Run cmod from a Visual Studio developer environment. Outside one, the error says to run vcvars. ([#86](https://github.com/satishbabariya/cmod/pull/86), [#77](https://github.com/satishbabariya/cmod/issues/77), [#48](https://github.com/satishbabariya/cmod/issues/48))

Each backend's BMI extension (`.pcm`, `.gcm` or `.ifc`) now flows through the build plan. Clang output paths are unchanged. ([#81](https://github.com/satishbabariya/cmod/pull/81))

### A live registry index

[`cmod-registry/index`](https://github.com/cmod-registry/index) now exists at the URL cmod has always used by default. It lists the nine cmod-ecosystem ports, so `cmod search` returns real results, both online and from the offline cache. ([#78](https://github.com/satishbabariya/cmod/issues/78))

```sh
cmod search fmt
cmod search json --offline   # the cached copy of the index
```

### VS Code extension 0.1.0

The extension's first release is on the [vscode-v0.1.0](https://github.com/satishbabariya/cmod/releases/tag/vscode-v0.1.0) release page: seven platform VSIX files (Linux x64 and arm64, Alpine x64, macOS x64 and arm64, Windows x64 and arm64), each with a bundled cmod binary, and one universal VSIX. The extension runs `cmod lsp`, adds build, test, run, format and lint commands, a dependencies view and a module graph view. It is not on the Marketplace yet. That waits on the publisher account ([#52](https://github.com/satishbabariya/cmod/issues/52)). The release workflow needed three fixes on its first run: a committed `package-lock.json`, a real `cmod.binaryVersion` pin, and the right archive names. ([#89](https://github.com/satishbabariya/cmod/pull/89), [#92](https://github.com/satishbabariya/cmod/pull/92), [#93](https://github.com/satishbabariya/cmod/pull/93))

### Verified remote-cache restores

A download from the remote cache is checked against the hashes in the entry's metadata. A file left truncated on the server by an interrupted upload counts as a miss. It is never used and never stored locally. `docs/plan-remote-cache-resilience.md` plans resumable transfers. ([#85](https://github.com/satishbabariya/cmod/pull/85), [#62](https://github.com/satishbabariya/cmod/issues/62))

## Upgrading

- **`compiler = "gcc"` and `"msvc"` now build.** In alpha.3 these settings stopped with a not-implemented error. Before that, cmod ignored them and used Clang.
- **`cmod add` accepts a full URL.** `cmod add https://github.com/owner/repo`, pasted from a browser, failed with a doubled scheme. It is now stored as the bare key `github.com/owner/repo`. ([#84](https://github.com/satishbabariya/cmod/pull/84))
- **`cmod publish` with `[publish] registry` pushes.** It used to edit a local clone of the index and never push, so each publication was lost on the next pull. It now commits and pushes, using your Git credential helper. Publishing needs write access to the registry repository and fails with an error without it. ([#88](https://github.com/satishbabariya/cmod/pull/88))

The manifest, lockfile and cache formats did not change, and cache entries from alpha.3 stay valid.

## Fixes

- `cmod publish` publishes to the registry remote instead of a local clone. ([#88](https://github.com/satishbabariya/cmod/pull/88))
- `cmod add https://github.com/owner/repo` resolves. ([#84](https://github.com/satishbabariya/cmod/pull/84))
- The cmod-ecosystem spdlog port builds again. Its build settings had been lost to a regenerated manifest, which broke every consumer. ([cmod-ecosystem/spdlog@eda53d1](https://github.com/cmod-ecosystem/spdlog/commit/eda53d1))
- The VS Code extension's npm dependencies have no `npm audit` findings: the 22 that appeared when the lockfile was committed are resolved. ([#94](https://github.com/satishbabariya/cmod/pull/94))
- Windows CI: 1,270 stale per-branch caches had filled the 10 GB Actions quota and evicted the Windows caches. Caches now save only on `main`, and Windows legs run in about two minutes. ([#83](https://github.com/satishbabariya/cmod/pull/83), [#80](https://github.com/satishbabariya/cmod/issues/80))

## Known gaps

Later releases found and fixed three gaps in the GCC backend as it shipped here:

- `cmod test` built test binaries with a Clang command line, so no test compiled under `compiler = "gcc"`. Fixed in [0.1.0-alpha.5](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.5).
- Git and path dependencies were built with the compiler in their own `[toolchain]`, which is `clang` for every cmod-ecosystem port. Fixed in [0.1.0-alpha.6](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.6).
- A dependency's BMI was looked up only as `.pcm`, so `import` of a dependency's module failed under GCC. Fixed in [0.1.0-alpha.6](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.6).

## How it was tested

- New CI jobs build and run a module project on every PR: `GCC backend (ubuntu, g++-14)` and `MSVC backend (windows, VS2022)`.
- The real-world sweep was run again against `main`: fmt, nlohmann/json, spdlog and Catch2 all built, after the `cmod add` and spdlog fixes. ([#22](https://github.com/satishbabariya/cmod/issues/22))
- The workspace test suite passed with 873 tests, up from 857 in alpha.3.

The release PR merged on 2026-07-19, the date in the CHANGELOG. The macOS x86_64 build then failed on its runner pool, so [#96](https://github.com/satishbabariya/cmod/pull/96) moved it to the arm64 runner, cross-compiling, and the tag was moved to include that fix on 2026-07-22.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.4](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.4)
- [Release vscode-v0.1.0](https://github.com/satishbabariya/cmod/releases/tag/vscode-v0.1.0)
- [Release notes in RELEASE.md](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.4/RELEASE.md)
- [#74, the alpha.4 scope issue](https://github.com/satishbabariya/cmod/issues/74)
- [#95, the release PR](https://github.com/satishbabariya/cmod/pull/95)
- [Toolchains guide](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.4/docs/guide/toolchains.md)
- [Full diff from v0.1.0-alpha.3](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.3...v0.1.0-alpha.4)
