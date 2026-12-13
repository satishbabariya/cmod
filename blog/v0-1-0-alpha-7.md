---
title: "cmod 0.1.0-alpha.7: incremental builds you can trust"
version: "0.1.0-alpha.7"
date: 2026-10-01
summary: "Editing a header, a module or a dependency's module now rebuilds what depends on it. Dependencies build incrementally, unchanged links are skipped, scanning runs in parallel, and `cmod build --dry-run` shows what a build would do and why."
---

This release makes incremental builds correct, and then fast. Up to alpha.6, `cmod build` could report success while linking objects built from old inputs:

- an edited header never rebuilt anything, even with `--force`;
- a module's importers rebuilt one build late;
- a dependency's module change never reached its importers at all.

All three are fixed. With rebuilds driven by real inputs, dependencies now build incrementally, unchanged links are skipped, and scanning runs in parallel. A no-op build of a Catch2 consumer went from about 5.2 s to about 1.5 s on 4 cores. The design is recorded in [ADR 0004](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0004-track-included-headers-and-dependency-bmis.md).

## What's new

### `cmod build --dry-run`

`cmod build --dry-run` (or `-n`) prints each build step, compile or link, for the package and its dependencies, and whether it would run, with the reason:

- source changed;
- an included header changed;
- an imported module will be rebuilt;
- flags changed;
- an output is missing;
- link inputs changed.

```sh
cmod build --dry-run
cmod build -n
```

It builds nothing, writes no build state or lockfile, fetches no dependencies, and runs no hooks.

### `cmod explain` reports the build's own reasons

`cmod explain <module>` used to compare a cache key built from placeholder inputs (`compiler = "clang"`, no compiler version) and object paths that did not match the build's. It reported "cache miss" and missing outputs for every module, even one fully up to date. It now runs a dry run and shows that module's reasons.

## Changes in behaviour

### Headers and dependency modules are build inputs

The compiler now reports each translation unit's headers: `-MD` for Clang and GCC, `/sourceDependencies` for MSVC. Build state records them, and cache keys cover their contents through a per-source include manifest, as in ccache's direct mode.

- Editing a header rebuilds the files that include it. Touching a header without changing it rebuilds nothing.
- A module change rebuilds its importers in the same build. Importers used to be checked against the previous build's state.
- A change to a git, path or workspace dependency's module rebuilds the units that import it. Dependency BMIs are now inputs of the units that import them, listed as `external_imports` in `cmod plan`.

### Dependencies build incrementally, and unchanged links are skipped

Every build used to delete each git dependency's `obj/` and `pcm/` directories, then rebuild or restore all of its objects and archive them again. Every build also re-ran `ar` and the final link.

- Outputs the current plan does not produce, from deleted sources or a checkout that moved, are now pruned instead.
- A link is skipped when the objects, dependency archives and flags it would read are unchanged and its output exists.
- Pruning also stops `cmod test` from linking objects of deleted sources.
- Build state records which compiler executable and version built each object. Switching `CXX` to another installation, or upgrading one in place, rebuilds and relinks.

A no-op build of a Catch2 consumer, scanner time excluded, went from about 1.1 s to about 0.35 s.

### Module scanning runs in parallel

`clang-scan-deps` ran once per source, one at a time, on every build, for the package and for each dependency. It now runs on all cores. A no-op build of a Catch2 consumer (107 sources) went from 5.2 s to 2.3 s on 4 cores. The build plan is byte-identical.

## Upgrading

- The first build after upgrading recompiles everything. Old build state has no header lists, and cache keys changed.
- The lockfile format is unchanged.

## Fixes

- Editing a header rebuilds the files that include it. Before, `cmod build` said "up-to-date", and `cmod build --force` restored the object built with the old header from the cache, as did any other project with the same source file, through the remote cache too. Found by [#131](https://github.com/satishbabariya/cmod/pull/131).
- A module change rebuilds its importers in the same build, not the next one.
- A dependency's module change rebuilds its importers. Their cache keys change with it.
- A header saved during a build no longer hides the change from the next build. Each header version now gets its own record in build state.
- Remote cache entries that `cmod build` pushes can be restored. Their `metadata.json` was not uploaded; it is now uploaded last, after the artifacts.

## How it was tested

- The `e2e_validation`, `example_projects` and `real_projects` compile tests now also run on Linux with `clang++` on `PATH`. They used to look only for Homebrew LLVM, so the Linux E2E job skipped all of them ([#133](https://github.com/satishbabariya/cmod/pull/133)).
- The release PR ([#138](https://github.com/satishbabariya/cmod/pull/138)) records that `cargo build --locked` passes, that `cmod --version` prints `cmod 0.1.0-alpha.7`, and that each included PR merged with the full CI matrix green.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.7
- [GitHub release v0.1.0-alpha.7](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.7)
- [Full diff from v0.1.0-alpha.6](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.6...v0.1.0-alpha.7)
- [ADR 0004: track included headers and dependency BMIs](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0004-track-included-headers-and-dependency-bmis.md)
- Pull requests: [#132](https://github.com/satishbabariya/cmod/pull/132) (headers and dependency modules), [#133](https://github.com/satishbabariya/cmod/pull/133) (Linux compile tests), [#134](https://github.com/satishbabariya/cmod/pull/134) (parallel scanning), [#135](https://github.com/satishbabariya/cmod/pull/135) (incremental dependencies, link skipping), [#136](https://github.com/satishbabariya/cmod/pull/136) (`--dry-run`, `explain`), [#137](https://github.com/satishbabariya/cmod/pull/137) (header saved mid-build), [#138](https://github.com/satishbabariya/cmod/pull/138) (release)
