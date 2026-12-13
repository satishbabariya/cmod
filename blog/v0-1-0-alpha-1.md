---
title: "cmod 0.1.0-alpha.1: the first release"
version: "0.1.0-alpha.1"
date: 2026-03-14
summary: "The first published build of cmod, a Git-native package and build tool for C++20 modules. It ships the CLI, the resolver and lockfile, the Clang build pipeline, the artifact cache, workspaces, an LSP server and a plugin SDK."
---

cmod 0.1.0-alpha.1 is the first published build of cmod, a Cargo-inspired, Git-native package and build tool for C++20 modules. It is an alpha. Its APIs and CLI behaviour may change before the stable `v0.1.0` release.

A dependency is a Git URL. There is no central package server. `cmod.lock` pins each dependency to an exact commit, and the build graph of modules is known before any compile starts.

## What's in it

### The manifest and the lockfile

A project is described by `cmod.toml`. This is the `hello` example from the repository:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2023"
description = "Minimal cmod binary example"
authors = ["cmod contributors"]
license = "Apache-2.0"

[module]
name = "local.hello"
root = "src/lib.cppm"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
```

Dependencies are keyed by their Git path. A dependency can follow a semver range, be pinned to a branch, tag or commit, or point at a local path. The `with-deps` example uses the cmod-ecosystem ports of fmt and nlohmann/json:

```toml
[dependencies]
"github.com/cmod-ecosystem/fmt" = { version = "^0.1", branch = "cmod-support" }
"github.com/cmod-ecosystem/json" = { version = "^0.1", branch = "cmod-support" }
```

`cmod resolve` writes `cmod.lock` with the exact commit of each dependency. Exit codes are fixed: `0` success, `1` build failure, `2` resolution error, `3` security violation.

### The CLI

The release has more than 30 subcommands, among them `init`, `add`, `remove`, `resolve`, `build`, `test`, `run`, `update`, `deps`, `cache`, `verify`, `graph`, `audit`, `status`, `explain`, `toolchain`, `vendor`, `lint`, `fmt`, `search`, `clean`, `workspace`, `sbom`, `publish`, `compile-commands`, `tidy`, `check`, `plugin`, `plan`, `emit-cmake`, `migrate` and `lsp`.

`cmod init` sets up a project in the current directory. `--name` sets the project name, and `--workspace` creates a workspace instead of a single module.

```sh
mkdir hello && cd hello
cmod init --name hello
cmod build
cmod run
```

`cmod add` takes a Git path with an optional version, such as `cmod add github.com/fmtlib/fmt@^10.2`, and accepts `--git`, `--branch`, `--rev`, `--path` and `--features`.

### Building

The build uses LLVM/Clang. `clang-scan-deps` finds which module each source file provides and imports. cmod builds a module DAG, sorts it, writes a build plan, and runs the compiles in parallel. Builds are incremental. `cmod plan` prints the plan as JSON, `cmod compile-commands` writes `compile_commands.json`, and `cmod emit-cmake` exports a `CMakeLists.txt`.

### Cache and workspaces

Build artifacts go into a content-addressed local cache keyed by SHA-256, with eviction and garbage collection (`cmod cache gc`). A workspace holds several members with one dependency resolution, and members share BMIs and objects in a cross-member build.

### Migrating from CMake

`cmod migrate cmake` reads a `CMakeLists.txt` and writes a first `cmod.toml`. It reads the project name and version, the build type and sources, the C++ standard, include directories, compile options and `find_package()` dependencies. Well-known packages such as fmt, nlohmann_json and spdlog get a Git URL hint. ([#24](https://github.com/satishbabariya/cmod/pull/24))

### LSP server

`cmod lsp` runs a language server over stdio. This release adds:

- `textDocument/documentSymbol`, for the outline and breadcrumb views.
- `textDocument/references`, which finds the files that import a module.
- `textDocument/codeAction`, with quick fixes for missing imports and syntax errors.
- A `cmod/buildStatus` notification on save, and the custom query methods `cmod/dependencies`, `cmod/criticalPath` and `cmod/cacheStatus`.
- Diagnostics that follow the module DAG, and a module graph cache with a 30-second TTL.

`docs/guide/ide-integration.md` shows the setup for Neovim, VS Code and Emacs, and lists the custom methods.

### Plugin SDK

A plugin lives under `.cmod/plugins/<name>/` with a `plugin.toml`. cmod sends it one JSON request on stdin and reads JSON lines back from stdout. A project declares its plugins in `cmod.toml`:

```toml
[plugins.hello-plugin]
path = ".cmod/plugins/hello-plugin"
capabilities = ["cli", "read_project"]
```

This release adds:

- Arguments as `key=value` pairs: `cmod plugin run my-plugin -- greeting=hello target=world`. Positional arguments arrive as `arg0`, `arg1`, and so on.
- `min_cmod_version` in `plugin.toml` is checked.
- Signed plugins are verified in `cmod plugin run` when `[security] signature_policy` asks for it.
- Build hooks can call a plugin with the `plugin:` prefix, for example `pre-build = "plugin:my-analyzer"` under `[hooks]`.

`docs/guide/plugins.md` documents the `plugin.toml` schema, the IPC protocol and the capabilities. `examples/plugin/` holds a working `hello-plugin`.

### Hardening

Before the tag, [#25](https://github.com/satishbabariya/cmod/pull/25) added path-traversal checks to `ModuleId` and the artifact cache, package-name checks in `cmod vendor`, and Git URL scheme checks. It also made the parallel build runner recover from poisoned locks and fixed a race in worker slot selection.

## Installing

`install.sh` downloads a release binary, checks its SHA-256 checksum and installs it to `~/.cmod/bin`. It supports Linux and macOS on x86_64 and aarch64. Windows binaries are on the release page.

```sh
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --version v0.1.0-alpha.1
```

The release has binaries for Linux (x86_64 and aarch64 glibc, x86_64 musl), macOS (x86_64 and Apple Silicon) and Windows (x86_64 and ARM64). Building modules needs LLVM/Clang 17 or newer. Building cmod from source needs Rust 1.74 or newer.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.1](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.1)
- [Plugin guide](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.1/docs/guide/plugins.md)
- [IDE integration guide](https://github.com/satishbabariya/cmod/blob/v0.1.0-alpha.1/docs/guide/ide-integration.md)
- [Example plugin](https://github.com/satishbabariya/cmod/tree/v0.1.0-alpha.1/examples/plugin)
- [#24, `cmod migrate cmake`](https://github.com/satishbabariya/cmod/pull/24)
- [#25, security and concurrency fixes](https://github.com/satishbabariya/cmod/pull/25)
- [#27, the install script](https://github.com/satishbabariya/cmod/pull/27)
