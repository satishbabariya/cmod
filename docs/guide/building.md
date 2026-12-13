# Building & Compilation

This guide covers build profiles, parallel compilation, cross-compilation, build hooks, and IDE integration.

## Build Profiles

cmod supports two build profiles:

| Profile | Flag | Optimization | Use Case |
|---------|------|-------------|----------|
| Debug | (default) | `debug` — no optimization, debug symbols | Development |
| Release | `--release` | `release` — optimized, `NDEBUG` defined | Production |

```bash
cmod build              # Debug build → build/debug/
cmod build --release    # Release build → build/release/
```

A `[build] optimization` key overrides the profile's optimization in both profiles (see below).

## Build Types

Set the build output type in `cmod.toml`:

```toml
[build]
type = "binary"       # Compile to an executable (default)
# type = "static-lib" # Compile to a static library (.a)
# type = "shared-lib" # Compile to a shared library (.so/.dylib)
```

A shared library is compiled with `-fPIC` (Clang and GCC, except for Windows targets), as are the dependencies linked into it. Members of a workspace that are shared libraries get `-fPIC` for their own sources; a static member linked into one needs `extra_flags = ["-fPIC"]`.

## Optimization Levels

```toml
[build]
optimization = "debug"    # -g -O0 (MSVC: /Od)
# optimization = "release" # -O2 -DNDEBUG (MSVC: /O2 /DNDEBUG)
# optimization = "size"    # -Os -DNDEBUG (MSVC: /O1 /DNDEBUG)
# optimization = "speed"   # -O3 -DNDEBUG (MSVC: /O2 /DNDEBUG)
```

Without the key, the profile decides: `debug` for `cmod build`, `release` for `cmod build --release`. With it, every build of the package uses it, `--release` or not. `cmod init` before 0.1.0-alpha.19 wrote `optimization = "debug"`: `cmod build --release` warns when a manifest still has it, and removing the line lets `--release` optimize.

## Parallel Compilation

cmod compiles independent modules in parallel. Control the number of parallel jobs from the CLI:

```bash
cmod build -j 8     # Limit to 8 parallel jobs
cmod build -j 1     # Sequential build
cmod build -j 0     # Auto-detect (default)
```

## Incremental Builds

cmod tracks changes and only recompiles what's necessary. A module is rebuilt when any of these change:
- Source file content
- Content of any header it includes, as reported by the compiler (touching a header without changing it rebuilds nothing)
- Imported BMIs, from this package or from dependencies, including ones rebuilt earlier in the same build
- Compiler version or flags
- Target triple
- Standard library

Dependencies are incremental too. A link is skipped when the objects, dependency archives and flags it reads are unchanged and its output exists. Objects and BMIs left in `build/<profile>/obj` and `pcm` by deleted sources or by a checkout in another directory are removed before each build.

Force a full rebuild:

```bash
cmod build --force
```

### Understanding Rebuilds

See what a build would do, and why, without building:

```bash
cmod build --dry-run        # every step: rebuild (with the reason) or up-to-date
cmod explain local.math     # just one module
```

A dry run only looks: it runs no hooks, never resolves or writes `cmod.lock`, never fetches or removes a dependency checkout (one missing or not at its locked commit is reported as "not checked out at the locked commit"), and leaves build outputs and build state untouched. Without a `cmod.lock` it still examines path dependencies. An importer of a module that will be rebuilt is reported as rebuilt; the real build may skip it if the new BMI is byte-identical.

## Link-Time Optimization (LTO)

Enable LTO for whole-program optimization:

```toml
[build]
lto = true          # Default: false
```

LTO is most useful for release builds and can significantly reduce binary size and improve performance at the cost of longer link times.

## Source Directories

By default, cmod discovers source files in `src/`. Override this:

```toml
[build]
sources = ["Jolt/", "extra/src/"]    # Custom source directories
exclude = ["*_test.cc", "test/**"]   # Exclude patterns
```

If `sources` is empty or not set, cmod defaults to `["src"]`.

## Include Directories and Flags

```toml
[build]
include_dirs = ["include/", "third_party/headers/"]
extra_flags = ["-Wall", "-Wextra", "-Werror"]
```

`extra_flags` reach only the package's own compiles. Defines and flags that the code using a library needs go in `public_defines` and `public_flags` (ADR 0008); see [Defines and flags for the code that uses a package](configuration.md#defines-and-flags-for-the-code-that-uses-a-package).

## Per-Platform Settings and Native Code

These `cmod.toml` features cover what a CMake build usually does with `if()`, `configure_file` and `target_link_libraries`:

| Need | Setting | Reference |
|---|---|---|
| Sources, include directories or flags for one platform, profile, compiler or feature | `[target.'cfg(...)'.build]` (ADR 0003) | [Conditional build settings](configuration.md#conditional-build-settings) |
| Dependencies for one platform | `[target.'cfg(...)'.dependencies]` | [Target-Specific Dependencies](configuration.md#target-specific-dependencies) |
| A configured header (`config.h.in`) | `[configure]` and `[[generate]]` with `template` (ADR 0003) | [Generated headers](configuration.md#generated-headers) |
| A header written by a program the build runs | `[build-dependencies]` and `[[generate]]` with `tool` (ADR 0006) | [Code Generators](#code-generators) |
| Assembly sources (`.S`, `.s`, `.asm`) | `[build] assembly` (ADR 0005) | [Assembly sources](configuration.md#assembly-sources) |
| System libraries and Apple frameworks to link | `[build] system_libs`, `frameworks` (ADR 0007) | [System libraries and frameworks](configuration.md#system-libraries-and-frameworks) |
| Defines and flags for a library's users | `[build] public_defines`, `public_flags` (ADR 0008) | [Defines and flags](configuration.md#defines-and-flags-for-the-code-that-uses-a-package) |
| The standard library as a module | `import std;` (ADR 0009) | [`import std;`](toolchains.md#import-std) |

`cmod build --verbose` names the `[target.*]` blocks that matched for each package.

## Build Hooks

Run shell commands at specific points in the build lifecycle:

```toml
[hooks]
pre-build = "echo 'Starting build...'"
post-build = "echo 'Build complete!'"
pre-test = "./scripts/setup-test-env.sh"
post-test = "./scripts/cleanup-test-env.sh"
pre-resolve = "echo 'Resolving dependencies...'"
pre-publish = "./scripts/validate-release.sh"
```

- Each hook runs with `sh -c` in the project root directory; `plugin:<name>` runs a [plugin](plugins.md#build-hook-integration) instead
- A non-zero exit code fails the command that ran it
- `post-build` runs only after a successful build
- Skip the build hooks with `cmod build --no-hooks`; `cmod build --dry-run` runs none

## Cross-Compilation

### Configure the target

Set the target triple in `cmod.toml`:

```toml
[toolchain]
compiler = "clang"
target = "aarch64-unknown-linux-gnu"
sysroot = "/opt/aarch64-sysroot"
```

Or override from the CLI:

```bash
cmod build --target aarch64-unknown-linux-gnu
```

### Common target triples

| Triple | Platform |
|--------|----------|
| `x86_64-unknown-linux-gnu` | Linux x86_64 (glibc) |
| `aarch64-unknown-linux-gnu` | Linux ARM64 |
| `x86_64-apple-darwin` | macOS x86_64 |
| `arm64-apple-darwin` | macOS Apple Silicon |
| `x86_64-pc-windows-msvc` | Windows x86_64 |

See the [Toolchains guide](toolchains.md) for more details on cross-compilation setup.

## Build Timings

Display per-module compile timings to identify bottlenecks:

```bash
cmod build --timings
```

## Build Graph Visualization

Visualize the module dependency graph:

```bash
cmod graph                             # ASCII visualization
cmod graph --format dot                # DOT format for Graphviz
cmod graph --status                    # Show build status annotations
cmod graph --critical-path             # Highlight the critical path
cmod graph --timing                    # Annotate with build timing
```

Generate a graph image:

```bash
cmod graph --format dot | dot -Tpng -o graph.png
```

## Code Generators

A package can run a program it builds to write headers, as LLVM runs
`llvm-tblgen`: declare the program's package in `[build-dependencies]`
and add a `[[generate]]` step with `tool`:

```toml
[build-dependencies]
mkinc = { path = "../mkinc" }

[[generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["ops.def"]
outputs = ["calc/ops.inc"]
```

`cmod build` builds `mkinc` for the host into
`../mkinc/build/host/<triple>-<compiler>/`, runs it on `ops.def` with no
shell and a cleared environment, and installs `calc/ops.inc` under
`build/debug/gen/include/`, where sources include it as
`#include "calc/ops.inc"`. The step runs again only when something it
depends on changed. `cmod build --dry-run` shows the tool's host build and
why each step would run. A fetched package's steps and tools run only
when your `[security] build_tools` lists its repository. See [Generator
steps](configuration.md#generator-steps) for the rules.

### Cross builds with code generators

A cross build runs its tools on the machine that builds, so it builds them
for the host and everything else for the target:

```bash
cmod build --target aarch64-unknown-linux-gnu   # on an x86-64 Linux host
```

`mkinc` is built into `../mkinc/build/host/x86_64-pc-linux-gnu-clang/` and runs there;
`calc` compiles for AArch64 with the table it wrote. With Clang nothing
more is needed: the same `clang++` builds the tools with
`--target=<host triple>`. `HOST_CXX` names another compiler for the tools
(required for a GCC cross build, whose `CXX` builds for the target only),
`HOST_SCAN_DEPS` the `clang-scan-deps` a Clang host build scans with,
and `HOST_TARGET` the host triple when the compiler's own is not the one
you want. MSVC cross builds with steps are not supported. See [Cross
builds](configuration.md#generator-steps) under Generator steps.

## Build Plan

Export the build plan as JSON without executing it:

```bash
cmod plan
```

This outputs the build DAG of a debug build: each node has an `id`, a `kind` (such as `interface`, `object` or `link`), its `module_name`, `source`, the `dependencies` it waits for and the `outputs` it writes. When your package has [generator steps](#code-generators), the output is an object with the nodes in `nodes` and the steps in `generate`. The compiler commands themselves are in `compile_commands.json` (below).

## IDE Integration

### compile_commands.json

Generate a compilation database for clangd, VS Code, and other tools:

```bash
cmod compile-commands
```

This creates `compile_commands.json` in the project root, with the commands a debug build runs.

### CMake Interop

Export a `CMakeLists.txt` for projects that need CMake integration:

```bash
cmod emit-cmake
cmake -S . -B cmake-build -G Ninja
cmake --build cmake-build
```

It needs CMake 3.28+ and a generator that supports C++20 modules (Ninja). Each package gets its own target: the package itself, or every member of a workspace, plus its path dependencies and its git dependencies checked out at their locked commits (run `cmod build` first), under the same `[security] signature_policy` as `cmod build`. Module interfaces and partitions go in a `CXX_MODULES` file set, include directories and `[build] extra_flags` carry over, and each target links the targets of the dependencies its manifest declares.

[Code generator steps](#code-generators) are exported too, the way LLVM exports `llvm-tblgen`:

- Every tool a step runs is an `add_executable` target, never linked, with a cache variable named after it: `MKINC_EXECUTABLE` for `mkinc` (upper-cased, other characters `_`, so `llvm-tblgen` is `LLVM_TBLGEN_EXECUTABLE`).
- Each step is an `add_custom_command` (`VERBATIM`, no shell) whose outputs go to the package's generated include directory in the build tree, which the package's target gets as an include directory and builds after. Placeholders become CMake paths: `{root}` and inputs under the exported tree are `${CMAKE_CURRENT_SOURCE_DIR}`-relative, `{output}` and `{gen}` are in the build tree, and a `depfile = true` step's `{depfile}` is the command's `DEPFILE`.
- Natively, steps run `$<TARGET_FILE:mkinc>` and depend on `mkinc`. Set `-DMKINC_EXECUTABLE=/path/to/mkinc` to run a tool built elsewhere instead; the `mkinc` target then leaves `all`. A library that only tools link (as `llvm-tblgen` links Support) is always out of `all`: it is built when a tool target that links it is, and never for the target in a cross build. A cross build (`CMAKE_CROSSCOMPILING`) without it fails at configure time, naming the variable: build the tool for the host first (a native CMake or cmod build) and pass it.

```bash
cmake -S . -B cross -G Ninja -DCMAKE_TOOLCHAIN_FILE=aarch64.cmake \
  -DMKINC_EXECUTABLE=$PWD/native/mkinc
```

A fetched package's steps and tools are exported only when your `[security] build_tools` lists its repository, as `cmod build` runs them; otherwise `cmod emit-cmake` fails with the same list. Steps run in CMake's environment, without the `CMOD_*` variables `cmod build` sets, and tools build in the tree's build type.

### LSP Server

Start the built-in LSP server:

```bash
cmod lsp
```

See [IDE Integration](ide-integration.md) for editor setup.

## Distributed Builds

For large projects, cmod supports distributing compilation across remote workers:

```toml
[build.distributed]
enabled = true
workers = ["https://worker1.example.com:8443", "https://worker2.example.com:8443"]
scheduler = "least_loaded"
auth_token_env = "CMOD_DISTRIBUTED_AUTH_TOKEN"
task_timeout = 300
```

Or via CLI flags:

```bash
cmod build --distributed --workers https://w1.example.com,https://w2.example.com
```

## Build Output

Build artifacts are placed in the `build/` directory:

```
build/
├── debug/                   # Debug profile artifacts
│   ├── pcm/                 # Module BMIs (.pcm with Clang, .gcm with GCC, .ifc with MSVC)
│   ├── obj/                 # Object files
│   ├── gen/include/         # Generated headers ([[generate]])
│   ├── <name>               # The executable (<name>.exe on Windows) or library
│   ├── test_<name>          # Test binaries
│   └── .cmod-*-state.json   # Incremental build, scan and test records
├── release/                 # Release profile artifacts, the same layout
├── host/                    # Host builds of code generator tools
└── deps/                    # Git dependency checkouts, at their locked commits
```

A static library is `lib<name>.a`, and a shared library `lib<name>` with the platform's extension (`.so`, `.dylib`, `.dll`).

Clean all build artifacts:

```bash
cmod clean
```
