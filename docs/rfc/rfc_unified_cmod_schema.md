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
"github.com/fmtlib/fmt" = "^10.2"     # Semantic version range
"github.com/acme/math" = { version = ">=1.0.0", features = ["simd"] }
local_utils = { path = "./utils", version = "0.1.0" }

[dev-dependencies]
"github.com/catchorg/Catch2" = "^3.4"

# Host tools that [[generate]] steps run (ADR 0006): [dependencies]
# syntax, each a `type = "binary"` package. See "Build Dependencies".
[build-dependencies]
llvm-tblgen = { git = "https://github.com/cmod-ecosystem/llvm-project", version = "^19.1" }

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
platforms = ["x86_64-linux-gnu", "arm64-macos"]  # Supported platforms

# === Toolchain Configuration ===
[toolchain]
compiler = "clang"                  # clang, gcc, msvc
version = "18.1.0"                   # Constraint, read as Cargo reads one: 18.1.0 or a later 18.x
cxx_standard = "23"                  # 20, 23, 26
stdlib = "libc++"                   # libc++, libstdc++; `import std;` with Clang off macOS needs libc++ (ADR 0009)
target = "x86_64-unknown-linux-gnu" # Target triple

# === Build Configuration ===
[build]
type = "binary"                     # binary, static-lib, shared-lib
optimization = "release"            # debug, release, size, speed
lto = true                          # Link-time optimization
parallel = true                     # false: one compile at a time (as --jobs 1)
incremental = true                  # false: rebuild everything (as --force)
sources = ["src/"]                  # Source directories (default: ["src"])
exclude = ["*_test.cc", "test/**"]  # Glob patterns to exclude from source discovery
assembly = ["arch/*.S"]             # Assembly files to build (ADR 0005); never discovered
system_libs = ["m"]                 # System libraries linked into what uses this package (ADR 0007)
frameworks = ["CoreFoundation"]     # Apple frameworks, linked on Apple targets only (ADR 0007)
public_defines = ["MYLIB_SHARED"]   # Defines for this package and every package that uses it (ADR 0008)
public_flags = ["/utf-8"]           # Flags from a fixed list, for it and its users (ADR 0008)

# === Target-Specific Dependencies (ADR 0003) ===
[target.'cfg(target_os = "linux")'.dependencies]
"github.com/axboe/liburing" = "^2.0"

[target.'cfg(all(unix, target_arch = "aarch64"))'.dependencies]
"github.com/acme/neon-kernels" = "^1.0"

[target.x86_64-pc-windows-msvc.dependencies]  # A literal target triple
"github.com/acme/win-shim" = "^1.0"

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

# Or a step that runs a [build-dependencies] tool, built for the host
# (ADR 0006); see "Tool steps". Run for local packages.
[[generate]]
tool = "llvm-tblgen"
args = ["-gen-intrinsic-enums", "-I", "{root}/include/llvm/IR", "-I", "{root}/include",
        "{input}", "-o", "{output}", "-d", "{depfile}"]
inputs = ["include/llvm/IR/Intrinsics.td"]
outputs = ["llvm/IR/IntrinsicEnums.inc"]
depfile = true

# Entries added when the key matches (ADR 0006, Amendment 1); see
# "Conditional entries". Two blocks may write one output when their
# conditions exclude each other.
[[target.'cfg(compiler = "msvc")'.generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-writer", "--long-string-literals=0", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmWriter.inc"]

# === Testing Configuration ===
[test]
framework = "catch2"                # catch2, gtest, custom
test_patterns = ["tests/**/*.cpp"]
exclude_patterns = ["tests/integration/**"]
runner = ""                         # Test runner and its arguments, a string or a list (empty = direct execution)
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

# === Publishing Configuration (experimental, ADR 0010) ===
[publish]
registry = "https://crates.cmod.io" # Future registry URL
include = ["src/**", "README.md", "LICENSE"]
exclude = ["tests/**", "examples/**", ".git/**"]
tags = ["math", "utilities"]

# === Workspace Configuration (RFC-0019) ===
[workspace]
members = ["core", "utils", "cli"]
exclude = ["examples/*"]

[workspace.dependencies]
"github.com/fmtlib/fmt" = "^10.2"     # Workspace-wide dependencies

# === Metadata (RFC-0017; experimental, ADR 0010) ===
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
verify_checksums = true              # Verify artifact checksums
trusted_sources = ["github.com/*", "gitlab.com/org/*"]  # Trusted source patterns
signing_key = "ABCDEF1234567890"    # Signing key (GPG ID, SSH key path, etc.)
signing_backend = "pgp"             # "pgp", "ssh", or "sigstore"
signature_policy = "warn"           # "none", "warn", or "require"
oidc_issuer = "https://accounts.google.com"  # OIDC issuer for Sigstore keyless signing
certificate_identity = "user@example.com"    # Certificate identity for Sigstore verification
build_tools = ["github.com/llvm/llvm-tblgen"]  # Repositories whose packages may run at build time (root only, ADR 0006)

# === Cache Configuration ===
[cache]
local_path = "~/.cache/cmod"         # Local cache directory
shared_url = "https://cache.cmod.io" # Optional shared cache
ttl = "7d"                          # Cache time-to-live

# === IDE Integration (RFC-0010; experimental, ADR 0010) ===
[ide]
lsp_server = "auto"                 # "auto", "on", or "off"
code_completion = true              # Enable code completion
diagnostics = true                  # Enable compile diagnostics
format_on_save = true              # Auto-format on save

# === Plugin Configuration (RFC-0018) ===
[plugins.my-linter]                 # One table per plugin (experimental)
path = ".cmod/plugins/linter"       # Plugin directory or executable
capabilities = ["lint", "diagnostics"]  # What the plugin may do
```

## Schema Sections

### Required Sections
- `[package]`: Basic package identity (RFC-0001)
- `[module]`: Module name and root (RFC-0002)

### Common Optional Sections
- `[dependencies]`: External dependencies (RFC-0006)
- `[build-dependencies]`: Host tools for `[[generate]]` steps (ADR 0006)
- `[toolchain]`: Compiler and build settings (RFC-0001, RFC-0008)
- `[build]`: Build configuration (RFC-0004, RFC-0007)
- `[compat]`: Compatibility constraints (RFC-0006)

### Advanced Optional Sections
- `[workspace]`: Multi-project workspaces (RFC-0019)
- `[features]`: Feature flags (RFC-0017)
- `[metadata]`: Package metadata (RFC-0017). Experimental (ADR 0010): nothing reads it yet
- `[security]`: Security settings (RFC-0009)
- `[cache]`: Cache configuration (RFC-0005, RFC-0007)
- `[ide]`: IDE integration (RFC-0010). Experimental (ADR 0010): nothing reads it yet
- `[abi]`: ABI metadata for BMI distribution. Experimental (ADR 0010): nothing reads it yet

`[compat] llvm`, `[compat] abi` and `[workspace] resolver` are no longer accepted (#249, ADR 0011): nothing ever read them, and a manifest that sets one fails to load, with an error that says to delete it.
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
`target_os = "darwin"` is an error when the manifest is loaded, which names
`macos` (ADR 0011).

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
set only these seven lists, each appended to the `[build]` list of the same
name when the key matches:

| Key | Appended to |
|---|---|
| `sources` | `[build] sources` |
| `exclude` | `[build] exclude` |
| `include_dirs` | `[build] include_dirs` |
| `extra_flags` | `[build] extra_flags` |
| `assembly` | `[build] assembly` (ADR 0005; see "Assembly sources") |
| `system_libs` | `[build] system_libs` (ADR 0007; see "System Libraries and Frameworks") |
| `frameworks` | `[build] frameworks` (ADR 0007) |
| `public_defines` | `[build] public_defines` (ADR 0008; see "Public Defines and Flags") |
| `public_flags` | `[build] public_flags` (ADR 0008) |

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

## Public Defines and Flags: `public_defines`, `public_flags`

A package names the preprocessor definitions and compiler flags that its
own compiles and those of every package using it need, as CMake's
`PUBLIC` compile definitions and options do (ADR 0008):

- **Who gets them.** The package's own compiles, and every compile of a
  package that depends on it, transitively (path, git and workspace
  dependencies, packages with nothing to compile, module interfaces as well
  as implementation units, `cmod test` binaries and host builds of build
  tools), each once, after the compile's own `extra_flags`. They are in
  `compile_commands.json`.
- **`public_defines`** entries are `NAME` or `NAME=VALUE`, passed as
  `-DNAME[=VALUE]`, which Clang, GCC and `cl` accept. `NAME` starts with an
  ASCII letter or `_` and holds only ASCII letters, digits and `_` (at most
  128 characters); `VALUE` holds printable ASCII other than spaces (at most
  256). Anything else stops the manifest from loading, naming the table,
  the key and the entry.
- **`public_flags`** entries come from a fixed list; anything else stops the
  manifest from loading. A flag reaching every compile of every user could
  otherwise add code to them (`/FI`, `-include`, `-fplugin=`). Each flag
  goes only to the compilers the list names:

  | Flag | MSVC | Clang, GCC |
  |---|---|---|
  | `/utf-8` | `/utf-8` | nothing (they read and write UTF-8 already) |

- **Rebuilds.** They are compile flags: changing them recompiles the
  package and everything that uses it. Links do not change.
- **`cmod emit-cmake`** writes `target_compile_definitions(<target> PUBLIC
  ...)` and `target_compile_options(<target> PUBLIC ...)` (`INTERFACE` for
  a package with nothing to compile); a flag for some compilers only is
  wrapped in `$<$<CXX_COMPILER_ID:...>:...>`.

## System Libraries and Frameworks: `system_libs`, `frameworks`

A package names the system libraries and Apple frameworks that whatever
uses it must link (ADR 0007):

- **Who links them.** Every executable, shared library and `cmod test`
  binary links its package's lists and those of everything it depends on,
  transitively (path, git and workspace dependencies, and packages with
  nothing to compile), each name once, where it first appears, after every
  object and archive. Where archives are grouped for GNU ld, the `-l`
  libraries join the group, so their order does not matter. A static
  library links nothing and passes them on.
- **Spelling.** Clang and GCC get `-l<name>` and, on Apple targets only
  (the triple's vendor is `apple`), `-framework <name>`. MSVC's link.exe
  gets `<name>.lib`, or the name as it is when it ends in `.lib`; it never
  gets frameworks.
- **Names only.** Each entry must start with an ASCII letter, a digit or
  `_`, hold only ASCII letters, digits and `_ . + -`, and be at most 128
  characters; anything else stops the manifest from loading, naming the
  table, the key and the entry. A fetched dependency can name a library,
  never pass its consumers' links an option.
- **Rebuilds.** The list is part of the link key: changing it relinks, and
  compile commands and cache keys do not change. A package without either
  list keeps the link key it had.
- **`cmod emit-cmake`** writes `target_link_libraries(<target> PUBLIC ...)`
  (`INTERFACE` for a package with nothing to compile). Each library is
  spelled `"$<IF:$<BOOL:${MSVC}>,<name>.lib,-l<name>>"`, so that no target
  of the same name is linked in its place. The frameworks are written as
  `"$<LINK_LIBRARY:FRAMEWORK,<name>>"` inside `if(APPLE)`.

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

## Build Dependencies: `[build-dependencies]`

`[build-dependencies]` declares the host tools a package's `[[generate]]`
steps run (ADR 0006, sections 1 and 6). An entry has exactly the syntax of
a `[dependencies]` entry (`git` with `version`, `rev`, `tag` or `branch`,
or `path`) and the same name rules.

```toml
[build-dependencies]
mkinc = { path = "../mkinc" }
llvm-tblgen = { git = "https://github.com/cmod-ecosystem/llvm-project", version = "^19.1" }
```

- **A tool, not a library.** It gives one executable to the declaring
  package's steps, and nothing else: no include directories, BMIs, objects
  or features, and it is never linked into the package.
- **Binary.** It must resolve to a `type = "binary"` package; anything else
  is an error naming the entry and its declarer, when the graph is
  resolved.
- **No shared libraries in a tool's host closure** (the tool, its
  `[dependencies]` transitively and its own build-dependencies' closures):
  tools link statically. An error names the package and how the tool
  reaches it.
- **No cycles over either kind of edge.** A package that needs itself as a
  tool, directly or through the tool's dependencies, is an error naming the
  cycle (`calc -[build]-> mkinc -> calc`). Cycles of `[dependencies]` alone
  are unchanged.
- **One name, one package**, across both kinds of edge. A name may be in
  both `[dependencies]` (or a `[target.*.dependencies]` block) and
  `[build-dependencies]` of one manifest only if both name the same
  repository or path (a load error otherwise). Across the graph, every
  declaration of a name must accept the commit the first one chose: a
  normal dependency whose constraint does not accept the version a
  build-dependency already chose fails resolution, naming both declarers.
  The root manifest's requirements and `rev`/`tag` pins steer the version
  wherever a name is resolved, from either table: where the root declares
  a name in both, the version is chosen within both (an optional
  `[dependencies]` entry no feature enables steers nothing).
- **Not optional.** `optional = true` is an error: no feature selects a
  tool. There is no `[target.*.build-dependencies]`.
- **Locked.** `cmod resolve` locks build-dependencies transitively with
  the rest of the graph, under the same rules and the same trust checks. A
  package's lock entry lists them in `build_deps`, apart from `deps`:

  ```toml
  [[package]]
  name = "calc"
  # ...
  deps = []
  build_deps = ["mkinc"]
  ```

  `build_deps` is written, and enters the lock's integrity hash, only when
  it is not empty, so a lock without build-dependencies is unchanged.
  `--locked` fails with "lockfile is outdated" when a declared
  build-dependency is not locked or a package's `build_deps` differs from
  its manifest.
- **Not built for the target.** A package only build edges reach is never
  compiled for the build's target or linked into it; one also used as a
  normal dependency is. `cmod sbom` gives such a package the CycloneDX
  scope `excluded`, `cmod deps --tree` marks build edges `(build)`, and
  `cmod audit` and `cmod vendor` include them.

The tools steps run are built for the host and run as "Tool steps"
below says.

## Tool Steps: `[[generate]]` with `tool`

A `[[generate]]` entry has either `template` (above) or `tool` (ADR 0006,
section 2), never both, and never the other form's keys:

| Key | Meaning |
|---|---|
| `tool` | A key of the same manifest's `[build-dependencies]`. |
| `args` | The argument vector. There is no shell, on any platform. |
| `inputs` | Files the step reads: relative to the package root, or starting with `{dep:<name>}/`. No globs, absolute paths, `..`, `\`, or paths under `build/`. Existence is checked when the step runs. May be empty. |
| `outputs` | The headers it writes, relative to the generated include directory, under the rules of template outputs. At least one. Template and step outputs share one namespace: no output may be written twice. |
| `depfile` | `true` when the tool writes a Make-format depfile at `{depfile}`. Default `false`. |

**Placeholders** in `args` expand to absolute paths when the step runs.
`{{` and `}}` are literal braces; any other `{name}` is an error when the
manifest is loaded.

| Placeholder | Expands to | Load-time rule |
|---|---|---|
| `{input}` | the only declared input | exactly one input |
| `{inputs}` | each input, as its own argument | a whole argument |
| `{output}` | the only declared output, at its staging path | exactly one output |
| `{outputs}` | each output, as its own argument | a whole argument |
| `{depfile}` | where the tool writes its depfile | only with `depfile = true`, which needs it |
| `{root}` | the package root | |
| `{dep:<name>}` | the root of `<name>` | a key of this manifest's `[dependencies]` or `[build-dependencies]` |
| `{gen}` | the staging output directory | |

A dependency declared only in `[target.*.dependencies]` cannot be named by
`{dep:<name>}`, in `args` or `inputs`: a step runs for every target, and
such a package is not there for every target.

Every error names the step by its place among the package's `[[generate]]`
entries, counted from 1, and its first output, with the offending value:
``[[generate]] step 2 (`calc/ops.inc`): tool `mkinc` is not a key of
[build-dependencies]``.

**Running a step.** Per package, in the build's order: the tools its steps
run are built for the host, its templates are rendered, its steps run,
then its sources are scanned (`build`, `test`, `run`; `compile-commands`
runs a step only when its tool is already built and up to date, and warns
otherwise, and its database describes the host builds of local tools and
their local host closures with the host triple as `--target`; the LSP
server never runs one).

- **Host build.** The tool's package and its host closure are built in
  `release` with the root's compiler family, for the host triple (the
  host compiler's default: Clang's `-print-target-triple`, GCC's
  `-dumpmachine`, the `Host<arch>` directory of MSVC's `cl.exe`;
  `HOST_TARGET` overrides it), with their own settings and their
  host-side features, and nothing of the root's sysroot, target,
  `--features` or PIC. `HOST_CXX`, when set, is the host compiler driver
  for every family (the host triple is then asked of it); otherwise Clang
  uses the target build's driver with `--target=<host triple>`, and GCC
  uses `CXX` only in a native build. A local package's host build goes to
  `<package root>/build/host/<triple>-<compiler>/`; the tool is
  `<that directory>/<package name>` (`.exe` on Windows). The hash of the
  linked executable is recorded; a tool that no longer matches it is
  relinked before a step runs it. Host compiles use the artifact cache
  under keys with the host triple, `release` and the host compiler's
  version; target keys do not change.
- **The run.** `<tool> <args...>`, no shell, in an empty
  `build/<profile>/gen/.steps/<n>/` holding `tmp/`; stdin is the null
  device; output is captured (shown on failure and with `--verbose`); no
  time limit. The environment is cleared to `PATH`; on Windows
  `SystemRoot`, `windir`, `PATHEXT` and `COMSPEC`; `TMPDIR`, `TMP` and
  `TEMP` (the staging `tmp/`); `LC_ALL=C`, `SOURCE_DATE_EPOCH=0`,
  `CMOD_HOST`, `CMOD_TARGET`, `CMOD_PROFILE`, `CMOD_COMPILER` and
  `CMOD_PACKAGE`.
- **Checks.** A non-zero exit fails the build with the tool, its
  arguments and its stderr. Each declared output must exist as a regular
  file; any other file left in staging but the depfile and `tmp/` is an
  undeclared output; with `depfile = true` the depfile must exist, and the
  files it names are inputs too. Each fails the build naming the step, and
  installs nothing.
- **Install.** Each output is compared with the installed one under
  `build/<profile>/gen/include/` and written only when it differs, never
  through a symbolic link. Outputs never enter the artifact cache.
- **Incremental.** `.cmod-generate.json` keeps per step the tool's hash,
  the arguments and environment (but `PATH`) with package roots and the
  build directory as markers, declared inputs' and depfile inputs' hash
  and mtime, and each output's hash. A step reruns when an output is
  missing or edited, the tool, arguments or environment changed, an input
  changed (mtime, then hash), the step is new, or with `--force`.
- `build --dry-run` runs nothing and reports each step with its reason;
  `cmod plan` lists the root's steps in a `generate` array (the plan is
  then an object with `nodes` and `generate`); `cmod explain` names the
  step behind an included header it would write again.
- **`cmod emit-cmake`** writes `add_executable` for every tool a step
  runs, whatever reaches it, never linked, and LLVM's `LLVM_TABLEGEN`
  pattern for each: a `<TOOL>_EXECUTABLE` cache variable (the target name
  upper-cased, other characters `_`). When it is set, steps run it and
  the tool's target leaves `all`; a library only tools link (none of the
  exported packages reach it) is always out of `all`, built only when a
  tool target that links it is; when it is empty and
  `CMAKE_CROSSCOMPILING` is true, configuring fails with a `FATAL_ERROR`
  naming it; otherwise steps run `$<TARGET_FILE:<tool>>` and depend on the
  target. Each step is an `add_custom_command(OUTPUT ... COMMAND ...
  DEPENDS <inputs> VERBATIM)`, with `DEPFILE` for `depfile = true`,
  writing into the package's generated include directory in the build
  tree, which the package gets as an include directory; a custom target
  and `add_dependencies` order the package after its outputs. Paths are
  absolute (`${CMAKE_CURRENT_SOURCE_DIR}`-relative under the export).
  A fetched package's steps and tools are exported only with consent
  (below), failing with the same error otherwise.

**Consent for fetched packages** (ADR 0006 section 9). Steps of the root,
workspace members and path dependencies reached only through them run
as they are. A fetched package, one reached through a git or vendored
package whatever its own declaration, or one inside a git checkout or
vendored copy even when a local package declares it by path, that has a
step, is a tool, or is in a tool's host closure runs only when the root
manifest's `[security] build_tools` lists its repository: the normalised
URL its lock entry was resolved from (for a path sub-package, its git
package's), exactly, and the URL its checkout was cloned from must be the
same. Otherwise the build fails before any tool is built or step runs
(exit code 3), listing each such package with its repository, locked
commit, steps, the tool's host closure, and the line to add;
`compile-commands` warns and skips the step. A `cmod resolve`, `update`
or `add` that changes the commit of such a package, or adds a package to a
locked tool's host closure, fails unless given `--allow-build-tools`. A
fetched tool and its host closure build in
`<root>/build/host/<triple>-<compiler>/<name>-<commit, 12 hex>/`, outside
their checkouts.

**Cross builds** (`--target` or `[toolchain] target` naming another
platform than the host) build tools for the host as above; a step sees
the target as `CMOD_TARGET` and the host as `CMOD_HOST`. Two cases fail
up front, before anything is built: a GCC build with steps and no
`HOST_CXX` that is not native (another target, a `CXX` that does not
build for the machine cmod runs on, or a `HOST_TARGET` `CXX` does not
build for), naming `HOST_CXX`; and any MSVC cross build with steps (a
`cl.exe` under `Host<a>\<b>` with `a` and `b` different, or another
target), with `HOST_CXX` or not (ADR 0006, Open question 10).

## Conditional Entries: `[[target.*.generate]]`

A `[target.*]` table may hold `[[generate]]` entries of either form (ADR
0006, Amendment 1), under the same keys and load-time rules:

```toml
[[target.'cfg(not(compiler = "msvc"))'.generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-writer", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmWriter.inc"]

[[target.'cfg(compiler = "msvc")'.generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-writer", "--long-string-literals=0", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmWriter.inc"]
```

- **Blocks only add.** A build's entries are `[[generate]]`'s, then those
  of each matching block, blocks in the order of their key strings. A
  block cannot remove or replace a base entry.
- **The context** is the one the package's `[target.*.build]` blocks are
  evaluated in, so `compiler`, `profile` and `feature` can select an entry.
- **Outputs.** A block may not write an output `[[generate]]` or the same
  block writes: an error when the manifest is loaded. Two blocks may write
  one output; when both match a build, the build fails naming the output
  and both blocks.
- **Every block counts, matching or not,** for the package's generated
  include directory (so its consumers' include paths do not depend on the
  context), for consent and `cmod audit`, for the host build check of a
  cross build, and for `cmod tidy`. Only the matching blocks' tools are
  built, and only their entries run. An output that a block wrote in an
  earlier build, and that no entry writes now, is removed.
- A block's step is named `[target.'<key>'.generate] step <n>
  (`<first output>`)`, `<n>` counted from 1 within the block. `cmod build
  --verbose` lists the matching blocks. `cmod emit-cmake` writes the entries
  of the host's debug build and warns that CMake gets no conditions for
  the blocks.

## Validation Rules

1. **Module name must match `[module].name`**: The `export module` declaration must match the configured module name
2. **Version must be valid SemVer**: Follows `MAJOR.MINOR.PATCH` format (RFC-0006)
3. **Dependencies must be resolvable**: All external dependencies must be valid Git URLs or local paths
4. **Compatibility constraints must be satisfiable**: Toolchain requirements must be compatible
5. **Workspace configuration consistency**: Workspaces must have compatible member configurations
6. **`[target.*]` keys must be valid**: checked when the manifest is loaded, with every problem reported at once and the manifest file named. A malformed `cfg(...)`, an unknown key or bare word (`taget_os`, `linux`), a `target_family`, `profile` or `compiler` value outside its set, an unquoted value, a `feature` not declared in `[features]`, a config key in a block with `dependencies`, and a key that is neither `cfg(...)` nor a target triple are all errors. None of them evaluates to `false`.
15. **A `[target.*]` table holds only `dependencies`, `build`, `configure` and `generate`**: any other key is an error when the manifest is loaded, naming the table and the key.
16. **Every key is one this schema defines** (ADR 0010): any other key, at the top level or inside a section (`[build]`, `[test]`, a dependency table, ...), is an error when the manifest is loaded, naming the nearest key when it looks like a typo (`[bulid]`: "did you mean `build`?"). Tables whose keys are user-chosen names (`[features]`, `[configure]`, the dependency tables, `[workspace.dependencies]`, `[metadata.links]`, `[plugins]`) take any name.
7. **`[target.*.build]` blocks set only `sources`, `exclude`, `include_dirs`, `extra_flags`, `assembly`, `system_libs`, `frameworks`, `public_defines` and `public_flags`**: any other key is an error when the manifest is loaded, naming the block.
13. **`system_libs` and `frameworks` entries are names** (ADR 0007): in `[build]` and every `[target.*.build]` block, an entry that is empty, longer than 128 characters, starts with anything but an ASCII letter, digit or `_`, or holds anything but ASCII letters, digits and `_ . + -` is an error when the manifest is loaded, naming the table, the key and the entry.
14. **`public_defines` entries are macro definitions and `public_flags` entries come from cmod's list** (ADR 0008): in `[build]` and every `[target.*.build]` block, a define that is not `NAME` or `NAME=VALUE` (see "Public Defines and Flags"), and a flag that is not in the list, is an error when the manifest is loaded, naming the table, the key and the entry.
10. **`assembly` patterns name assembly files**: every pattern, in `[build]` or any `[target.*.build]` block, must match a file in the source directories of every context, and only `.S`, `.s` or `.asm` files; the files a build assembles must suit its compiler (`.asm` for MSVC, `.S` and `.s` for Clang and GCC). Checked on every build, naming the package, the manifest and the pattern or file.
11. **`[security] build_tools` entries name one repository each**: in the root manifest, each entry must parse as a repository URL and have no `*`; otherwise the manifest fails to load, naming the entry. A dependency's `[security]` is not read.
8. **Configure values are booleans, integers or strings**: any other value in `[configure]` or a `[target.*.configure]` block is an error when the manifest is loaded, naming the variable and the table.
9. **`[[generate]]` paths stay inside the package**: a `template` or `output` that is empty, absolute, contains `..` or `\`, or names no file, and two entries with the same `output` (ignoring case), are errors when the manifest is loaded. The same holds for every `[[target.*.generate]]` block, whose entries are also checked against `[[generate]]`'s; two blocks that write one output fail only a build both match.
11. **`[[generate]]` and `[[target.*.generate]]` tool steps are checked when the manifest is loaded** (ADR 0006): `tool` is a `[build-dependencies]` key; `args` use only the placeholders of "Tool steps", with their rules; `inputs` and `outputs` follow the rules there. Each error names the step and the value.
12. **`[build-dependencies]` are binaries, without shared libraries or cycles** (ADR 0006): checked when the graph is resolved, naming the entry, the package or the cycle.

## Migration Path

Existing configurations will be automatically upgraded:
- Old `[package]` sections remain valid
- New sections are added as needed
- A deprecated field warns before a later release refuses it (ADR 0010, ADR 0011)

## Implementation Notes

- The schema is extensible - new sections can be added in future RFCs
- All sections are optional except for basic package identity
- Configuration is hierarchical - workspace settings can override defaults
- Validation happens early in the build process to provide clear error messages