---
title: "cmod 0.1.0-beta.3: cmod add --dev, and coverage of your own code"
version: "0.1.0-beta.3"
date: 2027-01-01
summary: "The third beta adds cmod add --dev. cmod test --coverage counts the package's own code, and tests are built with the package's standard library and sysroot. cmod lsp knows the modules a dependency provides. Linux arm64 is a supported platform. The next release turns deprecation warnings into errors."
---

This is planned as the last beta with new features. [ADR 0011](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0011-what-0-1-0-needs.md) says what cmod needs before 0.1.0, and [#311](https://github.com/satishbabariya/cmod/issues/311) tracks it. Nothing here changes a `cmod.toml` or `cmod.lock` that an earlier beta accepted.

## Before the next release

The next release, 0.1.0-rc.1, turns today's deprecation warnings into errors. If cmod prints one of these, fix it now:

- `[workspace] resolver`, `[compat] llvm` or `[compat] abi` is deprecated: delete the key. Nothing reads it.
- `target_os = "darwin"` in a `cfg(...)`: write `macos`.
- A vendored copy cmod cannot check, or one whose files were changed: run `cmod vendor --sync`.

## What's new

### `cmod add --dev`

A test framework no longer has to be added to `cmod.toml` by hand ([#302](https://github.com/satishbabariya/cmod/issues/302)):

```bash
cmod add --dev github.com/cmod-ecosystem/googletest --branch cmod-support
```

`cmod add --dev` and `cmod remove --dev` write to `[dev-dependencies]` and update `cmod.lock`, as the commands without `--dev` do for `[dependencies]`.

### Linux arm64

The Linux arm64 binary was published but never run by a release check. The [ecosystem check](https://github.com/satishbabariya/cmod/blob/main/ecosystem/README.md), which builds and runs a program against every cmod-ecosystem port, now runs on Linux arm64 too, so it is a supported platform.

## What's fixed

### `--coverage` counts your code

Only the tests were compiled with coverage, so the report showed the package's own sources at 0% or not at all ([#303](https://github.com/satishbabariya/cmod/issues/303)). The package, its path dependencies and its workspace's members are now compiled with it too. Git dependencies are not.

A coverage run builds into `build/<profile>-coverage/`, so it and a plain build never rebuild each other's objects. Its test binaries are there too. The profiles stay in `build/<profile>/coverage/`. `--coverage` needs Clang, and with GCC or MSVC it is now refused before anything is built.

### Tests use the package's standard library

With `stdlib = "libc++"` on Linux, the package was built with libc++ and its tests with libstdc++, so a test that used `import std;` failed to link ([#314](https://github.com/satishbabariya/cmod/issues/314)). Tests now get `[toolchain] stdlib` and `sysroot` as the package does. GCC still ignores `stdlib`.

### `cmod lsp` knows your dependencies' modules

The language server, which is experimental, compared an import with the keys of `[dependencies]`. So `import sm.vec;` from `github.com/cmod-ecosystem/maths` was reported as not found in a project that builds, and completion offered a URL. It now reads the modules from the sources of your package and of the packages it uses. It also:

- reports an import only when every dependency's sources could be read;
- offers partitions as `:part`, and only in files of their own module;
- replaces the whole dotted name on completion, and adds no second semicolon;
- shows a problem in `cmod.toml` on its line, and warns about deprecated keys.

### `cmod remove` keeps what another table declares

A package in `[dependencies]` and also in `[build-dependencies]` or a `[target.*.dependencies]` block lost its `cmod.lock` entry when it was removed from the first, and the next `--locked` command failed. The entry now stays.

## How it was tested

The release check now makes a project with every published beta, not only the previous release, and builds it with the new cmod: `cmod.toml` and `cmod.lock` must come out unchanged.

## Install

```bash
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --version v0.1.0-beta.3
```

The full list of changes is in the [changelog](/changelog).
