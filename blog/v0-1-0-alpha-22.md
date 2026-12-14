---
title: "cmod 0.1.0-alpha.22: every beta criterion has its check"
version: "0.1.0-alpha.22"
date: 2026-12-14
summary: "MSVC builds find imports with `cl /scanDependencies`, so `#if` decides which imports count. Experimental commands say so. `[build] parallel` and `incremental` take effect, and three keys that did nothing are deprecated. Release notes are the CHANGELOG, GCC 14 joins the ecosystem check, and the VS Code extension uses a current cmod."
---

[ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md) lists nine criteria for cmod's first beta. With this release, every one of them has the check that shows it, and that check runs before every release. The [tracking issue](https://github.com/satishbabariya/cmod/issues/242) shows each one ticked.

## Changes in behaviour

### `[build] parallel` and `incremental` take effect

`cmod init` writes `parallel = true` and `incremental = true` into every new project. Until now cmod accepted both keys and ignored them ([#249](https://github.com/satishbabariya/cmod/issues/249)). They now do what they say:

- **`parallel = false`** compiles one unit at a time, as `--jobs 1`. An explicit `--jobs` still wins.
- **`incremental = false`** rebuilds everything on every build, as `--force`.

The `true` values `cmod init` writes change nothing.

### Keys that do nothing now warn

No code reads `[workspace] resolver`, `[compat] llvm` or `[compat] abi`. A manifest that sets one now loads with a warning, and a later release will refuse them:

```
warning: cmod.toml: `[workspace] resolver` does nothing and will be removed in a later release: delete it (`cmod init --workspace` wrote it before 0.1.0-alpha.22)
```

`cmod init --workspace` no longer writes `resolver = "2"`. Delete the line from workspaces made by an earlier release.

`[abi]`, `[ide]`, `[metadata]` and `[publish] tags`, `include` and `exclude` are marked experimental, like the features they belong to. Nothing reads them yet.

### Experimental commands say so

Beta promises 29 commands. The rest are experimental: they work, but may change in any release ([ADR 0010, section 3](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md)). `cmod --help` now labels each of them "(experimental)":

- `search`, `publish`, `plugin`, `migrate`, `lsp` and `registry`;
- `cache push`, `pull`, `export`, `import` and `inspect`;
- the `--distributed`, `--workers`, `--remote-cache` and `verify --signatures` options.

Running one prints one line on standard error:

```
warning: `cmod publish` is experimental: it may change in any release (ADR 0010)
```

A build that uses a remote cache prints the same kind of line, whether the remote comes from `--remote-cache` or `[cache] shared_url`. The guide marks each of them too.

## What's fixed

### MSVC finds imports the way the compiler does

The MSVC backend had no dependency scanner ([#231](https://github.com/satishbabariya/cmod/issues/231)). Instead, MSVC builds read `import` declarations straight from the source text. That cannot tell an import behind `#if` or a macro from one the compiler actually sees.

cmod now scans each source with `cl /scanDependencies`, using the flags it compiles with, as it already scans with `clang-scan-deps` under Clang and with GCC's own scanner. The headers a scan reads come from `/sourceDependencies`, so a changed header rescans only the sources that include it. Before committing to this, we ran `cl` on a Windows runner and checked what it writes:

- the P1689 output;
- the header list;
- an import behind `#if 0`, which it leaves out.

A CI step now checks on every pull request that the scan ran. The ecosystem check and the llvm-tblgen port, both built with MSVC, pass with it.

### `compile-commands` and `import std` through a dependency

`cmod compile-commands` builds the standard library module when the package imports `std` (ADR 0009). It builds no dependency, though. So when only a dependency's module imported `std`, the program's entries had no reference to the std BMI, and clangd could not load the module ([#232](https://github.com/satishbabariya/cmod/issues/232)). It now also reads the dependencies' sources for `import std;`.

### The VS Code extension used cmod 0.1.0-alpha.3

The extension downloaded cmod 0.1.0-alpha.3 whenever the cmod on your `PATH` was any other version ([#262](https://github.com/satishbabariya/cmod/issues/262)). That was fifteen releases out of date. It now wants the current release, and uses the cmod on `PATH` when that is the same version or newer. Each release now sets the version the extension wants, and a test fails if the two ever differ.

## The release gate

- **Release notes are the CHANGELOG (B8).** A GitHub release's body is now its CHANGELOG.md section, behaviour changes first, not GitHub's list of pull requests. A tag without a section is not released. The stale `RELEASE.md` is gone.
- **GCC 14 builds the ecosystem (B5).** The Ecosystem workflow has a GCC 14 leg on Ubuntu 24.04, and it builds and runs 11 of the 12 ecosystem programs. The twelfth, the maths port, crashes g++-14 itself: an internal compiler error while writing its modules. That leg skips it, and the workflow says why.
- **The guide covers everything (B9).** A test checks that every command in `cmod --help` has a section in the CLI reference, and every `cmod.toml` table a section in the configuration guide.
- **Experimental is labelled (B4).** A test checks the labels and the warning above.

## What's next

All nine criteria now have checks. Before `v0.1.0-beta.1`, the remaining work is to let these checks run across a few releases. Two known issues remain:

- [#278](https://github.com/satishbabariya/cmod/issues/278): a build at a workspace root gives every member every member's git packages.
- [#275](https://github.com/satishbabariya/cmod/issues/275): `cmod lsp` reads a member's own `cmod.lock`.
