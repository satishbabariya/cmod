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
assembly = ["arch/*.S"]             # Assembly files to build (ADR 0005); never discovered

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

[target.'cfg(all(target_arch = "x86_64", compiler = "msvc"))'.build]
assembly = ["simd_x86-64_msvc.asm"] # More assembly files (ADR 0005)

# === Generated Headers (ADR 0003) ===
# Variables for [[generate]] templates: booleans, integers or strings.
[configure]
MYLIB_ENABLE_ASSERTIONS = false
MYLIB_VERSION = "1.4.0"

# Override [configure] when the key matches; see "Generated headers".
[target.'cfg(profile = "debug")'.configure]
MYLIB_ENABLE_ASSERTIONS = true

# One header per entry, rendered with CMake configure_file syntax into
# build/<profile>/gen/include/<output> before the sources are scanned.
[[generate]]
template = "include/mylib/config.h.in"  # Relative to the package root
output = "mylib/config.h"               # Relative to the generated include directory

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

A build picks them with one walk of its dependency graph, made once where
the build sets up its context: from the package (or the workspace root and
every member) it follows each manifest's dependencies for the build's
triple, reading a path dependency's manifest from its directory and a git
dependency's from its checkout, fetched only when the walk reaches it. A
package whose manifest is not on disk keeps every dependency `cmod.lock`
lists for it. The locked packages left out are those reachable, through
`cmod.lock`, only from a non-matching block's dependencies; every other
locked package stays. The features each dependency is built with (see
[Target Build Blocks](#target-build-blocks-targetbuild)) are worked out
over the packages of that walk, from the manifests it read, so a package
only another target needs is never fetched for its manifest either. A path
dependency's own `cmod.lock` is filtered by the same walk. `--dry-run`
only looks at what is on disk, and `--offline` fails rather than fetch.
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
set only these five lists, each appended to the `[build]` list of the same
name when the key matches:

| Key | Appended to |
|---|---|
| `sources` | `[build] sources` |
| `exclude` | `[build] exclude` |
| `include_dirs` | `[build] include_dirs` |
| `extra_flags` | `[build] extra_flags` |
| `assembly` | `[build] assembly` (ADR 0005; see "Assembly sources") |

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
| `cmod emit-cmake` | `[toolchain] target`, or the host's | debug | the root package's | `default` (a dependency's own, as in a build) |
| `cmod status`, `verify`, `graph`, the LSP | the host's | debug | `[toolchain] compiler`, or clang | `default` (a dependency's own, as in a build) |
| `cmod fmt`, `lint`, `check`, `tidy` | every context at once: see below | | | |

A feature counts as active with every feature it enables through
`[features]`, transitively (`dep:` and `dep/feature` entries aside).
`cmod build --verbose` lists the blocks that matched for the root and for
each dependency and member. `cmod emit-cmake` writes the settings of its
context and warns that the blocks are not translated to CMake conditions.

The blocks enter no cache key themselves: what they select does, through
the sources, flags and include directories every compile is already keyed
on. A package without blocks keeps its keys.

### Reading every platform's sources

`cmod tidy`, `cmod fmt`, `cmod lint` and `cmod check` must see the files
of every platform, not only the host's: `cmod tidy --apply` would
otherwise remove a dependency that only another platform's sources use,
and `fmt --check` would pass over that platform's files. They read every
context at once, whatever their keys match:

- **Directories:** the base `[build] sources` (or `src`), then every
  block's `sources`, matching or not. `fmt` and `lint` also add `tests/`
  and their own `include_dirs`, and keep their own `[format]` and `[lint]`
  excludes. `tidy` also reads every block's `include_dirs` for the headers
  the package includes.
- **Files** (`tidy`, `check`): a file is read unless every place it could
  be compiled from excludes it. A file under a directory that only blocks
  name is read unless the base `exclude` or that block's own `exclude`
  matches it; when several blocks name directories that hold it, it is
  left out only if each of them excludes it. Any other file is read unless
  the base `exclude` matches it. The `exclude` of a block without `sources`
  never applies here: it only narrows what that block's context compiles,
  and the file is compiled in another context.

`cmod tidy` also counts a module or header a dependency provides on any
platform. `cmod check` classifies every platform's files and matches their
imports against every target's declared dependencies, but validates the
module graph (cycles, one interface per module, partitions) of the host's
default build: two platforms' files may each define the same module, which
no single build sees. A file of that default build that imports a module
only another platform's files define gets a warning, since building for the
host would not find it; a file only another platform builds may import any
platform's modules. The LSP keeps the default context: it describes the
build the editor's host would run.

## Assembly Sources: `assembly`

A package names the assembly files it builds in `[build] assembly` (ADR
0005). Assembly is never discovered: a `.S`, `.s` or `.asm` file that no
pattern lists is not built.

```toml
# LLVM's BLAKE3: one flavour per compiler, as its CMake picks them.
[target.'cfg(all(target_arch = "x86_64", compiler = "msvc"))'.build]
assembly = ["blake3_*_x86-64_windows_msvc.asm"]

[target.'cfg(all(target_arch = "x86_64", not(compiler = "msvc"), any(windows, target_os = "cygwin")))'.build]
assembly = ["blake3_*_x86-64_windows_gnu.S"]

[target.'cfg(all(target_arch = "x86_64", not(any(compiler = "msvc", windows, target_os = "cygwin"))))'.build]
assembly = ["blake3_*_x86-64_unix.S"]
```

- **Patterns** have `exclude`'s syntax and anchoring: each is matched
  against a file's path relative to each source directory (with `/`
  separators) and against its file name. `exclude` then removes files, as
  it does for C and C++. A `[target.*.build]` block adds patterns when its
  key matches. `tests/` is not covered, but test binaries link the
  package's assembly objects.
- **Languages.** `.S` (preprocessed) and `.s` go through the Clang or GCC
  driver, which picks the language from the extension (Darwin also
  preprocesses `.s`), with the flags a C unit gets less `-std=`,
  `-stdlib=` and module options: include directories, the generated
  include directory, dependencies' include directories, feature defines
  and `extra_flags`. Under Clang a `.s` unit also gets
  `-Wno-unused-command-line-argument`, since for Linux targets the driver
  reports `-O` and `-D` as unused. `.asm` is MASM, assembled with the
  `ml64.exe` next to `cl.exe` (there is no fallback to `PATH`) as
  `ml64 /nologo /c [/Zi] /I<dir>... /D<def>... /Fo<obj> /Ta<src>`, given
  the package's include directories and defines (`-I`, `/I`, `-D`, `/D`
  entries); its other flags are cl options and are left out, which
  `cmod build --verbose` names. x86 MASM, ARM64's `armasm64`, NASM and yasm
  are not supported.
- **Errors**, each naming the package, its manifest and the pattern or
  file: a pattern, in `[build]` or in any block whether or not it matches
  this build, that matches no file under the source directories of every
  context; a matched file that is not `.S`, `.s` or `.asm`; a `.asm` file
  under Clang or GCC; a `.S` or `.s` file under MSVC; and, under MSVC, no
  `ml64.exe` next to `cl.exe`.
- **Never cached.** No tool cmod drives lists every file an assembler reads,
  so an assembly unit is never stored in or restored from the local or
  remote cache, is assembled on every build, and is never sent to a
  distributed worker. The link key reads objects by content, so a unit that
  reassembles to the same bytes relinks nothing (an `ml64` object is hashed
  with its COFF timestamp zeroed). `--dry-run` lists such units as
  "assembly is reassembled on every build" and does not report the link
  because of them.
- **Not modules.** Assembly units are object nodes added after the module
  graph: never classified or scanned, with no imports, and their file stems
  never become module names. `cmod plan` gives them `"language": "asm"` or
  `"masm"`; C and C++ nodes have no `language`.
- **Who sees them:** `cmod build`, `plan`, `compile-commands`, `emit-cmake`
  and `explain`. `fmt`, `lint`, `tidy`, `status`, `graph`, `migrate`, the
  LSP and test discovery never do; `cmod check` and `cmod build --verbose`
  name the assembly files no pattern lists, in `[build]` or in any block.
- **Dependencies** are built from their own manifests: a dependency builds
  the assembly it lists and nothing else, and its consumers cannot change
  that.
- `compile_commands.json` lists the command the build runs for every unit,
  assembly included. `cmod emit-cmake` adds `C`, `ASM` and `ASM_MASM` to
  `LANGUAGES` as the sources need them.

## Generated Headers: `[configure]`, `[target.*.configure]`, `[[generate]]`

A package can render headers from templates at build time (ADR 0003,
sections 3 and 4).

**`[configure]`** holds variables. A value is a boolean, an integer or a
string; anything else (a float, an array, a table, a date) is an error
when the manifest is loaded, naming the variable and its table. In a
template, `true` and `false` read as `1` and `0`.

**`[target.'cfg(...)'.configure]`** sets variables over `[configure]` when
its key matches, and may add variables `[configure]` does not have. It is
evaluated in the same context as the package's `[target.*.build]` blocks
(see the table above), and may use platform and config keys (`profile`,
`compiler`, `feature`). When two matching blocks set the same variable to
different values, the build fails and names both blocks and the variable:
the result never depends on which block comes first. Two blocks setting it
to the same value are fine.

**`[[generate]]`** entries each render one template into one header:

| Key | Meaning |
|---|---|
| `template` | The template, relative to the package root. CMake `configure_file` syntax: `#cmakedefine VAR ...`, `#cmakedefine01 VAR`, `${VAR}` and `@VAR@`. |
| `output` | The header, relative to the package's generated include directory. Sources include it by this path. |

Both must be relative paths that stay inside their directory: not
absolute, no `..`, directories separated by `/`. Two entries may not write
the same `output`, compared ignoring case (on macOS and Windows outputs
that differ only in case are one file). Any other key is an error. All of this is checked when
the manifest is loaded.

The rules a build follows:

- **Where:** `<package root>/build/<profile>/gen/include/<output>`. Nothing
  is written into the source tree. Each package (the root, a workspace
  member, a path or git dependency) has its own directory, under its own
  root.
- **Include path:** the generated include directory goes on the package's
  include path *before* its `include_dirs` (so a stale checked-in copy
  cannot shadow the generated header), and on its consumers' include path,
  first among its include directories, exactly as its `include_dirs` are.
  A workspace member's own generated directory, then those of the members
  it depends on, come before every checked-in directory on its path,
  including the workspace root's. A package without `[[generate]]` entries gets no such directory, and its
  flags and cache keys do not change.
- **When:** before the package's sources are scanned (the scan
  preprocesses them), for every package the build compiles, including one
  without sources. `cmod build`, `test`, `run` and `compile-commands`
  generate (`compile-commands` also generates the headers of the path and
  git dependencies already on disk, which it does not build); `cmod build --dry-run` and `cmod explain` only report.
- **Undefined variables:** a template that uses a variable the package's
  configure variables do not define is an error listing every such name,
  naming the package and the template. CMake would read it as false or
  empty; cmod does not.
- **Writes:** each header is rendered in memory and written, through a
  temporary file renamed into place, only when its content differs from
  the file on disk. An unchanged header keeps its mtime, so nothing that
  includes it rebuilds. A header an earlier build generated that no entry
  generates any more is removed.
- **Links:** nothing is written or removed through a symbolic link. In a
  git dependency's checkout, no directory from its root down to a header
  may be a link (it fails the build: a dependency must not commit its
  `build/`), so generation stays inside the checkout. In the user's own
  packages `build/` and `build/<profile>/` may be links (a build
  directory kept elsewhere); nothing under `gen/` may.
- **Rebuilds:** no build graph edges are added. A changed header is a
  changed header: the compiler lists it among the headers each translation
  unit read (ADR 0004), so exactly the units that include it rebuild, and
  the cache key's include manifest covers its content.
- **Dry runs:** `cmod build --dry-run` lists each header and whether it
  would be written, and why: the output is missing, the template changed,
  a configure value it uses changed (named), or the file on disk was
  edited. A unit that last included a header that would change is listed
  as rebuilt.

`cmod emit-cmake` writes each entry as CMake's own `configure_file`, in a
`block()`, with `set()` for every variable the template uses at its value
in the export's context, into
`${CMAKE_CURRENT_BINARY_DIR}/cmod-gen/<target>/include`, listed first in
the target's include directories. cmod renders each template first, so a
missing variable is an error there too. When the package has
`[target.*.configure]` blocks, it warns that the values are those of the
export's context.

## Validation Rules

1. **Module name must match `[module].name`**: The `export module` declaration must match the configured module name
2. **Version must be valid SemVer**: Follows `MAJOR.MINOR.PATCH` format (RFC-0006)
3. **Dependencies must be resolvable**: All external dependencies must be valid Git URLs or local paths
4. **Compatibility constraints must be satisfiable**: Toolchain requirements must be compatible
5. **Workspace configuration consistency**: Workspaces must have compatible member configurations
6. **`[target.*]` keys must be valid**: checked when the manifest is loaded, with every problem reported at once and the manifest file named. A malformed `cfg(...)`, an unknown key or bare word (`taget_os`, `linux`), a `target_family`, `profile` or `compiler` value outside its set, an unquoted value, a `feature` not declared in `[features]`, a config key in a block with `dependencies`, and a key that is neither `cfg(...)` nor a target triple are all errors. None of them evaluates to `false`.
7. **`[target.*.build]` blocks set only `sources`, `exclude`, `include_dirs`, `extra_flags` and `assembly`**: any other key is an error when the manifest is loaded, naming the block.
10. **`assembly` patterns name assembly files**: every pattern, in `[build]` or any `[target.*.build]` block, must match a file in the source directories of every context, and only `.S`, `.s` or `.asm` files; the files a build assembles must suit its compiler (`.asm` for MSVC, `.S` and `.s` for Clang and GCC). Checked on every build, naming the package, the manifest and the pattern or file.
8. **Configure values are booleans, integers or strings**: any other value in `[configure]` or a `[target.*.configure]` block is an error when the manifest is loaded, naming the variable and the table.
9. **`[[generate]]` paths stay inside the package**: a `template` or `output` that is empty, absolute, contains `..` or `\`, or names no file, and two entries with the same `output` (ignoring case), are errors when the manifest is loaded.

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