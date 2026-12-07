# RFC-UNIFIED: Unified cmod.toml Schema Specification

## Status
Draft (Consolidation RFC)

## Summary
This document consolidates all `cmod.toml` schema definitions across RFC-0001, RFC-0006, RFC-0017, and RFC-0019 into a single unified specification.

## Complete Schema

```toml
# === Core Package Identity ===
[package]
name = "my_math"                    # Human-readable name
version = "1.4.2"                   # SemVer: MAJOR.MINOR.PATCH
edition = "2030"                    # C++ edition/year
description = "Math utilities"
authors = ["Jane Doe <jane@example.com>"]
license = "MIT"
repository = "https://github.com/user/my_math"
homepage = "https://github.com/user/my_math"

# === Module Configuration ===
[module]
name = "com.github.user.my_math"   # Full module name (RFC-0002)
root = "src/lib.cppm"               # Primary module interface

# === Dependencies ===
[dependencies]
github.com/fmtlib/fmt = "^10.2"     # Semantic version range
github.com/acme/math = { version = ">=1.0.0", features = ["simd"] }
local_utils = { path = "./utils", version = "0.1.0" }

[dev-dependencies]
github.com/catchorg/Catch2 = "^3.4"

[build-dependencies]
github.com/llvm/llvm-tblgen = "17.0"

# === Features ===
[features]
default = ["core", "format"]
core = []
format = ["core"]
simd = []
benchmarks = []

# === Compatibility Constraints ===
[compat]
cpp = ">=20"                        # Minimum C++ standard
llvm = ">=17"                       # Minimum LLVM version
abi = "itanium"                     # ABI: itanium, msvc
platforms = ["x86_64-linux-gnu", "arm64-macos"]  # Supported platforms

# === Toolchain Configuration ===
[toolchain]
compiler = "clang"                  # clang, gcc, msvc
version = "18.1.0"                   # Constraint, read as Cargo reads one: 18.1.0 or a later 18.x
cxx_standard = "23"                  # 20, 23, 26
stdlib = "libc++"                   # libc++, libstdc++
target = "x86_64-unknown-linux-gnu" # Target triple

# === Build Configuration ===
[build]
type = "binary"                     # binary, static-lib, shared-lib
optimization = "release"            # debug, release, size, speed
lto = true                          # Link-time optimization
parallel = true                     # Parallel compilation
incremental = true                  # Incremental builds
sources = ["src/"]                  # Source directories (default: ["src"])
exclude = ["*_test.cc", "test/**"]  # Glob patterns to exclude from source discovery

# === Target-Specific Dependencies (ADR 0003) ===
[target.'cfg(target_os = "linux")'.dependencies]
github.com/axboe/liburing = "^2.0"

[target.'cfg(all(unix, target_arch = "aarch64"))'.dependencies]
github.com/acme/neon-kernels = "^1.0"

[target.x86_64-pc-windows-msvc.dependencies]  # A literal target triple
github.com/acme/win-shim = "^1.0"

# === Conditional Build Settings (ADR 0003) ===
# Appended to [build] when the key matches; see "Target build blocks".
[target.'cfg(unix)'.build]
sources = ["src/unix"]              # More source directories
extra_flags = ["-pthread"]          # More compiler flags

[target.'cfg(windows)'.build]
sources = ["src/windows"]
exclude = ["*_posix.cpp"]           # More exclude patterns

[target.'cfg(profile = "debug")'.build]
extra_flags = ["-DMYLIB_ENABLE_ASSERTIONS=1"]
include_dirs = ["debug/include"]    # More include directories

# === Testing Configuration ===
[test]
framework = "catch2"                # catch2, gtest, custom
test_patterns = ["tests/**/*.cpp"]
exclude_patterns = ["tests/integration/**"]
runner = ""                         # Custom test runner command (empty = direct execution)
extra_flags = ["-fsanitize=address"] # Extra compiler flags for test builds only
timeout = 300                       # Per-test timeout in seconds (0 = no timeout)

# === Formatting Configuration ===
[format]
include_dirs = ["benchmarks"]       # Extra directories to format (merged with src/ and tests/)
exclude = ["generated/**"]          # Glob patterns to exclude from formatting

# === Linting Configuration ===
[lint]
include_dirs = ["benchmarks"]       # Extra directories to lint (merged with src/ and tests/)
exclude = ["generated/**"]          # Glob patterns to exclude from linting
max_line_length = 120               # Maximum line length (default: 120)
clang_tidy = false                  # Enable clang-tidy integration (default: false)

# === Publishing Configuration ===
[publish]
registry = "https://crates.cmod.io" # Future registry URL
include = ["src/**", "README.md", "LICENSE"]
exclude = ["tests/**", "examples/**", ".git/**"]
tags = ["math", "utilities"]

# === Workspace Configuration (RFC-0019) ===
[workspace]
resolver = "2"                      # Dependency resolver version
members = ["core", "utils", "cli"]
exclude = ["examples/*"]

[workspace.dependencies]
github.com/fmtlib/fmt = "^10.2"     # Workspace-wide dependencies

# === Metadata (RFC-0017) ===
[metadata]
category = "Mathematics"
keywords = ["math", "utilities", "algebra"]
readme = "README.md"
documentation = "https://docs.example.com/my_math"

[metadata.links]
crates_io = "https://crates.io/crates/my_math"
documentation = "https://docs.rs/my_math"
repository = "https://github.com/user/my_math"

# === Security Configuration (RFC-0009) ===
[security]
sign_commits = true                 # Require signed commits
verify_checksums = true              # Verify artifact checksums
trusted_sources = ["github.com", "gitlab.com"]  # Trusted domains
signing_key = "ABCDEF1234567890"    # Signing key (GPG ID, SSH key path, etc.)
signing_backend = "pgp"             # "pgp", "ssh", or "sigstore"
signature_policy = "warn"           # "none", "warn", or "require"
oidc_issuer = "https://accounts.google.com"  # OIDC issuer for Sigstore keyless signing
certificate_identity = "user@example.com"    # Certificate identity for Sigstore verification

# === Cache Configuration ===
[cache]
local_path = "~/.cache/cmod"         # Local cache directory
shared_url = "https://cache.cmod.io" # Optional shared cache
ttl = "7d"                          # Cache time-to-live

# === IDE Integration (RFC-0010) ===
[ide]
lsp_server = true                   # Enable LSP server
code_completion = true              # Enable code completion
diagnostics = true                  # Enable compile diagnostics
format_on_save = true              # Auto-format on save

# === Plugin Configuration (RFC-0018) ===
[plugins]
formatter = "rust-fmt"              # Code formatter plugin
linter = "clang-tidy"               # Linting plugin
profiler = "perf"                   # Profiling plugin
```

## Schema Sections

### Required Sections
- `[package]`: Basic package identity (RFC-0001)
- `[module]`: Module name and root (RFC-0002)

### Common Optional Sections
- `[dependencies]`: External dependencies (RFC-0006)
- `[toolchain]`: Compiler and build settings (RFC-0001, RFC-0008)
- `[build]`: Build configuration (RFC-0004, RFC-0007)
- `[compat]`: Compatibility constraints (RFC-0006)

### Advanced Optional Sections
- `[workspace]`: Multi-project workspaces (RFC-0019)
- `[features]`: Feature flags (RFC-0017)
- `[metadata]`: Package metadata (RFC-0017)
- `[security]`: Security settings (RFC-0009)
- `[cache]`: Cache configuration (RFC-0005, RFC-0007)
- `[ide]`: IDE integration (RFC-0010)
- `[plugins]`: Plugin system (RFC-0018)

## Target Keys: `cfg(...)`

The key of a `[target.*]` table is a `cfg(...)` expression or a literal
target triple (ADR 0003, section 1).

An expression combines predicates with `all(...)` (true for an empty list),
`any(...)` (false for an empty list) and `not(...)` (exactly one argument).
Values are double-quoted strings: `target_os = "linux"`, not
`target_os = linux`. Expressions nest at most 64 levels deep.

Platform keys come from the target triple:

| Key | Values | Notes |
|---|---|---|
| `target_arch` | `x86_64`, `aarch64`, `arm`, `x86`, `riscv64`, ... | `arm64` reads as `aarch64`, `amd64` as `x86_64`, `i386`-`i686` as `x86` |
| `target_os` | `linux`, `macos`, `windows`, `android`, `freebsd`, ... | `darwin`, `darwin23.1.0`, `macosx14.0` read as `macos`; Android triples (`aarch64-linux-android21`, `armv7a-linux-androideabi`) as `android`, with an empty `target_env`; MinGW triples keep their OS as written (`x86_64-w64-mingw32` is `mingw32`, with an empty `target_env`); other version suffixes are dropped |
| `target_family` | `unix`, `windows` | MinGW triples (`x86_64-w64-mingw32`) are `windows`; any other value is an error |
| `target_env` | `gnu`, `musl`, `msvc`, `gnueabihf`, ... | as written in the triple |
| `unix`, `windows` | (bare words) | the same as `target_family = "unix"` / `"windows"` |

The values of `target_arch`, `target_os` and `target_env` are open-ended,
as there are too many targets to list: a misspelled value (`target_os =
"lunix"`) is not an error, it matches nothing.

So `target_arch = "aarch64"` and `target_os = "macos"` match
`arm64-apple-darwin`, the default triple on Apple Silicon.
`target_os = "darwin"` still matches macOS triples, with a deprecation
warning, and will stop matching in a later release.

Config keys come from the build:

| Key | Values | Source |
|---|---|---|
| `profile` | `debug`, `release` | `--release` |
| `compiler` | `clang`, `gcc`, `msvc` | the build's compiler |
| `feature` | any feature declared in `[features]` | `--features`, `default` |

The name of an optional dependency, which `--features` also accepts, is
not a feature to `cfg` until `[features]` declares it, as in
`opt = ["dep:opt"]`.

Config keys are not allowed in a block with `dependencies`: the set of
packages to fetch never depends on the profile, the compiler or the active
features. Make such a dependency `optional = true` and enable it from
`[features]` with `dep:`.

A literal triple key matches when it names the same target as the build,
after normalising both (`aarch64-apple-darwin` matches `arm64-apple-darwin`).
It must look like a triple: two or more `-`-separated parts.

### Target dependencies: locked for every target, built for one

`cmod.lock` covers `[dependencies]` and every `[target.*.dependencies]`
block, matching or not, of the package (or of every workspace member) and
of each dependency (ADR 0003, section 5; Cargo's rule). The lockfile is therefore the same on every host
and with or without `--target`, and a lockfile made on one host satisfies
`--locked` for any target. The lockfile format has no field for this.

A build uses the packages its target needs: `[dependencies]` and the
blocks whose key matches the build's triple (`--target`, else
`[toolchain] target`, else the host), and the same for each dependency's
own manifest, evaluated with that triple. Only those are fetched, built and
linked; the others stay in the lockfile untouched. `cmod build`, `test`,
`run`, `plan`, `compile-commands` and `emit-cmake` pick them the same way.
Commands about the lockfile as a whole (`cmod vendor`, `sbom`, `deps`,
`audit`, `verify`) cover every target's packages.

The lockfile holds one package per name for every target, so a name
declared in more than one place (`[dependencies]` and target blocks, or two
target blocks) must name the same package each time: the same source
(`git` or `path`), version requirement, `branch`/`tag`/`rev`, `optional`
and `default_features`. Only `features` may differ; the features of every
declaration are locked, and a build enables those of the declarations that
match its target. A manifest that declares a name differently in two places
does not load, and the error names both tables: declare the dependency once,
or give one of the declarations another name.

## Target Build Blocks: `[target.*.build]`

A `[target.*]` table may have a `build` block (ADR 0003, section 2). It may
set only these four lists, each appended to the `[build]` list of the same
name when the key matches:

| Key | Appended to |
|---|---|
| `sources` | `[build] sources` |
| `exclude` | `[build] exclude` |
| `include_dirs` | `[build] include_dirs` |
| `extra_flags` | `[build] extra_flags` |

Any other key (`type`, `optimization`, `lto`, `parallel`, `incremental`,
`distributed`) is an error when the manifest is loaded, naming the block:
a predicate never changes what kind of artifact the package is. Platform
and config keys (`profile`, `compiler`, `feature`) are both allowed in a
block that has no `dependencies`.

Folding rules:

- Matching blocks are applied in the order of their key strings, not their
  order in the file: `cfg(profile = "debug")` before `cfg(unix)`.
- When `[build]` names no `sources` (meaning `src`) and a matching block
  adds some, `src` is kept and the block's directories follow it.
- A file is compiled when it is under a base or matching `sources`
  directory, no base or matching `exclude` pattern matches it, and the
  deepest `sources` directory holding it is not one that only a
  non-matching block names. So with the example above, `src/windows/` is
  not compiled on Linux, although the default `src` holds it.
- The blocks of a non-matching key add nothing: no sources, excludes,
  include directories or flags.
- A dependency's matching `include_dirs` reach the packages that use it,
  as its base `include_dirs` do.

The context a block is evaluated in:

| | Triple | Profile | Compiler | Features |
|---|---|---|---|---|
| `cmod build`, `test`, `run`, `compile-commands`, `plan`, `explain` | `--target`, `[toolchain] target`, or the host's | `--release` or debug | the root package's (ADR 0002) | the root's `--features` and `default` |
| A dependency (git or path) or workspace member in that build | the build's | the build's | the build's | its own, worked out for this build: the `features` every declaration of it lists, those its consumers' active features enable through `dep/feature` entries, and its `default` unless every declaration sets `default_features = false`, on down the graph (a workspace member keeps its `default`: it is also built on its own). Never the root's `--features` as such, and never the `features` recorded in `cmod.lock` |
| `cmod fmt`, `lint`, `check`, `tidy`, `status`, `verify`, `graph`, `emit-cmake`, the LSP | the host's | debug | `[toolchain] compiler`, or clang | `default` (a dependency's own, as in a build) |

A feature counts as active with every feature it enables through
`[features]`, transitively (`dep:` and `dep/feature` entries aside).
`cmod build --verbose` lists the blocks that matched for the root and for
each dependency and member. `cmod emit-cmake` writes the settings of its
context and warns that the blocks are not translated to CMake conditions.

The blocks enter no cache key themselves: what they select does, through
the sources, flags and include directories every compile is already keyed
on. A package without blocks keeps its keys.

## Validation Rules

1. **Module name must match `[module].name`**: The `export module` declaration must match the configured module name
2. **Version must be valid SemVer**: Follows `MAJOR.MINOR.PATCH` format (RFC-0006)
3. **Dependencies must be resolvable**: All external dependencies must be valid Git URLs or local paths
4. **Compatibility constraints must be satisfiable**: Toolchain requirements must be compatible
5. **Workspace configuration consistency**: Workspaces must have compatible member configurations
6. **`[target.*]` keys must be valid**: checked when the manifest is loaded, with every problem reported at once and the manifest file named. A malformed `cfg(...)`, an unknown key or bare word (`taget_os`, `linux`), a `target_family`, `profile` or `compiler` value outside its set, an unquoted value, a `feature` not declared in `[features]`, a config key in a block with `dependencies`, and a key that is neither `cfg(...)` nor a target triple are all errors. None of them evaluates to `false`.
7. **`[target.*.build]` blocks set only `sources`, `exclude`, `include_dirs` and `extra_flags`**: any other key is an error when the manifest is loaded, naming the block.

## Migration Path

Existing configurations will be automatically upgraded:
- Old `[package]` sections remain valid
- New sections are added as needed
- Deprecated fields generate warnings but continue to work

## Implementation Notes

- The schema is extensible - new sections can be added in future RFCs
- All sections are optional except for basic package identity
- Configuration is hierarchical - workspace settings can override defaults
- Validation happens early in the build process to provide clear error messages