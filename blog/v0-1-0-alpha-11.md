---
title: "cmod 0.1.0-alpha.11: path dependencies of path dependencies"
version: "0.1.0-alpha.11"
date: 2026-12-09
summary: "A binary now links and searches its path dependencies' own path dependencies, and each package is built once per build. A cached module interface is no longer shared between copies of a package in different directories."
---

Path dependencies now work the way libraries that depend on libraries do. A binary links and searches its path dependencies' own path dependencies, transitively. A package reached through several dependencies is built once per build, so a build with nothing to do does nothing. On the port of LLVM's `llvm-tblgen` ([cmod-ecosystem/llvm-tblgen](https://github.com/cmod-ecosystem/llvm-tblgen)), a clean build went from 2363 compiles to 416, and a no-op build from minutes to seconds. A cached module interface is no longer shared between copies of a package in different directories.

## What's new

### Transitive path dependencies

Take `app`, which uses `mid` by path, which uses `leaf` by path:

In `app/cmod.toml`:

```toml
[dependencies]
mid = { path = "../mid" }
```

In `mid/cmod.toml`:

```toml
[dependencies]
leaf = { path = "../leaf" }
```

`app` linked and searched only its direct path dependencies. It failed to link `leaf`'s symbols, and could not include a header of `mid` that includes one of `leaf`. A path dependency now passes on its own path dependencies' archives, BMIs and include directories, transitively, after its own.

### Each package is built once

A path dependency's directory is now resolved to one spelling, with links and `..` resolved. Each package is built at most once per build and configuration.

Before, a package reached by two spellings (`app/../leaf` and `app/../mid/../leaf`) was compiled once per spelling into the same build directory. Each spelling's build state replaced the other's, so no build was a no-op. In the llvm-tblgen port, a no-op build of a consumer took about 8 minutes, relinking 56 archives.

## Upgrading

- Path dependencies of path dependencies are now linked into binaries and their include directories searched. A manifest that listed them directly to work around this still builds; the extra entries can go.
- Module interfaces cached by earlier versions are not found, and are compiled once again.

## Fixes

- A binary links and includes its path dependencies' own path dependencies ([#201](https://github.com/satishbabariya/cmod/pull/201)).
- A path dependency reached by two path spellings is compiled once, into one build directory, with one build state ([#201](https://github.com/satishbabariya/cmod/pull/201)).
- A header-only package that is a path dependency of itself, through others, is skipped where it recurs ([#201](https://github.com/satishbabariya/cmod/pull/201)).
- A module interface's BMI is no longer restored from the artifact cache for a copy of its source in another directory. Importers then opened the first copy's source, and failed once it was gone. The cache key now holds the source's path ([#202](https://github.com/satishbabariya/cmod/pull/202)).
- `cmod build` of a header-only library, one with no sources that exports or generates headers, finishes after generating its headers instead of failing ([#203](https://github.com/satishbabariya/cmod/pull/203)).
- The note on assembly files no `assembly` pattern lists no longer names files `[build] exclude` removes ([#203](https://github.com/satishbabariya/cmod/pull/203)).
- The configuration guide said a fetched build tool is refused. It runs once `[security] build_tools` lists it ([#203](https://github.com/satishbabariya/cmod/pull/203)).

## How it was tested

The release PR ([#204](https://github.com/satishbabariya/cmod/pull/204)) records:

- `scripts/release-smoke.sh` ran on the release binary, in CI on Linux and macOS, and locally;
- the llvm-tblgen port was checked from a fresh clone (`cmod/check.sh`), and as a git consumer.

The two new end-to-end tests from [#201](https://github.com/satishbabariya/cmod/pull/201) check that `app -> mid -> leaf` prints 42, and that a package reached twice compiles once, with a second `--no-cache` build compiling and linking nothing.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.11
- [GitHub release v0.1.0-alpha.11](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.11)
- [Full diff from v0.1.0-alpha.10](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.10...v0.1.0-alpha.11)
- [cmod-ecosystem/llvm-tblgen](https://github.com/cmod-ecosystem/llvm-tblgen)
- Pull requests: [#201](https://github.com/satishbabariya/cmod/pull/201) (transitive path dependencies, one build per package), [#202](https://github.com/satishbabariya/cmod/pull/202) (module interface cache key), [#203](https://github.com/satishbabariya/cmod/pull/203) (header-only root, assembly note, guide), [#204](https://github.com/satishbabariya/cmod/pull/204) (release)
- Tracking issue for the ecosystem ports: [#22](https://github.com/satishbabariya/cmod/issues/22)
