---
title: "cmod 0.1.0-alpha.19: refuse what would be misread, and optimised release builds"
version: "0.1.0-alpha.19"
date: 2026-12-13
summary: "cmod refuses a `cmod.lock` written by a newer cmod and any `cmod.toml` key it does not know, naming the nearest key for a typo. `cmod init` no longer pins `optimization = \"debug\"`, so `--release` builds of new projects are optimised, and older manifests that pin it get a warning."
---

This release starts on the criteria [ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md) sets for cmod's first beta. A beta promises that a manifest and a lockfile it accepts stay accepted. Before cmod can make that promise, it has to stop reading files it does not understand. Until now, cmod read a lockfile from a newer cmod without a word. It also skipped any `cmod.toml` key it did not know, so a misspelt key did nothing. Both are now errors.

The release also fixes `cmod init`, which made every new project's `--release` build unoptimised.

## What's new

### A lockfile from a newer cmod is refused

`cmod.lock` starts with its format `version` (`1`). cmod now refuses a lockfile with a newer `version`, or with a key it does not know, and exits with code 2:

```
error: invalid lockfile: …/cmod.lock: it is lockfile format version 2, written by a newer cmod; this cmod (0.1.0-alpha.19) reads version 1. Install a newer cmod to use it
```

Before, such a lockfile was read anyway. `cmod resolve`, `add`, `update` and `remove` also treated a lockfile they could not read as missing, so they resolved afresh and overwrote it. Those commands, and `build`, `test` and `compile-commands`, now stop and leave the file as it is. `cmod remove` reads the lockfile before it edits `cmod.toml`, so a refused lockfile leaves the manifest unchanged too.

### Every key in `cmod.toml` is checked

A key cmod does not define is now an error when the manifest loads. This holds at the top level and inside every table. When the key looks like a typo, the error names the nearest key:

```
error: invalid manifest: `bulid` is not a key of cmod.toml (did you mean `build`?)
```

```
error: invalid manifest: TOML parse error at line 28, column 1
   |
28 | typ = "binary"
   | ^^^
unknown field `typ`, expected one of `type`, `optimization`, `lto`, … (did you mean `type`?)
```

Dependency tables are checked the same way, so `brnach = "main"` is named as the bad key. Before, the error only said that no dependency form matched.

Tables whose keys you choose still accept any key: `[features]`, `[configure]`, the dependency tables, `[workspace.dependencies]`, `[metadata.links]` and `[plugins]`. A swap of two adjacent letters now counts as one edit for every "did you mean" suggestion, so `bulid` finds `build`. This applies to `cfg` keys as well.

## Changes in behaviour

- **A manifest with an unknown key no longer loads.** Before this change, all 81 manifests in the [cmod-ecosystem](https://github.com/cmod-ecosystem) ports' `cmod-support` branches, and every manifest in cmod's own repository, were loaded under the new rules. Only one had a key cmod does not define: the CLion plugin's test data set `[build] standard`, which nothing reads. If your project fails to load after upgrading, the error names the key. Fix its spelling or remove it: it was never used.
- **A lockfile that cannot be read stops the command.** Before, `resolve`, `add`, `update` and `remove` replaced such a lockfile. A lockfile written by any earlier cmod still loads.

## Fixes

- **`cmod build --release` of a new project is optimised** ([#246](https://github.com/satishbabariya/cmod/issues/246)). `cmod init` wrote `[build] optimization = "debug"`. An explicit `optimization` wins over the profile, so a new project's release build compiled with `-g -O0` and without `NDEBUG`. `init` no longer writes the line. A manifest that still has it gets a warning on `--release`:

  ```
  warning: …/cmod.toml: `[build] optimization = "debug"` overrides --release, so this build compiles without optimization and without NDEBUG. Remove the line to let the profile decide (`cmod init` wrote it before 0.1.0-alpha.19)
  ```

- The full example in the schema reference now quotes its git dependency names (`"github.com/fmtlib/fmt" = …`), so it is valid TOML.

## Upgrading

- **If you made a project with `cmod init` before this release,** remove `optimization = "debug"` from its `[build]` table. Your `--release` builds will then be optimised. The warning above appears until you do.
- **If cmod now reports an unknown key,** correct or remove it. The key was never read.

## Also in this release

- **The website** at [cmod-lang.vercel.app](https://cmod-lang.vercel.app) has release notes for every version (this post among them, with an [RSS feed](https://cmod-lang.vercel.app/blog/rss.xml)), and the [changelog](https://cmod-lang.vercel.app/changelog) ([#245](https://github.com/satishbabariya/cmod/pull/245)).
- **The user guide matches the binary.** The CLI reference lists every command, flag and default as `--help` prints them. The configuration reference covers every section, and says which keys load but have no effect yet ([#249](https://github.com/satishbabariya/cmod/issues/249)). Several pages described behaviour cmod does not have, and now describe what it does. For example, `[dev-dependencies]` are not resolved yet ([#256](https://github.com/satishbabariya/cmod/issues/256)).

## How it was tested

- **New tests.** Unit and CLI tests cover:
  - a newer lockfile and an unknown lockfile key;
  - every command that reads or writes the lockfile, which must leave it unchanged;
  - unknown keys at the top level, inside tables and in dependency tables, and odd quoted keys;
  - `cmod init`'s manifest and the `--release` warning.
- **The release smoke script has a new step.** `scripts/release-smoke.sh` checks that `build` and `resolve` refuse a version 99 lockfile and leave it byte for byte as it was, and that `[bulid]` and `[build] typ` fail with their suggestions.
- **The rest of the release gate is unchanged:**
  - `scripts/release-smoke.sh` and `scripts/import-std-smoke.sh`;
  - `scripts/ecosystem-check.sh`, and the `Ecosystem` workflow on Linux, macOS and Windows (MSVC);
  - the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS.

  Each step ran on the release commit, and the smoke and ecosystem checks ran again on the published binary.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.19](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.19)
- [ADR 0010: what cmod needs before its first beta](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md) and its tracking issue, [#242](https://github.com/satishbabariya/cmod/issues/242)
- [#244: refuse a lockfile or manifest table from a newer cmod](https://github.com/satishbabariya/cmod/pull/244)
- [#254: refuse unknown keys inside cmod.toml's tables too](https://github.com/satishbabariya/cmod/pull/254)
- [#255: leave optimization to the profile in new projects](https://github.com/satishbabariya/cmod/pull/255)
- [#245: release notes, a changelog page and what's new on the website](https://github.com/satishbabariya/cmod/pull/245)
