---
title: "cmod 0.1.0-alpha.20: workspaces that work as documented"
version: "0.1.0-alpha.20"
date: 2026-12-14
summary: "`cmod test` at a workspace root runs every member's tests, a workspace keeps one `cmod.lock`, and `cmod update` or `cmod add` at the root no longer empty it. A dependency added to `cmod.toml` by hand is resolved by the next build. The release gate now builds the previous release's project and runs every command beta promises."
---

[ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md) lists 29 commands that cmod's first beta promises. Until this release, the release gate ran 11 of them. It now runs all 29, in the way a new user would run them. Running them found several bugs in workspaces, and this release fixes them.

## What's fixed

### `cmod test` at a workspace root

In a workspace made with `cmod init`, `cmod test` at the root failed every member's test ([#247](https://github.com/satishbabariya/cmod/issues/247)):

```
error: …/core/tests/main.cpp:3:8: fatal error: module 'local.core' not found
```

A workspace build writes each member's output under the root, in `build/<profile>/<member>/`. The tests looked in the member's own `build/` instead, which the workspace build never writes. Each member's tests now use what the workspace build made:

- the member's own modules;
- the modules of the members it depends on, without their `main`;
- the workspace's git dependencies.

```
     Summary workspace test results:
               core: 1 passed, 0 failed (0.28s) [ok]
               app: 1 passed, 0 failed (0.36s) [ok]
```

### One lockfile for a workspace

A workspace's members share the `cmod.lock` at its root. Several commands did not keep it that way ([#269](https://github.com/satishbabariya/cmod/issues/269)):

- **`cmod update` and `cmod add` at the root resolved only the root's own dependencies.** The members' dependencies were dropped from `cmod.lock`, and the next build failed. Both now resolve the whole workspace.
- **`cmod add`, `remove`, `update` and `resolve` run inside a member wrote a lockfile of the member's own.** The root's lockfile went stale, and the next build at the root failed. They now change the workspace's `cmod.lock`, and run as if from its root.
  - cmod finds the workspace as Cargo does: the nearest directory above the member whose `cmod.toml` has a `[workspace]` that lists it.
  - It uses only that workspace's lockfile, never its hooks.
  - It ignores a `cmod.toml` that is a link, that another user owns, or whose directory others can write to.
- **A workspace build whose root declared no dependency of its own wrote no lockfile.** A member's git dependency was never fetched. The build now locks every member's dependencies. It also locks the root's own `[dependencies]`, which the build gives every member but `cmod resolve` left out.

`cmod build`, `test` and `run` started inside a member still build it on its own, with a lockfile of its own. That is [#271](https://github.com/satishbabariya/cmod/issues/271).

### A dependency added by hand

When you added a dependency to `cmod.toml` by hand after `cmod.lock` existed, the build used the lockfile as it was. It then failed to compile, saying a header or module was not found. Now the build notices that the lockfile lacks the dependency, and resolves again first, as `cmod resolve` would:

```
   Resolving dependencies cmod.lock lacks
    Resolved 2 dependencies
```

The resolve keeps the commits `cmod.lock` already pins. It also keeps entries locked for other `--features`, so switching features does not rewrite the lock each time. `--locked` still fails with "lockfile is outdated". `--offline` and `--dry-run` only warn, and build with the lockfile as it is.

### `cmod fmt` with Homebrew's LLVM

Homebrew's LLVM is not on `PATH`. `cmod build` found its compiler there, but `cmod fmt` failed with "compiler not found: clang-format". It now uses the clang-format beside the compiler when none is on `PATH`.

## Changes in behaviour

- **A build may write `cmod.lock` where it did not before:**
  - in a workspace whose root declares no dependency of its own;
  - when `cmod.toml` declares a dependency the lockfile lacks.
  
  A workspace whose members depend only on each other by path still builds with `--locked` and no lockfile.
- **A member no longer gets a `cmod.lock` of its own from `cmod add`, `remove`, `update` or `resolve`.** One written by an earlier release is left in place. Delete it once the workspace's `cmod.lock` has what you need.

## The release gate

Two of the nine beta criteria in ADR 0010 now have their checks, and both run before every release ([#242](https://github.com/satishbabariya/cmod/issues/242)):

- **B2: upgrading keeps a project building** ([#267](https://github.com/satishbabariya/cmod/pull/267)).
  - `scripts/release-smoke.sh` installs the previous release with `install.sh`, and uses it to make a project with the json port and build it.
  - The new binary then builds the project `--locked`, and again without it. `cmod.lock` and `cmod.toml` must come out byte for byte as the old release left them.
  - `crates/cmod-core/tests/upgrade.rs` loads a manifest and lockfile written by each published release (0.1.0-alpha.18 and alpha.19 so far), and writes the lockfile back unchanged.
- **B3: every promised command runs on the release binary** ([#268](https://github.com/satishbabariya/cmod/pull/268)).
  - The smoke script now also runs `remove`, `resolve`, `update`, `clean`, `tidy`, `vendor`, `plan`, `explain`, `graph`, `check`, `status`, `toolchain`, `workspace`, `fmt`, `lint` and `cache status`/`clean`/`gc`.
  - It makes an offline build from `vendor/`, and runs `cmod test` in a workspace made with `cmod init`.
  - A test reads ADR 0010's list of commands and fails if the script stops running one.

## How it was tested

- **New tests.**
  - End-to-end tests cover workspace tests that import their own and other members' modules.
  - They check that a workspace build locks the members' and the root's dependencies, and that a path-only workspace builds `--locked`.
  - They run `add`, `remove`, `update` and `resolve` in a member, and at the root, against the workspace's lockfile.
  - They check that a dependency added by hand is resolved, and that a dry run leaves the lockfile as it is.
  - Unit tests cover how a member finds its workspace.
- **Two independent reviews of the changes.** They found a path dependency resolved from the wrong directory, a dry run that could write the lockfile, and lockfile churn when switching features. All three were fixed before merging.
- **The release gate:**
  - `scripts/release-smoke.sh`, now with the B2 and B3 steps, and `scripts/import-std-smoke.sh`;
  - `scripts/ecosystem-check.sh`, and the `Ecosystem` workflow on Linux, macOS and Windows (MSVC);
  - the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS.

  Each step ran on the release commit, and the smoke and ecosystem checks ran again on the published binary.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.20](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.20)
- [ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md) and its tracking issue, [#242](https://github.com/satishbabariya/cmod/issues/242)
- [#267: check an upgrade from the previous release](https://github.com/satishbabariya/cmod/pull/267)
- [#268: run every promised command in the release gate, and fix workspace tests](https://github.com/satishbabariya/cmod/pull/268)
- [#270: one lockfile per workspace; a build resolves what cmod.lock lacks](https://github.com/satishbabariya/cmod/pull/270)
