---
title: "cmod 0.1.0-alpha.8: GCC builds and the tools around the build"
version: "0.1.0-alpha.8"
date: 2026-10-02
summary: "GCC 14+ packages scan imports with g++, build completely the first time and link as shared libraries. `cmod test` compiles only changed tests, in parallel, `clang-scan-deps` runs and is cached, and `cmod compile-commands` entries compile, in workspaces too."
---

GCC and the tools around the build catch up with the build itself. GCC 14+ packages now find their imports the way the compiler does, build completely the first time, and link as shared libraries. `cmod test` compiles only the tests that changed, in parallel. `clang-scan-deps` runs for the first time, with its results cached. `cmod compile-commands` entries compile, in workspaces too. `cmod tidy --apply` no longer deletes dependencies that are in use, and a failed build reports the module that failed, or the real import cycle, instead of a cascade of errors.

## What's new

### `cmod test` compiles only the tests that changed

Every run of `cmod test` used to compile and link every test binary again, one after another, even when nothing had changed. With a framework like Catch2, each run paid for every test's full compile.

A test is now compiled again only when one of these changed:

- its source;
- a header it includes;
- the package's BMIs and objects;
- the compile command.

The state is recorded in `.cmod-test-state.json`, and the compiles run `--jobs` at a time. `cmod -v test` prints `Fresh` for the tests it skipped.

```sh
cmod -v test
```

### GCC 14+ builds

- **Imports are found the way the compiler sees them.** GCC packages' imports used to be read from the source text, so an `import` inside `#if 0`, or behind a macro from a header, still counted. That could add a false `circular dependency detected` error or a wrong build order. GCC 14+ packages are now scanned by `g++ -fdeps-format=p1689r5` with the package's flags. The results are cached with the headers each scan read, as for Clang.
- **A build is complete the first time.** g++ lists the module mapper cmod writes among the files it read. Linux records file times from a coarse clock, so cmod usually discarded the header list as possibly read mid-change, and most GCC units were neither recorded nor cached on their first compile. The next build compiled them all again: 6 s instead of 0.25 s for an fmt consumer. The mapper and the CMIs g++ lists are no longer counted as headers.
- **Shared libraries link.** Nothing was compiled as position-independent code, and GCC as distributions build it emits PIE objects by default. A `shared-lib` package that referred to data such as `std::cout` failed with "recompile with -fPIC", including the `shared-lib` example. Shared libraries, and the dependencies linked into them, are now compiled with `-fPIC` on Clang and GCC (not for MSVC or Windows targets).

### `clang-scan-deps` runs, and its results are cached

Every scan used to run `clang-scan-deps -- <source> -std=c++20`, which takes the source for the compiler, finds no input and crashes. cmod then fell back to reading `import` lines from the source text. The scanner never ran successfully, and still cost every build one crashing process per source: 1.2 s of a 1.7 s no-op build of a Catch2 consumer.

It now runs with the compiler and the package's compile flags, so an `import` inside `#if 0` no longer counts. Each source's result is cached with the headers the scan read, in `.cmod-scan-state.json`. The same no-op build takes 0.6 s.

### `cmod compile-commands` entries compile

The compilation database is what clangd and other IDE tools build from, and for many packages its entries did not compile:

- a partition re-exported by an interface (`export import :part;`) was never resolved;
- path dependencies' BMIs were never passed;
- a unit importing a module got only that module's BMI, not those it re-exports;
- its own copy of the compiler setup missed the `include/` directory, `[build] optimization` and LTO.

It now uses the build's graph and compiler setup. It passes path and git dependencies' BMIs and include directories, and every interface a unit depends on transitively.

At a workspace root, `cmod compile-commands` used to warn "no source files" and write nothing. It now writes one database with every member's entries, each with the member's flags and include directories and the BMIs of the members it depends on.

## Upgrading

- The first build after upgrading scans every source again, because scan results are now keyed on the scanner's full command line.
- Shared libraries, and the dependencies built for them, recompile once with `-fPIC`.
- Manifest, lockfile and cache formats are unchanged.

## Fixes

- `cmod tidy --apply` no longer deletes dependencies in use. It only looked for `import`s of a module named after the dependency, so a dependency used through its headers (`#include <fmt/format.h>`) or through a module with another name (`import nlohmann.json;`) was removed from `cmod.toml`. It did so for all five real-world consumers CI builds. Tidy now also matches the modules a dependency's interfaces declare and the headers in its include directories. A git dependency that is not checked out is reported as unchecked and kept.
- No more "argument unused during compilation" warnings from Clang when an interface's PCM is compiled to an object.
- A module that fails to compile stops the build there. Its importers are no longer scheduled, so the real error is not buried under one "module not found" per importer.
- A circular-import error names the cycle itself (`local.demo -> local.extra -> local.demo`), not every module that could not be ordered. A workspace path-dependency cycle names its members.
- Tests with the same file name in different directories (`tests/a/check.cpp`, `tests/b/check.cpp`) get distinct binaries and are reported by relative path.
- A no-op workspace build no longer relinks. Link inputs were collected in hash-set order, which changed from run to run; they are now sorted, so the member's binary is also reproducible.
- `cmod build --dry-run` no longer reports path dependencies as "not checked out at the locked commit".

## How it was tested

The release PR ([#147](https://github.com/satishbabariya/cmod/pull/147)) records:

- `cargo test`: 973 passed;
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` clean;
- `cmod --version` prints `cmod 0.1.0-alpha.8`;
- every PR in the release merged with all 21 CI checks green.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.8
- [GitHub release v0.1.0-alpha.8](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.8)
- [Full diff from v0.1.0-alpha.7](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.7...v0.1.0-alpha.8)
- Pull requests: [#139](https://github.com/satishbabariya/cmod/pull/139) (workspace relinks, dry run and path dependencies), [#140](https://github.com/satishbabariya/cmod/pull/140) (`cmod test`), [#141](https://github.com/satishbabariya/cmod/pull/141) (`clang-scan-deps`), [#142](https://github.com/satishbabariya/cmod/pull/142) (compile-commands entries), [#143](https://github.com/satishbabariya/cmod/pull/143) (compile-commands in workspaces), [#144](https://github.com/satishbabariya/cmod/pull/144) (GCC scanning, first builds), [#145](https://github.com/satishbabariya/cmod/pull/145) (build failures, `-fPIC`), [#146](https://github.com/satishbabariya/cmod/pull/146) (`tidy`, Clang warnings), [#147](https://github.com/satishbabariya/cmod/pull/147) (release)
