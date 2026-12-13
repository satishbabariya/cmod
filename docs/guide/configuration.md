# Configuration Reference

cmod projects are configured through a `cmod.toml` manifest file at the project root. This document covers every available section and field.

A key that is not one of those documented below is an error when the manifest is loaded, at the top level or inside a section, so a misspelt key is not silently ignored. `[bulid]` fails with "`bulid` is not a key of cmod.toml (did you mean `build`?)", and `typ = "binary"` in `[build]` with "unknown field `typ`, expected one of ... (did you mean `type`?)". Only the tables whose keys are yours, such as `[features]`, `[configure]`, the dependency tables and `[metadata.links]`, take any key.

## `[package]`

Required. Basic project metadata.

```toml
[package]
name = "my-project"          # Required. Project name (alphanumeric, _, -)
version = "1.0.0"            # Required. Semantic version (semver)
edition = "2023"             # Optional. C++ module edition year
description = "My library"   # Optional. Short description
authors = ["Jane <j@x.com>"] # Optional. List of authors
license = "MIT"              # Optional. SPDX license identifier
repository = "https://github.com/user/repo"  # Optional. Source repository
homepage = "https://example.com"             # Optional. Project homepage
```

**Validation rules:**
- `name` must contain only alphanumeric characters, `_`, and `-`
- `version` must be valid semver (e.g., `1.0.0`, `0.1.0-alpha.1`)

## `[module]`

Optional. Defines the C++20 module identity.

```toml
[module]
name = "com.github.user.my_math"   # Module name in reverse-domain format
root = "src/lib.cppm"               # Path to the primary module interface unit
```

**Module naming conventions:**
- Git-hosted modules use reverse-domain Git path: `github.fmtlib.fmt`
- Local-only modules use the `local.*` prefix: `local.hello`
- Reserved prefixes: `std.*` and `stdx.*` are reserved for the C++ standard

## `[dependencies]`

Git-native dependencies. Keys are Git URL paths; values are version constraints or detailed specifications.

```toml
[dependencies]
# Simple version constraint (key is the Git URL path)
"github.com/fmtlib/fmt" = "^10.2"

# Detailed dependency with options
"github.com/nlohmann/json" = { version = "^3.11", features = ["diagnostics"] }

# Pin to a specific branch
"github.com/acme/utils" = { version = "^1.0", branch = "stable" }

# Pin to an exact revision
"github.com/acme/core" = { rev = "a1b2c3d4e5f6" }

# Pin to a specific tag
"github.com/acme/core" = { tag = "v2.0.0" }

# Local path dependency
my_utils = { path = "./libs/utils" }

# Explicit Git URL (when key differs from URL)
math = { git = "https://github.com/acme/math.git", version = "^1.0" }

# Optional dependency (only included when feature is enabled)
simd_accel = { version = "^1.0", optional = true }

# Inherit from workspace
"github.com/fmtlib/fmt" = { workspace = true }

# Disable default features
"github.com/acme/lib" = { version = "^1.0", default_features = false, features = ["core"] }
```

**Dependency fields:**

| Field | Type | Description |
|-------|------|-------------|
| `version` | string | Semver constraint (e.g., `"^1.2"`, `"~1.0"`, `">=1.0,<2.0"`) |
| `git` | string | Explicit Git URL |
| `branch` | string | Git branch name |
| `rev` | string | Exact Git commit hash |
| `tag` | string | Git tag name |
| `path` | string | Local filesystem path |
| `features` | list | Features to enable |
| `optional` | bool | Only include when activated by a feature (default: `false`) |
| `default_features` | bool | Use the dependency's default features (default: `true`) |
| `workspace` | bool | Inherit version/details from `[workspace.dependencies]` (default: `false`) |

**Constraint:** A dependency cannot specify both `git` and `path`.

## `[dev-dependencies]`

Dependencies used only for testing. Same format as `[dependencies]`.

```toml
[dev-dependencies]
"github.com/catchorg/Catch2" = "^3.4"
```

## `[build-dependencies]`

Host tools a package's `[[generate]]` steps run, such as a code generator
(ADR 0006). Same format and name rules as `[dependencies]`.

```toml
[build-dependencies]
mkinc = { path = "../mkinc" }
"github.com/acme/codegen" = "^1.0"
```

- Each must be a `type = "binary"` package. It is a tool, not a library: it
  is never linked into your package and gives it no headers or modules.
- No package a tool needs (its dependencies, transitively, and its own
  tools) may be a `shared-lib`, and a package cannot need itself as a tool.
- `cmod resolve` locks build-dependencies like the rest of the graph. A
  package's lock entry lists its tools in `build_deps`, apart from `deps`;
  `--locked` reports a lock without them as outdated. A name is one package
  across both tables: declaring it in `[dependencies]` too must name the
  same repository or path, and every declaration must accept the version
  chosen. Your package's own requirements in either table bound that
  choice wherever the name is resolved.
- `optional = true` is not allowed here, and there is no
  `[target.*.build-dependencies]`.
- A package only build-dependencies reach is never compiled for your
  target or linked in. `cmod sbom` marks it `"scope": "excluded"`.
  `cmod deps --tree` marks the edge `(build)`, and so do `cmod deps` (the
  packages only tools need), `cmod deps --why` and `cmod deps --conflicts`
  (requirements through a tool); `cmod graph` shows the package's own
  build-dependencies as build edges.

A tool is built for the host, not for your target, when a generator step
runs it; see [Generator steps](#generator-steps). A fetched tool (from a git
or vendored package) is built and run only when the root's
`[security] build_tools` lists its repository: see "Fetched packages need
your consent" there.

## `[features]`

Feature flags for conditional compilation.

```toml
[features]
default = ["logging"]
logging = []
simd = ["simd_accel"]    # Enables the optional "simd_accel" dependency
full = ["logging", "simd"]
```

Enable features via CLI: `cmod build --features logging,simd`

## `[compat]`

Compatibility constraints.

```toml
[compat]
cpp = ">=20"                        # Minimum C++ standard
llvm = ">=17"                       # Minimum LLVM version
abi = "itanium"                     # ABI variant: "itanium" or "msvc"
platforms = ["linux", "macos"]      # Supported platforms
```

## `[toolchain]`

Compiler and build toolchain configuration.

```toml
[toolchain]
compiler = "clang"                          # "clang" (default), "gcc", or "msvc"
version = "18.1.0"                          # Compiler version requirement
cxx_standard = "20"                         # C++ standard: "20" or "23"
stdlib = "libc++"                           # Standard library: "libc++" or "libstdc++"
target = "aarch64-unknown-linux-gnu"        # Target triple for cross-compilation
sysroot = "/opt/aarch64-sysroot"            # Sysroot path for cross-compilation
```

## `[build]`

Build configuration.

```toml
[build]
type = "binary"          # "binary" (default), "static-lib", or "shared-lib"
optimization = "debug"   # "debug" (default), "release", "size", or "speed"
lto = false              # Link-time optimization (default: false)
parallel = true          # Parallel compilation (default: true)
incremental = true       # Incremental builds (default: true)
sources = ["src/"]       # Source directories (default: ["src"])
exclude = ["*_test.cc"]  # Glob patterns to exclude from source discovery
include_dirs = ["include/", "third_party/"]  # Additional include directories
extra_flags = ["-Wall", "-Wextra"]           # Extra compiler flags
assembly = ["arch/*.S"]  # Assembly files to build (default: none)
system_libs = ["m"]      # System libraries to link (default: none)
frameworks = ["CoreFoundation"]  # Apple frameworks to link (default: none)
public_defines = ["MYLIB_SHARED"]  # Defines for it and what uses it (default: none)
public_flags = ["/utf-8"]          # Flags for it and what uses it (default: none)
```

`sources`, `exclude`, `include_dirs`, `extra_flags`, `assembly`,
`system_libs`, `frameworks`, `public_defines` and `public_flags` can also
depend on the platform, the profile, the compiler or a feature: see
[Conditional build settings](#conditional-build-settings).

### Defines and flags for the code that uses a package

`extra_flags` are a package's own. When the code that uses a library
needs a definition too, because the library's headers test it, the
library names it in `public_defines`; cmod adds it to the library's own
compiles and to every compile of a package that uses it, directly or
through other packages (ADR 0008), as CMake's `PUBLIC` does:

```toml
[build]
# spdlog built as a library over an external fmt: its users' compiles must
# agree, or they build spdlog header-only over its bundled fmt.
public_defines = ["SPDLOG_COMPILED_LIB", "SPDLOG_FMT_EXTERNAL"]
# fmt's headers require it with MSVC; Clang and GCC get nothing.
public_flags = ["/utf-8"]
```

- `public_defines` entries are `NAME` or `NAME=VALUE`, passed as `-D`.
  `NAME` is an identifier; `VALUE` has no spaces. Anything else stops the
  manifest from loading.
- `public_flags` accepts only flags cmod knows to be safe in every compile
  of every package that uses the library, each passed only to the
  compilers that need it. Today that is `/utf-8`, for MSVC. A flag that
  could add code to those compiles, such as `-include` or `/FI`, is never
  accepted.
- Changing either list recompiles the package and everything that uses it.
- `cmod emit-cmake` writes them as `target_compile_definitions` and
  `target_compile_options`, `PUBLIC`.
- Older cmod versions ignore both keys in `[build]` and reject them in a
  `[target.*.build]` block.

### System libraries and frameworks

A library that calls into a system library names it, and cmod links it
into every executable, shared library and test that uses the library,
directly or through other packages (ADR 0007):

```toml
[build]
frameworks = ["CoreFoundation"]     # -framework CoreFoundation, on Apple targets only

[target.'cfg(target_os = "linux")'.build]
system_libs = ["dl"]                # -ldl

[target.'cfg(windows)'.build]
system_libs = ["bcrypt"]            # bcrypt.lib with MSVC, -lbcrypt otherwise
```

- `system_libs` are found on the linker's own search path; they are not
  cmod packages. Each is linked on every target its table applies to, so
  put a platform's libraries in a `[target.'cfg(...)'.build]` block.
- `frameworks` are linked only when building for an Apple platform and
  ignored elsewhere, so they can go in plain `[build]`.
- Each entry is a name, not a flag: it starts with a letter, a digit or
  `_`, and holds only letters, digits and `_ . + -`. Anything else, such as
  `-Wl,...` or a path, stops the manifest from loading.
- They come after every object and archive on the link line, each once.
  With GNU ld they join the archives' `--start-group`, so the order in which
  packages name them does not matter.
  A static library links nothing itself: it passes them on to whatever
  links it, as a package with nothing to compile does.
- Changing either list relinks; it never recompiles.
- `cmod emit-cmake` writes them as `target_link_libraries(... PUBLIC ...)`,
  each library spelled out (`-l<name>`, or `<name>.lib` with MSVC), the
  frameworks inside `if(APPLE)`.
- Older cmod versions ignore both keys in `[build]` and reject them in a
  `[target.*.build]` block.

### Assembly sources

cmod builds the assembly files `assembly` names, and no others: unlike C
and C++ sources, they are never discovered, so stray `.S` files, and a
dependency's files for other platforms, are never assembled.

```toml
[build]
assembly = ["arch/*.S", "crc32_arm.s"]
exclude = ["arch/old_*.S"]
```

- Each pattern is matched, like `exclude`, against a file's path relative
  to a source directory and against its name; `exclude` still applies.
- `.S` and `.s` files are built by Clang or GCC, with your include
  directories, defines and `extra_flags` (not `-std=` or `-stdlib=`).
  `.asm` files are MASM, built under `compiler = "msvc"` by the `ml64.exe`
  next to `cl.exe`, with your include directories and defines only.
- Choose files per compiler or platform with `[target.*.build]` blocks,
  as LLVM chooses BLAKE3's:
  `cfg(compiler = "msvc")` for `.asm`, `cfg(not(compiler = "msvc"))` for
  `.S`.
- It is an error, naming the package and the pattern or file, when a
  pattern matches no file (a pattern in a block for another platform is
  checked too, so a typo fails everywhere), a pattern matches a file that
  is not `.S`, `.s` or `.asm`, or a build would assemble `.asm` with Clang
  or GCC, or `.S`/`.s` with MSVC.
- Assembly is assembled on every build and never cached: no assembler
  reports every file it reads. A build that reassembles the same bytes does
  not relink. `cmod build --verbose` prints an `Assembled` line per file,
  and `--dry-run` lists them as "assembly is reassembled on every build".
- `cmod check` and `cmod build --verbose` name `.S`, `.s` and `.asm` files
  no pattern lists. `cmod fmt`, `lint` and `tidy` never read assembly.

### `[build.distributed]`

Distributed build configuration.

```toml
[build.distributed]
enabled = false                                      # Enable distributed builds
workers = ["https://w1.example.com:8443"]            # Worker endpoint URLs
scheduler = "least_loaded"                           # "least_loaded", "round_robin", "target_affinity"
auth_token_env = "CMOD_DISTRIBUTED_AUTH_TOKEN"       # Env var for auth token
task_timeout = 300                                   # Per-task timeout in seconds
```

## `[test]`

Test configuration. See the [Testing guide](testing.md) for full details.

```toml
[test]
framework = "catch2"                         # Test framework hint: "catch2", "gtest", "custom"
test_patterns = ["tests/**/*.cpp"]           # File patterns for test discovery
exclude_patterns = ["tests/bench_*.cpp"]     # Patterns to exclude from tests
runner = "valgrind --leak-check=full"        # Custom test runner command (empty = direct execution)
extra_flags = ["-fsanitize=address"]         # Extra compiler flags for test builds only
timeout = 300                                # Per-test timeout in seconds (0 = no timeout)
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `framework` | string | `"custom"` | Framework hint: `"catch2"`, `"gtest"`, `"custom"` |
| `test_patterns` | list | `["tests/**/*.cpp"]` | Glob patterns for test file discovery |
| `exclude_patterns` | list | `[]` | Glob patterns to exclude from test discovery |
| `runner` | string | `""` | Custom test runner command; receives test binary path as argument |
| `extra_flags` | list | `[]` | Extra compiler flags applied only to test builds |
| `timeout` | integer | `300` | Per-test timeout in seconds (`0` = no timeout) |

## `[format]`

Formatting configuration for `cmod fmt`.

```toml
[format]
include_dirs = ["tests", "benchmarks"]  # Additional directories to format (merged with src_dirs)
exclude = ["generated/**"]              # Glob patterns to exclude from formatting
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `include_dirs` | list | `[]` | Extra directories to format (in addition to `src/` and `tests/`) |
| `exclude` | list | `[]` | Glob patterns to exclude from formatting |

By default, `cmod fmt` scans `src/` and `tests/`. Use `include_dirs` to add more directories.

## `[lint]`

Linting configuration for `cmod lint`.

```toml
[lint]
include_dirs = ["tests", "benchmarks"]  # Additional directories to lint (merged with src_dirs)
exclude = ["generated/**"]              # Glob patterns to exclude from linting
max_line_length = 100                   # Maximum line length (default: 120)
clang_tidy = true                       # Enable clang-tidy integration (default: false)
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `include_dirs` | list | `[]` | Extra directories to lint (in addition to `src/` and `tests/`) |
| `exclude` | list | `[]` | Glob patterns to exclude from linting |
| `max_line_length` | integer | `120` | Maximum line length for the "line too long" rule |
| `clang_tidy` | boolean | `false` | Enable clang-tidy integration |

By default, `cmod lint` scans `src/` and `tests/`. Use `--deny-warnings` to treat warnings as errors.

## `[cache]`

Build cache configuration.

```toml
[cache]
local_path = "~/.cache/cmod"            # Local cache directory (default: system cache dir)
shared_url = "https://cache.example.com" # Remote cache URL
ttl = "7d"                               # Cache entry time-to-live (e.g., "7d", "24h")
max_size = "1G"                          # Maximum cache size (e.g., "500M", "2G")
auth_token_env = "CMOD_CACHE_AUTH_TOKEN" # Env var for remote cache auth
timeout = 30                             # HTTP timeout in seconds (default: 30)
retries = 3                              # Retry attempts for remote operations (default: 3)
compression = true                       # Compress with zstd before upload (default: true)
```

## `[security]`

Security and signing configuration.

```toml
[security]
signing_key = "ABCD1234"                             # Signing key ID
signing_backend = "pgp"                              # "pgp", "ssh", or "sigstore"
verify_checksums = true                              # Verify content hashes on fetch
trusted_sources = ["github.com/*", "gitlab.com/org/*"]  # Trusted source patterns
signature_policy = "warn"                            # "none", "warn", or "require"
oidc_issuer = "https://accounts.google.com"          # OIDC issuer for Sigstore
certificate_identity = "user@example.com"            # Certificate identity for Sigstore
```

## `[publish]`

Publishing configuration for releases.

```toml
[publish]
registry = "https://registry.example.com"   # Target registry
include = ["src/**", "cmod.toml", "LICENSE"] # Files to include
exclude = ["tests/**", ".git"]              # Files to exclude
tags = ["v1.0.0", "latest"]                 # Release tags
```

`registry` is the Git repository of the registry index. It is checked as a
dependency's URL is before anything is cloned, fetched or pushed: an
ambiguous URL (two `@` in the authority, a `..` path segment, whitespace,
`?`, `#` and so on), plain `http://`, `git://` and a local path are
refused, and `cmod publish` warns naming `[publish] registry` after making
the tag. A local registry is allowed with `CMOD_ALLOW_LOCAL_GIT_URLS=1`, as
a local dependency is.

## `[hooks]`

Build lifecycle hooks. Shell commands that run at specific points. A non-zero exit code fails the build.

```toml
[hooks]
pre-build = "echo 'Starting build...'"
post-build = "echo 'Build complete!'"
pre-test = "echo 'Running tests...'"
post-test = "echo 'Tests done.'"
pre-resolve = "echo 'Resolving deps...'"
pre-publish = "./scripts/validate-release.sh"
```

## `[workspace]`

Workspace (monorepo) configuration. See the [Workspaces guide](workspaces.md) for details.

```toml
[workspace]
name = "my-workspace"
version = "0.1.0"                # Unified version for all members (optional)
members = ["core", "utils", "app"]
exclude = ["experimental/*"]
resolver = "2"

[workspace.dependencies]
"github.com/fmtlib/fmt" = "^10.2"

[workspace.patch]
fmt = { path = "../my-local-fmt" }  # Override for local development
```

## `[metadata]`

Project metadata for discoverability.

```toml
[metadata]
category = "math"
keywords = ["linear-algebra", "simd"]
documentation = "https://docs.example.com"
readme = "README.md"

[metadata.links]
homepage = "https://example.com"
issues = "https://example.com/issues"
```

## `[ide]`

IDE integration settings.

```toml
[ide]
lsp_server = "auto"       # "auto", "on", or "off"
code_completion = true     # Enable code completion
diagnostics = true         # Enable real-time diagnostics
format_on_save = true      # Format files on save
```

## `[plugins]`

Plugin configuration. Each key is a plugin name.

```toml
[plugins.my-linter]
path = ".cmod/plugins/linter"
capabilities = ["lint", "diagnostics"]

[plugins.code-gen]
path = "/usr/local/lib/cmod-plugins/codegen"
capabilities = ["build-hook"]
```

## `[abi]`

ABI compatibility metadata for BMI distribution.

```toml
[abi]
version = "1.0"                          # ABI version
variant = "itanium"                      # "itanium" or "msvc"
stable = true                            # Stable ABI guarantee
min_cpp_standard = "20"                  # Minimum C++ standard for ABI compat
verified_platforms = ["x86_64-linux-gnu", "arm64-apple-darwin"]
breaking_changes = ["Removed foo::bar() in v1.0"]
```

## Target-Specific Dependencies

Use `cfg()` expressions to conditionally include dependencies by platform:

```toml
[target.'cfg(target_os = "linux")'.dependencies]
liburing = "^2.0"

[target.'cfg(windows)'.dependencies]
winapi = "^0.3"

[target.'cfg(all(target_os = "linux", target_arch = "x86_64"))'.dependencies]
intel-intrinsics = "^1.0"

[target.'cfg(any(target_os = "linux", target_os = "macos"))'.dependencies]
posix-utils = "^1.0"

[target.'cfg(not(windows))'.dependencies]
unix-utils = "^1.0"
```

**Supported `cfg()` predicates:**
- `target_os` — `"linux"`, `"macos"`, `"windows"`, `"freebsd"`, etc.
- `target_arch` — `"x86_64"`, `"aarch64"`, etc.
- `target_family` — `"unix"` or `"windows"`
- `target_env` — `"gnu"`, `"msvc"`, `"musl"`, etc.
- `unix` — shorthand for `target_family = "unix"`
- `windows` — shorthand for `target_family = "windows"`

**Combinators:** `all(...)`, `any(...)`, `not(...)`

The target triple is normalised before matching: on Apple Silicon
(`arm64-apple-darwin`), `target_arch = "aarch64"` and `target_os = "macos"`
both match. `target_os = "darwin"` still matches macOS but is deprecated, and
cmod warns about it.

An unknown key or word is an error when the manifest is loaded, not a
condition that is silently false: `cfg(taget_os = "linux")` fails with
"unknown cfg key `taget_os` (did you mean `target_os`?)". `profile`,
`compiler` and `feature` are not allowed in a `dependencies` block; use an
optional dependency and `dep:` in `[features]` instead. See the
[schema reference](../rfc/rfc_unified_cmod_schema.md#target-keys-cfg) for the
full list of keys.

You can also use a literal target triple as the key:

```toml
[target.'x86_64-unknown-linux-gnu'.dependencies]
linux-x64-specific = "^1.0"
```

## Conditional build settings

A `[target.*]` table can also have a `build` block. When its key matches,
its lists are appended to `[build]`:

```toml
[build]
type = "static-lib"
include_dirs = ["include"]

[target.'cfg(unix)'.build]
sources = ["src/unix"]
extra_flags = ["-pthread"]

[target.'cfg(windows)'.build]
sources = ["src/windows"]
exclude = ["*_posix.cpp"]

[target.'cfg(profile = "debug")'.build]
extra_flags = ["-DMYLIB_ENABLE_ASSERTIONS=1"]
```

- A block may set only `sources`, `exclude`, `include_dirs`, `extra_flags`
  and `assembly`. `type`, `optimization`, `lto` and the other `[build]` keys
  are an error in a block, so a condition never changes what kind of
  artifact the package is.
- Besides the platform keys above, a build block can test `profile`
  (`"debug"`, `"release"`), `compiler` (`"clang"`, `"gcc"`, `"msvc"`) and
  `feature` (a feature declared in `[features]`).
- Matching blocks apply in the order of their keys as strings, whatever
  their order in the file.
- Without `[build] sources`, `src` stays a source directory when a block
  adds more. A directory only a non-matching block names is left out even
  inside `src`: above, `src/windows/` is not compiled on Linux.
- A dependency's blocks are evaluated with your build's target, profile and
  compiler, and with the dependency's own features: those your declaration
  of it lists, those your active features turn on with `dep/feature`
  entries, and its defaults unless `default_features = false`, and so on
  down the graph. They are worked out for each build, over the packages
  its target uses (a package only another target needs is never fetched
  for them), not read from `cmod.lock`. Your `--features` themselves never reach it. Its matching
  `include_dirs` reach your package too. A workspace member built for
  another member gets its defaults plus what the members depending on it
  ask for.
- `cmod fmt`, `cmod lint`, `cmod check` and `cmod tidy` read every
  platform's files: `[build] sources` and every block's `sources`, whatever
  the keys match, so `cmod tidy --apply` never removes a dependency that
  only another platform's files use. A file in a block's own directory is
  skipped only when that block's `exclude` (or the base one) matches it.
  `cmod check` still validates the module graph of the host's build, and
  warns when one of its files imports a module that only another
  platform's files define.
- Other commands outside a build (`cmod status`, `cmod graph`, the LSP)
  read the blocks as a debug build for the host with the default features
  would.

`cmod build --verbose` lists the blocks that matched for your package and
each dependency:

```text
     Matched [target.'cfg(profile = "debug")'.build] for mylib
     Matched [target.'cfg(unix)'.build] for mylib
```

`cmod emit-cmake` writes the settings for a debug build for your
`[toolchain] target` (else the host) and
warns that the blocks are not translated into CMake conditions. See the
[schema reference](../rfc/rfc_unified_cmod_schema.md#target-build-blocks-targetbuild)
for the full rules.

## Generated headers

Many projects write a header at configure time from a template:
`config.h.in`, LLVM's `llvm-config.h.cmake`. cmod renders such templates
itself, before it compiles anything, with the variables in `[configure]`.

LLVM's `abi-breaking.h` records whether the build checks ABI-breaking
invariants, which LLVM turns on in debug builds:

```toml
[build]
type = "static-lib"
include_dirs = ["include"]

[configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = false
LLVM_ENABLE_REVERSE_ITERATION = false

[target.'cfg(profile = "debug")'.configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = true

[[generate]]
template = "include/llvm/Config/abi-breaking.h.cmake"
output = "llvm/Config/abi-breaking.h"
```

The template is LLVM's, unchanged:

```c
/* Define to enable checks that alter the LLVM C++ ABI */
#cmakedefine01 LLVM_ENABLE_ABI_BREAKING_CHECKS
```

`cmod build` writes `build/debug/gen/include/llvm/Config/abi-breaking.h`
with `#define LLVM_ENABLE_ABI_BREAKING_CHECKS 1`, and `cmod build --release`
writes `build/release/gen/include/llvm/Config/abi-breaking.h` with `0`.
Sources include it as `#include "llvm/Config/abi-breaking.h"`.

- **`[configure]`** values are booleans, integers or strings. `true` and
  `false` read as `1` and `0` in a template.
- **`[target.'cfg(...)'.configure]`** blocks override `[configure]` (or add
  variables) when their key matches. They take the same keys as build
  blocks: the platform, `profile`, `compiler` and `feature`. Two matching
  blocks may not give one variable different values; the build stops and
  names both.
- **`[[generate]]`** turns `template` (relative to the package) into
  `output` (relative to `build/<profile>/gen/include/`). Templates use CMake
  `configure_file` syntax: `#cmakedefine VAR`, `#cmakedefine01 VAR`,
  `${VAR}` and `@VAR@`.
- A variable the template uses that `[configure]` does not define is an
  error that names the package, the template and every missing variable.
  CMake would quietly read it as false; cmod does not.
- The generated directory comes first on the package's include path,
  before `include_dirs`, so an old checked-in copy of the header cannot
  win. Packages that depend on yours get it too, as they get your
  `include_dirs`. In a workspace, a member's generated directories (its
  own, then those of the members it depends on) come before the workspace
  root's include directories as well.
- Two entries may not write the same `output`, ignoring case: on macOS and
  Windows `Config.h` and `config.h` are one file.
- Generated headers are never written through a symbolic link. A git
  dependency that commits its `build/` directory with links in it fails
  the build instead of writing outside its checkout.
- A header is written only when its content changes. Changing a
  `[configure]` value rebuilds just the files that include a header whose
  content changed; changing a value no template uses rebuilds nothing.
- `cmod build --dry-run` lists each generated header, whether it would be
  written, and why:

  ```text
  generate    header build/debug/gen/include/llvm/Config/abi-breaking.h (llvm-abibreak): configure value changed: LLVM_ENABLE_ABI_BREAKING_CHECKS
  1 of 1 generated headers would be written
  rebuild     ABIBreak (src/ABIBreak.cpp): includes .../llvm/Config/abi-breaking.h, which would be generated again
  ```

- `cmod emit-cmake` writes each entry as a CMake `configure_file` with the
  values of a debug build for your target, and warns when
  `[target.*.configure]` blocks were evaluated to get them.

Templates run no programs; generators are the other form of
`[[generate]]` entry, below. See the
[schema reference](../rfc/rfc_unified_cmod_schema.md#generated-headers-configure-targetconfigure-generate)
for the full rules.

### Generator steps

A `[[generate]]` entry with `tool` instead of `template` runs a program
from `[build-dependencies]` to write headers (ADR 0006), as LLVM runs
`llvm-tblgen` on its `.td` files:

```toml
[build-dependencies]
llvm-tblgen = { git = "https://github.com/cmod-ecosystem/llvm-project", version = "^19.1" }

[[generate]]
tool = "llvm-tblgen"
args = ["-gen-intrinsic-enums", "-I", "{root}/include/llvm/IR", "-I", "{root}/include",
        "{input}", "-o", "{output}", "-d", "{depfile}"]
inputs = ["include/llvm/IR/Intrinsics.td"]
outputs = ["llvm/IR/IntrinsicEnums.inc"]
depfile = true
```

- `args` is the argument vector; there is no shell. Placeholders expand to
  absolute paths: `{input}` and `{output}` (the only declared input or
  output), `{inputs}` and `{outputs}` (each as its own argument, so they
  must be a whole argument), `{depfile}` (only with `depfile = true`),
  `{root}` (the package root), `{dep:<name>}` (the root of a
  `[dependencies]` or `[build-dependencies]` entry) and `{gen}`. Write
  `{{` and `}}` for literal braces; any other `{name}` is an error.
- `inputs` are relative to the package root, or start with
  `{dep:<name>}/`: no globs, no absolute paths, no `..`, nothing under
  `build/`. `outputs` follow the rules of a template's `output`, and no
  output may be written by two entries of either kind.
- An entry has either `template` or `tool`, never both. Errors name the
  step by its place among the `[[generate]]` entries and its first output.

**Entries for one compiler, platform or profile.** A `[target.*]` table
can hold `[[generate]]` entries too (ADR 0006, Amendment 1). They are added
after the `[[generate]]` entries when the key matches, as LLVM passes
`--long-string-literals=0` to `llvm-tblgen` only for MSVC:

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

- A block only adds entries; it cannot remove or change one of
  `[[generate]]`'s. To vary an output, write it in two blocks whose
  conditions exclude each other, as above. Two blocks that both match a
  build and write one output fail that build.
- The key is evaluated as for `[target.*.build]` blocks: the build's
  target, profile and compiler, and the package's features.
- Your package gets a generated include directory if any block has
  entries, whether or not it matches. Consent for a fetched package
  (below) and `cmod audit` count the steps of every block.
- `cmod build --verbose` lists the blocks that matched. A block's step is
  named `[target.'<key>'.generate] step <n> (...)`.
- cmod v0.1.0-alpha.17 and older ignore these blocks without a word, so a
  package that uses them needs a later cmod. A `[target.*]` table with any
  key but `dependencies`, `build`, `configure` and `generate` is now an
  error.

**How a step runs.** Before a package's headers are generated, the tools
its steps run are built for the host; then its templates are rendered,
then its steps run, then its sources are scanned:

- **The tool** is built in `release` with your compiler family, for the
  host compiler's own triple (`HOST_TARGET` overrides it), into
  `<tool package>/build/host/<triple>-<compiler>/`, never into
  `build/debug` or `build/release`. `HOST_CXX`, when set, is the compiler
  that builds it (see cross builds below). Its own settings apply (as a
  dependency's do); your `--target`, `[toolchain] target`, `--features`,
  sysroot and PIC do not. Its dependencies are built for the host likewise, each into its
  own host directory, and a package used both ways is built twice. cmod
  records the hash of the executable it links: one that was replaced is
  relinked before a step runs it.
- **The step** runs the tool with `args`, no shell, in an empty
  `build/<profile>/gen/.steps/<n>/` with a `tmp/` inside (where `{gen}`
  and `{output}` point), stdin from the null device, its output shown when
  it fails and with `--verbose`. The environment is cleared to `PATH`
  (and on Windows `SystemRoot`, `windir`, `PATHEXT`, `COMSPEC`), `TMPDIR`,
  `TMP` and `TEMP` (its `tmp/`), `LC_ALL=C`, `SOURCE_DATE_EPOCH=0`,
  `CMOD_HOST`, `CMOD_TARGET`, `CMOD_PROFILE`, `CMOD_COMPILER` and
  `CMOD_PACKAGE`. Steps of one package run in parallel within `-j`.
- **Afterwards** each declared output must exist as a file; any other file
  left in the staging directory (but the depfile and what is under
  `tmp/`) is an undeclared output. Either fails the build, as does a
  non-zero exit (its stderr shown) or, with `depfile = true`, no depfile.
  Nothing of a failed run is installed: the previous outputs stay. Each
  output is then installed in `build/<profile>/gen/include/` only when
  its content changed, so an unchanged output rebuilds nothing.
- **A step runs again** when an output is missing or was edited, the
  tool's executable, the arguments or the environment changed, an input
  changed (a declared one, or one its depfile names; `touch` alone does
  not count), the step is new, or with `--force`. Step outputs never go
  into the artifact cache.
- `cmod build --dry-run` builds and runs nothing; it lists the tool's host
  build marked `host`, and each step with why it would run (`outputs
  missing`, `tool changed`, `input changed: <path>`, `args changed`,
  `environment changed`, `new step`, `forced`).
- `cmod compile-commands` runs a step only when its tool is already built
  and up to date, and otherwise warns, naming `cmod build`; it never
  builds a tool. Its database also describes the host builds of your
  local tools (and the local packages they need), compiled for the host
  (`--target=<host>`, or `HOST_CXX`), so editors index them. `cmod plan`
  lists your package's steps in a `generate` array (the plan is then an
  object with `nodes` and `generate`). `cmod explain` names the step
  behind a header it would write again. `cmod emit-cmake` exports steps
  as CMake custom commands (see [CMake Interop](building.md#cmake-interop)).

**Fetched packages need your consent.** Steps of local packages run as
they are: the root, workspace members, and path dependencies reached only
through them. A fetched package (reached through a git or vendored
package, even by `path`, or inside a git checkout or vendored copy, even
when your own package names it by `path`) that has a step, is a tool, or
is something a tool needs runs its code on your machine during the build.
It runs only when the root manifest lists its repository:

```toml
[security]
build_tools = ["github.com/acme/calc", "github.com/acme/mkinc"]
```

Each entry is one repository URL, compared as the resolver compares
repositories (no scheme or user, `git@host:path` as `host/path`, the
host's case ignored, no trailing `/` or `.git`) with the URL the package
was resolved from, exactly: no patterns, no prefixes, never by package
name. A path sub-package inside a git package's repository is covered by
that repository's entry. An entry that is not one repository URL is an
error when the manifest is loaded. Only the root's `[security]` counts; a
dependency's is ignored, and `--untrusted` does not bypass it.
`build_tools` is independent of `trusted_sources`.

Without the entries, `cmod build`, `test`, `run`, `plan`, `emit-cmake` and `build
--dry-run` fail before any tool is built or step runs (exit code 3),
listing each package with its URL, locked commit, steps (tool and
arguments) or the tool's host closure, and the `build_tools` line to add.
`cmod compile-commands` warns and skips such steps instead. The line is
consent for the commits locked when it is added: a later `cmod resolve`,
`update` or `add` that moves one of these packages to another commit, or
adds a package to a locked tool's host closure, fails listing the old and
new commits unless given `--allow-build-tools`. `cmod audit` lists them
all, and whether each is listed. A fetched tool and what it links are
built for the host in `build/host/<triple>-<compiler>/<name>-<commit>/` of
the root, outside their checkouts. Consent is a review record, not a
sandbox: see [Security](security.md#build-time-code).

**Cross builds.** A build for another platform (`--target` or
`[toolchain] target`) builds its tools for the host and runs them there;
`CMOD_TARGET` is the target and `CMOD_HOST` the host in a step's
environment. These environment variables choose the host side:

| Variable | Meaning |
|---|---|
| `HOST_CXX` | The compiler that builds tools, of your compiler family, instead of the target build's (`CXX`, or `clang++`, `g++`, `cl` on `PATH`). The host triple is then asked of it. |
| `HOST_TARGET` | The host triple, instead of what the host compiler reports (Clang's `-print-target-triple`, GCC's `-dumpmachine`, the `Host<arch>` directory of `cl.exe`). It names the `build/host/<triple>-<compiler>/` directory too. |
| `HOST_SCAN_DEPS` | Clang only: the `clang-scan-deps` host builds scan with. Unset, a host build uses the scanner beside `HOST_CXX`, or without `HOST_CXX` the target build's (`SCAN_DEPS`, or the one beside `CXX`). `SCAN_DEPS` never reaches a host build that has `HOST_CXX`, and `HOST_SCAN_DEPS` never reaches the target build. GCC and MSVC ignore it. |

- **Clang** needs neither: the target build's `clang++` builds the tools
  with `--target=<host triple>`, and none of the target's `--target`,
  sysroot or flags.
- **GCC** has no `--target`: `CXX` builds the tools only in a native
  build. A cross build with steps and no `HOST_CXX` (another `--target`,
  a cross `CXX` such as `aarch64-linux-gnu-g++`, or a `HOST_TARGET` that
  `CXX` does not build for) fails before anything is built, naming
  `HOST_CXX`; set it to a `g++` for this machine.
- **MSVC** cross builds with steps are not supported, with `HOST_CXX` or
  not: a cross vcvars environment's `LIB` and `INCLUDE` are the target's.
  Build the tools natively. A native build (`cl.exe` under
  `Host<arch>\<arch>`) uses the environment as it is.

Host compiles use the artifact cache under keys holding the host triple
and the host compiler's version, apart from the target's.
