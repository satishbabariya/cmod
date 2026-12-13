---
title: "cmod 0.1.0-alpha.12: system libraries, frameworks and the ecosystem check"
version: "0.1.0-alpha.12"
date: 2026-12-10
summary: "A library can name the system libraries and Apple frameworks its users must link, so programs using Abseil's time or synchronization code, or protobuf, link on macOS. Every cmod-ecosystem port is now checked the way a user would use it."
---

A library can now say which system libraries and Apple frameworks the programs that use it must link ([ADR 0007](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0007-system-libraries-and-frameworks.md)). With it, a program using Abseil's time or synchronization code, or protobuf, links on macOS. Every cmod-ecosystem port is now checked the way a user would use it: `scripts/ecosystem-check.sh` and the new `Ecosystem` workflow build a program against each port, from a new project, and compare its output. That check found four ports with broken manifests (abseil, googletest, rapidjson and protobuf), all repaired in their repositories. On Windows, `cmod emit-cmake` no longer writes paths CMake cannot read.

## What's new

### System libraries and frameworks

Abseil's CMake build links CoreFoundation into everything that uses its time-zone code on Apple platforms. A cmod package had no way to say that, so a program using `absl::Mutex` and `absl::FormatDuration` linked on Linux and failed on macOS with undefined `_CFTimeZoneCopyDefault`. Every protobuf consumer failed the same way, as protobuf-lite depends on that code.

`[build] system_libs` and `[build] frameworks` now name the system libraries and Apple frameworks that whatever uses a package must link. Both may also appear in `[target.*.build]` blocks:

```toml
[build]
frameworks = ["CoreFoundation"]     # -framework CoreFoundation, on Apple targets only

[target.'cfg(target_os = "linux")'.build]
system_libs = ["dl"]                # -ldl

[target.'cfg(windows)'.build]
system_libs = ["bcrypt"]            # bcrypt.lib with MSVC, -lbcrypt otherwise
```

- Every executable, shared library and `cmod test` binary links them for the package and everything it depends on, transitively, packages with nothing to compile included. A static library passes them on to whatever links it.
- `frameworks` are linked on Apple targets only, so they can go in plain `[build]`. `system_libs` are linked on every target their table applies to, so put a platform's libraries in a `[target.'cfg(...)'.build]` block.
- Each entry must be a plain name: it starts with a letter, a digit or `_`, and holds only letters, digits and `_ . + -`. A dependency cannot pass a linker option such as `-Wl,...` or a path.
- They come after every object and archive on the link line, each once. With GNU ld they join the archives' `--start-group`, so the order in which packages name them does not matter.
- Changing either list relinks without recompiling.
- `cmod emit-cmake` exports them with `target_link_libraries(... PUBLIC ...)`, the frameworks inside `if(APPLE)`.

### The ecosystem check

`scripts/ecosystem-check.sh` takes a cmod binary and, for each program under `ecosystem/<consumer>/`:

1. creates a project with `cmod init`, with a fresh HOME;
2. adds the port with `cmod add github.com/cmod-ecosystem/<port> --branch cmod-support`;
3. builds `main.cpp`, which calls code compiled into the library, not only declared in its headers;
4. checks that the output has every line of `expected.txt`;
5. checks that a second `--locked` build compiles and links nothing.

```sh
scripts/ecosystem-check.sh target/release/cmod
```

There are 11 programs: fmt, fmt as a module (`import fmt;`), json, json as a module, spdlog, Catch2, googletest (with a gmock matcher), abseil, rapidjson, CLI11 and protobuf-lite. `ECOSYSTEM_BRANCH` uses another branch of the ports, and `ECOSYSTEM_PORTS_DIR` uses local clones as path dependencies, so a port change can be tested before it is merged.

The `Ecosystem` workflow runs the same check on Linux x86-64 with Clang 18 and on macOS arm64 with LLVM: on `main`, daily, by hand, and on pull requests that change the check.

## Upgrading

- A manifest that names `system_libs` or `frameworks` in a `[target.*.build]` block needs this version: earlier ones reject the block.
- In plain `[build]`, earlier versions ignore both keys, so a package can name a framework there without breaking anyone on an older cmod.

## Fixes

- On Windows, `cmod emit-cmake` could write a path outside the exported tree, such as a path dependency's source or a tool's directory, in the verbatim form `//?/C:/...`, which CMake cannot read. It now writes `C:/...` ([#206](https://github.com/satishbabariya/cmod/pull/206)).
- `install.sh` looks up the latest release through GitHub's API, which limits requests without a token, so it failed on shared CI machines. It now sends `GITHUB_TOKEN` when one is set, to GitHub's API only ([#205](https://github.com/satishbabariya/cmod/pull/205)).

## How it was tested

This release adds the ecosystem check to the release steps in `CONTRIBUTING.md`. Before tagging, a release build of the merged commit must pass both:

- `scripts/release-smoke.sh target/release/cmod X.Y.Z`: init, build, run, a git dependency, a workspace, tests, code generators with and without consent, and the CMake export, from empty directories with a fresh HOME;
- `scripts/ecosystem-check.sh target/release/cmod`: every cmod-ecosystem port added to a new project.

After the tag, the published binary is installed with `install.sh` and both checks run again.

For this release ([#210](https://github.com/satishbabariya/cmod/pull/210)), `release-smoke.sh` and `ecosystem-check.sh` ran on macOS with the release binary built from the release branch, and the `Ecosystem` workflow ran on that branch on Linux and macOS. The consent check moved into `scripts/generator-consent-smoke.sh`, which the MSVC CI job now runs with MSVC ([#206](https://github.com/satishbabariya/cmod/pull/206)).

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.12
- [GitHub release v0.1.0-alpha.12](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.12)
- [Full diff from v0.1.0-alpha.11](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.11...v0.1.0-alpha.12)
- [ADR 0007: system libraries and frameworks a package links](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0007-system-libraries-and-frameworks.md)
- [ecosystem/README.md](https://github.com/satishbabariya/cmod/blob/main/ecosystem/README.md)
- Pull requests: [#205](https://github.com/satishbabariya/cmod/pull/205) (`install.sh` token), [#206](https://github.com/satishbabariya/cmod/pull/206) (Windows paths in the CMake export, consent check on Windows), [#207](https://github.com/satishbabariya/cmod/pull/207) (ADR 0007), [#209](https://github.com/satishbabariya/cmod/pull/209) (ecosystem check), [#210](https://github.com/satishbabariya/cmod/pull/210) (release)
- Issues: [#22](https://github.com/satishbabariya/cmod/issues/22) (cmod-ecosystem ports), [#194](https://github.com/satishbabariya/cmod/issues/194)
