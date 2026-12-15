---
title: "cmod 0.1.0-beta.1: a project you start today keeps building"
version: "0.1.0-beta.1"
date: 2026-12-15
summary: "The first beta. A cmod.toml and cmod.lock this release accepts keep their meaning in every later beta, breaking changes warn for a release first, and experimental features say so. A workspace member built from the root gets only its own git packages, and the language server reads a member's dependencies from the workspace's lockfile."
---

Until now every cmod release was an alpha, and an alpha promises nothing from one release to the next. This is the first beta. A beta makes three promises, from now until 0.1.0 ([ADR 0010, section 1](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md)).

## What beta promises

- **The formats stay readable.** A `cmod.toml` and a `cmod.lock` this release accepts are accepted, with the same meaning, by every later beta. If a change cannot keep that, it bumps the lockfile's `version` or the manifest's format. An older cmod then says it needs a newer release instead of guessing.
- **Breaking changes are announced first.** A change to a promised command or manifest key that would break a project that builds today is a warning for at least one release before it is an error. The release notes name it.
- **Experimental features carry no promise.** `cmod --help` labels them "(experimental)", running one prints a line saying so, and they may change in any release.

The promise covers 29 commands:
- `init`, `add`, `remove`, `resolve`, `update`;
- `build`, `test`, `run`, `clean`;
- `deps`, `tidy`, `vendor`, `plan`, `explain`, `graph`;
- `compile-commands`, `emit-cmake`, `check`, `status`, `toolchain`, `workspace`;
- `fmt`, `lint`, `audit`, `sbom`, `verify`;
- the local cache: `cache status`, `cache clean` and `cache gc`.

It also covers the global flags and every manifest key except those that configure an experimental feature.

The toolchains it covers are those a release gate runs on every release:
- Clang 18 or later on Linux x86-64;
- Homebrew LLVM on macOS arm64;
- GCC 14 or later on Linux x86-64 (`import std;` needs GCC 15);
- Visual Studio's MSVC on Windows x86-64.

The other published binaries are there as they are, outside the promise, until a gate runs them.

## How the promise is kept

Each promise has a check that runs before every release, so it is not only a statement. The [tracking issue](https://github.com/satishbabariya/cmod/issues/242) lists all nine, and each has been met since 0.1.0-alpha.22. Before a release is tagged:

- **An older cmod refuses a newer format.** A `cmod.lock` with a newer `version`, or a key cmod does not know, is an error that names this cmod's version. So is an unknown key in `cmod.toml`, with the nearest known key suggested.
- **An upgrade keeps a project building.** The release smoke test installs the previous release, makes a project with a git dependency, and builds it `--locked` with the new binary. `cmod.toml` and `cmod.lock` must stay byte for byte. Each release also adds the files it writes to the test suite's upgrade fixtures, and every later cmod must load them unchanged.
- **Every promised command runs on the release binary**, in a fresh project and in a workspace.
- **Real projects build.** Every [cmod-ecosystem](https://github.com/cmod-ecosystem) port is used from a new project, under Clang, GCC 14 and MSVC. A slice of LLVM (llvm-tblgen, llvm-as, opt and FileCheck) is built with cmod and checked against CMake's build on Windows, Linux and macOS.
- **The release notes are the CHANGELOG**, behaviour changes first, and the guide documents every promised command and key.

After the tag, the same checks run again, this time on the binary `install.sh` downloads.

## Changes in behaviour

### A workspace member gets only its own git packages

`cmod build`, `cmod test` and `cmod compile-commands` at a workspace root used to give every member every git package in the workspace's `cmod.lock` ([#278](https://github.com/satishbabariya/cmod/issues/278)). That meant include directories, objects, linked libraries and public defines. A member compiled with the defines of a package only its sibling declared, and linked that package.

Each member now gets the packages its own dependencies reach, with those of the members it depends on. A build inside the member always worked this way, so a member now compiles the same from the root as from its own directory. The packages are still built once for the whole workspace.

**If a member compiled only because a sibling's package reached it, declare that package in the member's `cmod.toml`.**

## What's fixed

### The language server finds a member's lockfile

Since 0.1.0-alpha.21 a workspace has one `cmod.lock`, at its root ([#275](https://github.com/satishbabariya/cmod/issues/275)). `cmod lsp` (experimental) still read a `cmod.lock` in the opened member, so completions showed a dependency without its version and repository, or with an old lockfile's. It now finds the member's workspace as every `cmod` command does, with the same checks on whose `cmod.toml` it trusts.

## Install

```bash
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --version v0.1.0-beta.1
```

The full list of changes is in the [changelog](/changelog).
