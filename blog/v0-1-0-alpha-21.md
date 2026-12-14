---
title: "cmod 0.1.0-alpha.21: dev-dependencies, and one lockfile for every command in a workspace"
version: "0.1.0-alpha.21"
date: 2026-12-14
summary: "`[dev-dependencies]` now work: they are locked, built for `cmod test`, and kept out of your package and of the packages that use it. Every command run inside a workspace member uses the workspace's `cmod.lock`. A git dependency no longer gets the public settings of a package it declares only for another platform."
---

This release finishes the lockfile group of [ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md)'s work before beta. The lockfile format does not change: a `cmod.lock` that 0.1.0-alpha.20 wrote is read as it is.

## `[dev-dependencies]`

cmod used to read `[dev-dependencies]` and ignore it ([#256](https://github.com/satishbabariya/cmod/issues/256)). A test framework had to go under `[dependencies]`. There it was built with your package and linked into its programs. Every package that depended on yours also resolved it.

Dev-dependencies now do what the name says:

```toml
[dev-dependencies]
"github.com/cmod-ecosystem/googletest" = { branch = "cmod-support" }
```

- **Locked.** `cmod resolve`, `add` and `update` lock them in `cmod.lock` with the rest of the graph, and `--locked` checks that they are there.
- **Tests only.** `cmod test` builds them after your package. Each test gets their modules, headers, `public_defines` and `public_flags`, and links their libraries.
- **Never in your package.** `cmod build` and `cmod run` never build them, and your own sources never see their headers or defines.
- **Not passed on.** A package that depends on yours does not resolve your dev-dependencies.
- **Marked in the SBOM.** `cmod sbom` lists them with `scope: excluded`, as it does tools.

In a workspace, each member's dev-dependencies are locked in the workspace's `cmod.lock`. They reach that member's tests only.

The cmod-ecosystem GoogleTest and Catch2 ports work as dev-dependencies. The [testing guide](/docs/testing#dev-dependencies) has examples. `cmod add` writes to `[dependencies]` only, so add dev-dependencies by hand for now.

## Every command in a workspace member uses the workspace's lockfile

alpha.20 made `cmod add`, `remove`, `update` and `resolve` change the workspace's `cmod.lock` when run inside a member. `cmod build`, `test` and `run` inside a member still read and wrote a lockfile of the member's own, and fetched into the member's `build/deps` ([#271](https://github.com/satishbabariya/cmod/issues/271)). A member could build with other commits than the workspace.

Now every command run inside a member uses the workspace root's `cmod.lock`, `build/deps` and `vendor`:

- **Resolving.** When a member's build needs to resolve, it resolves the whole workspace from its root, as `cmod resolve` there would.
- **Only its own packages.** A member builds and links only the git packages it uses, not every member's in the lockfile.
- **Its own output.** The member's build output stays in its own `build/`.
- **Leftover lockfiles.** A `cmod.lock` that an earlier release left inside a member is no longer read. A warning names it, and you can delete it.

The workspace's lockfile now also holds the optional dependencies that a member's features turn on. Before, `cmod resolve` at the root used only the root's `[features]`, which never name a member's optional dependency. A member that turned one on by default failed `--locked` builds with "lockfile is outdated".

## Public settings from a dependency declared for another platform

Suppose a package declares `b` only under `[target.'cfg(windows)'.dependencies]`. On Linux and macOS it still got `b`'s `public_defines` and `public_flags` whenever another package put `b` in the build ([#233](https://github.com/satishbabariya/cmod/issues/233)). The cause: `cmod.lock` records a package's dependencies across all of its target blocks. The build now follows only the dependencies that the package's own `cmod.toml` declares for the target being built.

ADR 0010 expected this fix to need per-target edges in the lockfile, a format change to make before beta. It needed no format change, and the ADR now says so.

## Changes in behaviour

- **`cmod.lock` holds dev-dependencies.** This affects a project that already declares dev-dependencies and has a `cmod.lock` from alpha.20 or earlier:
  - `--locked` commands report that lockfile as outdated;
  - the next `cmod build` or `cmod test` without `--locked` adds the dev-dependencies to it.

  Run `cmod resolve` once and commit the lockfile.
- **A workspace member's own `cmod.lock` is ignored.** Every command uses the workspace's.

## Known issues

- A build at a workspace root still gives every member the git packages of every member ([#278](https://github.com/satishbabariya/cmod/issues/278)). A build run inside a member uses only its own.
- `cmod lsp` still reads a member's own `cmod.lock` ([#275](https://github.com/satishbabariya/cmod/issues/275)).
