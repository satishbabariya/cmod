# CLI Reference

Complete reference for all `cmod` commands, flags, and options.

## Global Flags

These flags can be used with any command:

| Flag | Short | Description |
|------|-------|-------------|
| `--locked` | | Fail if the lockfile is outdated (strict mode) |
| `--offline` | | Disable network access |
| `--verbose` | `-v` | Enable verbose output |
| `--quiet` | `-q` | Suppress all status output |
| `--target <TRIPLE>` | | Override the target triple (e.g., `aarch64-unknown-linux-gnu`) |
| `--features <LIST>` | | Enable specific features (comma-separated) |
| `--no-default-features` | | Disable default features |
| `--no-cache` | | Skip build cache |
| `--untrusted` | | Skip TOFU trust verification for dependencies |
| `--help` | `-h` | Print help (`cmod <command> --help` for a command) |
| `--version` | `-V` | Print the version (before a command only: `cmod --version`) |

`--verbose` and `--quiet` are mutually exclusive. Global flags may come before or after the command (`cmod --offline build`, `cmod build --offline`), except `--version`, which `cmod build --version` rejects.

## Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Success |
| `1` | Build failure (compilation error, missing compiler, scan failure) |
| `2` | Resolution error (dependency not found, version conflict, lockfile issues) |
| `3` | Security violation |

---

## Core Workflow

### `cmod init`

Initialize a new module or workspace.

```
cmod init [--workspace] [--name <NAME>] [--vcs <git|none>]
```

| Option | Description |
|--------|-------------|
| `--workspace` | Initialize as a workspace instead of a single module |
| `--name <NAME>` | Project name (defaults to the current directory name) |
| `--vcs <git\|none>` | `git` (default): a git repository, unless the directory is already in one, and a `.gitignore` ignoring `/build/`; `none`: neither |

Creates a `cmod.toml` manifest, a module interface (`src/lib.cppm`) exporting a greeting, a `src/main.cpp` printing it, a test (`tests/main.cpp`) and, unless one exists, a `.clang-format` for `cmod fmt`: `cmod run` prints `Hello from local.<name>!` (with `-` in the name as `_`) and `cmod test` passes. The name, with `-` as `_`, must be a C++ identifier: not a keyword, `std`, or starting with a digit. With `git`, the repository is made first, so a failure leaves nothing behind; a directory an enclosing repository ignores gets its own. A package created inside a workspace is added to its `[workspace] members`, unless a member pattern already matches it or `exclude` covers it. Only `[workspace] members` changes in the root `cmod.toml`: its comments and layout are kept. A name another member of that workspace has is refused before anything is written.

**Examples:**

```bash
cmod init                      # Initialize in current directory
cmod init --name my-project    # Initialize with a specific name
cmod init --workspace          # Initialize a workspace
```

### `cmod build`

Build the current module or workspace.

```
cmod build [OPTIONS]
```

| Option | Short | Description |
|--------|-------|-------------|
| `--release` | | Build in release mode |
| `--jobs <N>` | `-j` | Maximum parallel compilation jobs (0 = auto, default: 0) |
| `--force` | | Force rebuild, ignoring incremental state |
| `--remote-cache <URL>` | | Remote cache URL (overrides `[cache].shared_url`). Experimental (ADR 0010) |
| `--no-hooks` | | Skip pre-build and post-build hooks |
| `--verify` | | Verify lockfile integrity and package hashes before building |
| `--timings` | | Display per-module compile timings |
| `--distributed` | | Enable distributed build across remote workers. Experimental (ADR 0010) |
| `--workers <URLS>` | | Worker endpoints for distributed builds (comma-separated). Experimental (ADR 0010) |
| `--dry-run` | `-n` | Print each build step and whether it would run, and why; build and write nothing |

**Examples:**

```bash
cmod build                     # Debug build
cmod build --dry-run           # What would rebuild, and why
cmod build --release           # Release build
cmod build -j 8                # Limit to 8 parallel jobs
cmod build --force             # Force full rebuild
cmod build --release --timings # Release build with timing info
```

### `cmod test`

Build and run module tests. See the [Testing guide](testing.md) for full details.

```
cmod test [TESTNAME] [OPTIONS]
```

| Argument/Option | Short | Description |
|-----------------|-------|-------------|
| `[TESTNAME]` | | Positional filter: run only tests whose name contains this string |
| `--release` | | Build tests in release mode |
| `--filter <GLOB>` | `-f` | Filter test files by glob pattern |
| `--jobs <N>` | `-j` | Number of test binaries to compile and run in parallel (0 = auto, default: 0) |
| `--no-fail-fast` | | Continue running after a failure |
| `--timeout <SECS>` | | Per-test timeout in seconds. Default `0`: use `[test].timeout`, else no timeout |
| `--package <NAME>` | `-p` | Run tests for a specific workspace member |
| `--coverage` | | Instrument builds for code coverage |
| `--sanitize <LIST>` | | Enable sanitizers (comma-separated): `address`, `undefined`, `thread`, `memory` |
| `--format <FMT>` | | Output format: `human` (default), `json`, `junit`, `tap` |

**Examples:**

```bash
cmod test                      # Run tests in debug mode
cmod test --release            # Run tests in release mode
cmod test math                 # Run only tests matching "math"
cmod test --filter "test_*"    # Filter by glob pattern
cmod test -j 4                 # Run 4 tests in parallel
cmod test --no-fail-fast       # Run all tests even if some fail
cmod test --timeout 60         # 60-second per-test timeout
cmod test -p my-lib            # Test a specific workspace member
cmod test --coverage           # Generate code coverage report
cmod test --sanitize address   # Run with AddressSanitizer
cmod test --format junit       # Output as JUnit XML
```

### `cmod run`

Build and run the project binary.

```
cmod run [OPTIONS] [-- <ARGS>...]
```

| Option | Short | Description |
|--------|-------|-------------|
| `--release` | | Build in release mode |
| `--package <NAME>` | `-p` | Run a specific workspace member |
| `-- <ARGS>` | | Arguments to pass to the binary |

**Examples:**

```bash
cmod run                       # Build and run in debug mode
cmod run --release             # Build and run in release mode
cmod run -- --config app.toml  # Pass arguments to the binary
cmod run -p my-app             # Run a specific workspace member
```

### `cmod clean`

Remove build artifacts: the `build/` directory (objects, BMIs, binaries, generated headers, host tool builds and dependency checkouts in `build/deps/`) and a `.cmod-build-state.json` in the project root. `vendor/`, `cmod.lock` and sources are left alone.

```
cmod clean
```

---

## Dependency Management

### `cmod add`

Add a dependency to the project.

```
cmod add <DEP> [OPTIONS]
```

| Argument/Option | Description |
|-----------------|-------------|
| `<DEP>` | Dependency specifier (e.g., `github.com/fmtlib/fmt` or `github.com/fmtlib/fmt@^10.2`) |
| `--git <URL>` | Explicit Git URL (if different from the key) |
| `--branch <NAME>` | Pin to a Git branch |
| `--rev <HASH>` | Pin to an exact Git revision |
| `--path <PATH>` | Add as a local path dependency |
| `--features <LIST>` | Features to enable (comma-separated) |
| `--dev` | Add to `[dev-dependencies]`, which only `cmod test` uses |
| `--allow-build-tools` | Write the lock even when adding changes code that runs at build time, as for `cmod resolve` |

`cmod add` writes the entry to `[dependencies]`, or with `--dev` to [`[dev-dependencies]`](testing.md#dev-dependencies) (`"*"` when no version is given), then resolves and writes `cmod.lock`. With `--branch` or `--rev`, a `@version` is recorded but not used to resolve: a pinned dependency resolves through its pin (see [Pinned dependencies](dependencies.md#pinned-dependencies-branch-rev-tag)).

**Examples:**

```bash
# Add with version constraint
cmod add "github.com/fmtlib/fmt@^10.2"

# Add pinned to a branch (how the cmod-ecosystem ports are used)
cmod add github.com/cmod-ecosystem/fmt --branch cmod-support

# Add a local path dependency
cmod add my-utils --path ./libs/utils

# Add with features enabled
cmod add "github.com/acme/lib@^1.0" --features simd,logging

# Add a test framework, for `cmod test` only
cmod add --dev github.com/cmod-ecosystem/googletest --branch cmod-support
```

### `cmod remove`

Remove a dependency from `cmod.toml`.

```
cmod remove <NAME> [OPTIONS]
```

| Argument/Option | Description |
|-----------------|-------------|
| `<NAME>` | Name of the dependency to remove |
| `--dev` | Remove from `[dev-dependencies]` instead of `[dependencies]` |

**Examples:**

```bash
cmod remove "github.com/fmtlib/fmt"
cmod remove --dev github.com/cmod-ecosystem/googletest
```

### `cmod resolve`

Resolve dependencies and generate or update the lockfile (`cmod.lock`).

```
cmod resolve [--allow-build-tools]
```

Fetches dependency metadata from Git, solves version constraints, and writes `cmod.lock`.

| Option | Description |
|--------|-------------|
| `--allow-build-tools` | Write the lock even when it changes code that runs at build time: a fetched package that runs a tool, is a tool or is in a tool's host closure moved to another commit, or a package new to a locked tool's host closure. Without it such a resolution fails (exit code 3) listing the changes, and `cmod.lock` is left as it was (see [Security](security.md#build-time-code)) |

### `cmod update`

Update dependencies to newer versions within their constraints.

```
cmod update [NAME] [--patch] [--allow-build-tools]
```

| Argument/Option | Description |
|-----------------|-------------|
| `[NAME]` | Update only a specific dependency |
| `--patch` | Only allow patch-level updates (e.g., `1.2.3` to `1.2.4`) |
| `--allow-build-tools` | Write the lock even when the update changes code that runs at build time, as for `cmod resolve` |

**Examples:**

```bash
cmod update                    # Update all dependencies
cmod update "github.com/fmtlib/fmt"  # Update a specific dep
cmod update --patch            # Conservative updates only
```

### `cmod deps`

Inspect the dependency graph.

```
cmod deps [--tree] [--why <NAME>] [--conflicts]
```

| Option | Description |
|--------|-------------|
| `--tree` | Display as a tree |
| `--why <NAME>` | Explain why a specific dependency is included |
| `--conflicts` | Show transitive dependency conflicts |

Build-dependencies (tools the build runs, see [`[build-dependencies]`](configuration.md#build-dependencies)) are marked `(build)`: in the tree, the edge to a tool; in the flat list, a package only tools need; with `--why`, a requirement that is there only for a tool (a build edge, or a package only tools need requiring it); with `--conflicts`, a package requiring it as a build-dependency. A dependency of your own that in the lock only tools require is also said to be direct, as `support` here, which the project imports and its tool `mkinc` links:

```
$ cmod deps --why support
  mkinc (v1.0.0) depends on support (build)
  support is a direct dependency
```

**Examples:**

```bash
cmod deps                      # List dependencies
cmod deps --tree               # Show dependency tree
cmod deps --why json           # Why is json included?
cmod deps --conflicts          # Show version conflicts
```

### `cmod tidy`

Detect and optionally remove unused dependencies.

```
cmod tidy [--apply]
```

A dependency is used when a source imports a module it provides (its manifest's `[module] name`, or a module one of its interfaces declares), or when a source or one of the package's own headers includes a header from its include directories (`#include <fmt/format.h>`). A git dependency that is not checked out cannot be checked: tidy warns about it and never removes it, so run `cmod build` first.

| Option | Description |
|--------|-------------|
| `--apply` | Actually remove unused dependencies (default is dry run) |

**Examples:**

```bash
cmod tidy                      # Show what would be removed
cmod tidy --apply              # Remove unused dependencies
```

### `cmod vendor`

Vendor dependencies for offline builds: each git dependency's files at its locked commit, with their checksums, under `vendor/` (see [Vendoring](dependencies.md#vendoring)).

```
cmod vendor [--sync]
```

| Option | Description |
|--------|-------------|
| `--sync` | Re-synchronize vendored deps with the lockfile |

### `cmod search`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Search for modules by name.

```
cmod search <QUERY> [--local-only]
```

| Argument/Option | Description |
|-----------------|-------------|
| `<QUERY>` | Search query (substring match) |
| `--local-only` | Only search local dependencies and lockfile |

---

## Build Tools

### `cmod graph`

Visualize the module dependency graph: each source of the package and what it imports. Interfaces and partitions are named by their module, other units by their path; modules of dependencies are shown with the dependency providing them.

```
cmod graph [OPTIONS]
```

```
app
└── src/main.cpp
    └── app
        ├── app:parts
        └── shapes (dependency shapes)
```

The tree starts from the units nothing else imports (sources with `main`, implementation units, exported interfaces); a unit already shown is marked `(*)`. `--format dot` draws the same edges, with dependency modules dashed; `--format json` keys each unit by the same name.

The package's own [build-dependencies](configuration.md#build-dependencies), the tools its build runs, follow the units in the tree, marked `(build)` (`--filter` applies to their names too). `--format dot` draws a node for the package (`"<package> (package)"`) with a dashed edge labelled `build` to each tool's node (`"<tool> (build)"`); `--format json` adds an entry per tool, keyed `"<tool> (build)"`, with its `name`, the package it is a build edge `from`, and `"edge_kind": "build"`. A package without build-dependencies prints what it did before.

| Option | Description |
|--------|-------------|
| `--format <FORMAT>` | Output format: `ascii` (default), `dot`, `json` |
| `--filter <PATTERN>` | Start from the units whose name contains the pattern |
| `--status` | Show build status annotations (up-to-date, needs-rebuild, never-built) |
| `--critical-path` | Highlight the critical path (longest compile chain) |
| `--timing` | Annotate nodes with build timing (color-coded by duration) |

**Examples:**

```bash
cmod graph                         # ASCII graph
cmod graph --format dot            # DOT format for Graphviz
cmod graph --format json           # JSON format
cmod graph --status --timing       # Show build status and timing
cmod graph --format dot | dot -Tpng -o graph.png  # Generate image
```

### `cmod explain`

Explain why a specific module would be rebuilt. Runs `cmod build --dry-run`, so the answer is the decision the build itself would make (source, included headers, imported BMIs including dependencies', flags, missing outputs), and nothing is built or written. `--verbose` also prints the whole dry run.

```
cmod explain <MODULE>
```

**Example:**

```bash
cmod explain local.math            # Why would local.math rebuild?
```

```
Module: local.math
Source: /work/app/src/math.cppm
Kind:   InterfaceUnit

  Status: NEEDS REBUILD
  Profile: debug
  Reasons:
    1. src/math.cppm: included header changed: /work/app/include/config.h
```

### `cmod compile-commands`

Generate `compile_commands.json` in the project root for IDE integration (clangd, VS Code, etc.), with the commands of a debug build. Local code generator tools get entries for their host builds (`--target=<host>`), so editors index them; no tool is built, and a `[[generate]]` step runs only when its tool is already built, up to date and consented.

```
cmod compile-commands
```

### `cmod plan`

Output the build plan of a debug build as JSON without executing it: an array of build nodes (each with `id`, `kind`, `module_name`, `source`, `dependencies` and `outputs`) or, when the package has `[[generate]]` tool steps, an object with the nodes in `nodes` and the steps in `generate` (each step's tool and its executable, arguments, inputs, installed outputs and staging directory).

```
cmod plan
```

### `cmod emit-cmake`

Export a `CMakeLists.txt` for interop with CMake-based projects: a target per package (the package or each workspace member, its path dependencies and its git dependencies checked out at their locked commits), with module units in `CXX_MODULES` file sets. `[[generate]]` tool steps become custom commands, and their tools executables with a `<TOOL>_EXECUTABLE` cache variable that a cross build must set (ADR 0006). Build it with CMake 3.28+ and Ninja. See [CMake Interop](building.md#cmake-interop).

```
cmod emit-cmake
```

### `cmod lint`

Lint C++ source files for common issues. Checks for trailing whitespace, tabs, long lines, `#pragma once` in modules, `using namespace std;`, C-style casts, and missing final newlines. Optionally integrates with clang-tidy when `[lint].clang_tidy = true` in `cmod.toml`.

Scans `src/` and `tests/` by default plus any directories listed in `[lint].include_dirs`.

```
cmod lint [--deny-warnings] [-p <member>]
```

| Option | Description |
|--------|-------------|
| `--deny-warnings` | Treat warnings as errors (non-zero exit code if any warnings) |
| `-p, --package <name>` | Lint a specific workspace member |

### `cmod fmt`

Format C++ source files using clang-format: the one on `PATH` or, without one, the one beside the compiler cmod uses (Homebrew's LLVM is not on `PATH`).

Scans `src/` and `tests/` by default plus any directories listed in `[format].include_dirs`.

```
cmod fmt [--check] [-p <member>]
```

| Option | Description |
|--------|-------------|
| `--check` | Check formatting without modifying files |
| `-p, --package <name>` | Format a specific workspace member |

---

## Cache Management

### `cmod cache status`

Show cache status and size.

```
cmod cache status
```

### `cmod cache status-json`

Show cache status as JSON (machine-readable).

```
cmod cache status-json
```

### `cmod cache clean`

Clear the local cache.

```
cmod cache clean
```

### `cmod cache gc`

Run garbage collection — evict old and oversized entries.

```
cmod cache gc
```

### `cmod cache push`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Push local cache entries to the remote cache. See [Remote Caching](caching.md#remote-caching).

```
cmod cache push [--remote <URL>]
```

| Option | Description |
|--------|-------------|
| `--remote <URL>` | Remote cache URL (overrides `[cache].shared_url`) |

### `cmod cache pull`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Pull the cache entries of the packages in `cmod.lock` from the remote cache.

```
cmod cache pull [--remote <URL>]
```

| Option | Description |
|--------|-------------|
| `--remote <URL>` | Remote cache URL (overrides `[cache].shared_url`) |

### `cmod cache inspect`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Inspect a specific cache entry.

```
cmod cache inspect <MODULE> <KEY>
```

| Argument | Description |
|----------|-------------|
| `<MODULE>` | Module name |
| `<KEY>` | Cache key (hex) |

### `cmod cache export`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Export a cached module as a BMI package.

```
cmod cache export <MODULE> <KEY> <OUTPUT>
```

| Argument | Description |
|----------|-------------|
| `<MODULE>` | Module name to export |
| `<KEY>` | Cache key of the entry to export |
| `<OUTPUT>` | Output directory |

### `cmod cache import`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Import a BMI package into the local cache.

```
cmod cache import <PATH>
```

| Argument | Description |
|----------|-------------|
| `<PATH>` | Path to the BMI package directory |

---

## Security & Verification

### `cmod verify`

Verify integrity and security of dependencies.

```
cmod verify [--signatures]
```

| Option | Description |
|--------|-------------|
| `--signatures` | Also check commit signatures (GPG/SSH). Experimental (ADR 0010) |

### `cmod audit`

Audit dependencies for security and quality issues.

```
cmod audit
```

It also lists each fetched package that runs code at build time (ADR 0006), with its role, URL, commit, steps and host closure, whether `[security] build_tools` lists it, and the entries of that list that match nothing; these are warnings.

---

## Project Management

### `cmod status`

Show a project status overview including manifest info, dependency count, and build state.

```
cmod status
```

### `cmod check`

Validate module naming, identity, and structure rules.

```
cmod check
```

### `cmod toolchain show`

Show the active toolchain configuration.

```
cmod toolchain show
```

### `cmod toolchain check`

Validate that the required toolchain is available.

```
cmod toolchain check
```

---

## Workspace Management

### `cmod workspace list`

List workspace members.

```
cmod workspace list
```

### `cmod workspace add`

Add a member to the workspace.

```
cmod workspace add <NAME> [--scaffold]
```

Without flags, behavior is inferred: an existing directory with a
`cmod.toml` is registered as-is; a missing directory is scaffolded with a
starter `cmod.toml` and `src/lib.cppm`; an existing directory without a
manifest is rejected. `<NAME>` is the member's directory, relative to the
workspace root (`libs/util`); the member is named by its `[package] name`
(`util` when scaffolded, which must be usable as a C++ module name). Adding
a member drops an `exclude` entry naming its directory, and adds no `members`
entry when a glob already matches it.

| Option | Description |
|--------|-------------|
| `--scaffold` | Require creating a new member; error if the directory already exists. Use in scripts to make intent explicit. |

### `cmod workspace remove`

Remove a member from the workspace.

```
cmod workspace remove <NAME>
```

`<NAME>` is the member's name or directory. The `members` entry naming the
directory is dropped; a member a glob matches is added to `exclude` instead.

---

## Publishing

### `cmod publish`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Publish a release by creating a Git tag.

```
cmod publish [OPTIONS]
```

| Option | Description |
|--------|-------------|
| `--dry-run` | Show what would happen without making changes |
| `--push` | Push the tag to origin after creation |
| `--sign` | Sign the release tag |
| `--no-sign` | Do not sign (overrides `[security]` config; conflicts with `--sign`) |
| `--skip-governance` | Skip governance policy validation |

**Examples:**

```bash
cmod publish --dry-run         # Preview the release
cmod publish --push --sign     # Publish, push, and sign
```

### `cmod sbom`

Generate a Software Bill of Materials (SBOM).

```
cmod sbom [-o <FILE>]
```

| Option | Short | Description |
|--------|-------|-------------|
| `--output <FILE>` | `-o` | Output file path (prints to stdout if not specified) |

The SBOM is CycloneDX 1.5 JSON. See [Security](security.md#software-bill-of-materials-sbom).

---

## Registry

### `cmod registry validate`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Validate a registry `index.json` against governance policy (the same rules
`cmod publish` submissions face). Used by the cmod-registry validation CI.

```
cmod registry validate <PATH> [--against <BASE>]
```

| Argument/Option | Description |
|-----------------|-------------|
| `<PATH>` | Path to the `index.json` to validate |
| `--against <BASE>` | A base-revision `index.json`: also enforce the no-deletions policy |

`--against` additionally enforces the no-deletions policy: listings and
version rows may never be removed relative to the base revision (yanks flip
`"yanked": true`).

---

## Migration

### `cmod migrate cmake`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Generate a `cmod.toml` from the `CMakeLists.txt` in the current directory (or the directory `--path` names). It fails if a `cmod.toml` already exists.

```
cmod migrate cmake [--path <PATH>]
```

| Option | Description |
|--------|-------------|
| `--path <PATH>` | Path to the directory containing `CMakeLists.txt` (default: the current directory) |

The package is made from one target: an executable named after the `project()`, else a library named after it, else the first library, else the first executable. It takes the sources of that target and of the targets it links (`add_executable`, `add_library`, `target_sources`, including `FILE_SET ... FILES`), with their include directories, compile options and definitions (as `-D` flags), plus the directory-wide `include_directories`, `add_compile_options` and `add_compile_definitions`. Tests, examples and other targets are left out.

| Detected | Written to |
|----------|------------|
| The module a primary interface among those sources exports (`export module geo;`), preferring one named after the project | `[module] name` and `root` (omitted when there is none) |
| Directories holding the sources, unless that is `src/` | `[build] sources` |
| Sources of other targets inside those directories | `[build] exclude` |
| `find_package()` calls and linked libraries the file does not define | TODO comments to map to `[dependencies]` |

Compile options and definitions set under `if()`, `foreach()` or `while()` are listed in TODO comments rather than applied, and `function()`/`macro()` bodies are skipped. A package with a module gets at least C++20.

Paths may be written relative to the project or with `${CMAKE_CURRENT_SOURCE_DIR}`, `${PROJECT_SOURCE_DIR}` and `$<BUILD_INTERFACE:...>`; other variables, generator expressions and `add_subdirectory()` contents are not followed. When CMake lists no sources (a `file(GLOB)`), the module is looked for in `src/`.

---

## Plugin Management

### `cmod plugin list`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

List discovered plugins.

```
cmod plugin list
```

### `cmod plugin run`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Run a plugin by name, optionally passing arguments.

```bash
cmod plugin run <NAME> [-- key=value ...]
```

Arguments after `--` are passed to the plugin as key-value pairs in the JSON request.
Positional arguments (without `=`) are mapped to `arg0`, `arg1`, etc.

```bash
cmod plugin run my-analyzer -- greeting=hello target=world
```

See the [Plugin Development Guide](plugins.md) for authoring plugins.

---

## LSP Server

### `cmod lsp`

> **Experimental** ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md), section 3): it may change in any release, and running it prints a warning saying so.

Start the LSP server for IDE integration. Communicates via JSON-RPC over stdin/stdout.

```bash
cmod lsp
```

Supported LSP features: completion, hover, go-to-definition, document symbols, find references, diagnostics, code actions. Also supports custom `cmod/buildStatus`, `cmod/dependencies`, `cmod/criticalPath`, and `cmod/cacheStatus` methods.

See the [IDE Integration Guide](ide-integration.md) for editor configuration.
