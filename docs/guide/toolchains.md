# Toolchains & Cross-Compilation

cmod manages compiler toolchains for consistent, reproducible builds. This guide covers toolchain configuration, supported compilers, and cross-compilation.

## Toolchain Configuration

Configure the toolchain in `cmod.toml`:

```toml
[toolchain]
compiler = "clang"                          # Compiler backend
version = "18.1.0"                          # Required compiler version
cxx_standard = "20"                         # C++ standard
stdlib = "libc++"                           # Standard library
target = "x86_64-unknown-linux-gnu"         # Target triple
sysroot = "/opt/sysroot"                    # Sysroot for cross-compilation
```

All fields are optional. Defaults are sensible for most projects.

## Supported Compilers

| Compiler | Value | Binary | Versions |
|----------|-------|--------|----------|
| Clang | `"clang"` | `clang++` | Default. LLVM Clang 18 or later (the oldest the release gates run). Apple's Xcode clang cannot build C++20 modules (see the [macOS note](#macos-note)) |
| GCC | `"gcc"` | `g++` | GCC 14 or later; `import std;` needs GCC 15 |
| MSVC | `"msvc"` | `cl` | Visual Studio 18 (MSVC 19.5x), run from a developer prompt |

cmod defaults to Clang and uses `clang-scan-deps` for module dependency discovery (see [The Module Graph](modules.md#the-module-graph)); GCC 14+ scans with `g++` itself. If no scanner is available, cmod reads imports from the source text instead; MSVC builds do so today.

`CXX` names the compiler for every backend: with `compiler = "gcc"` cmod runs `CXX`, else the first `g++` on `PATH`; with `compiler = "msvc"`, `CXX`, else the first `cl` on `PATH`. Run MSVC builds from a Developer PowerShell or Developer Command Prompt for Visual Studio, where `cl`, `link`, `lib` and `ml64` are on `PATH`. Programs and test binaries built for Windows are named `<name>.exe`.

## Supported Platforms

These are the platforms and toolchains the release gates build and run on every release (ADR 0010, section 4, and ADR 0011, section 2):

| | Linux x86-64 | Linux arm64 | macOS arm64 | Windows x86-64 |
|---|---|---|---|---|
| Clang | 18 or later (ecosystem gate on 18) | 18 or later (ecosystem gate on 18) | Homebrew LLVM, as the gate installs it | — |
| GCC | 14 or later; `import std` needs 15 | — | — | — |
| MSVC | — | — | — | Visual Studio 18 (19.5x) |

The gates are `scripts/release-smoke.sh`, `scripts/import-std-smoke.sh`, the ecosystem check (a program built against each [cmod-ecosystem](https://github.com/cmod-ecosystem) port from a new project) and the llvm-tblgen port's `check` workflow (see `CONTRIBUTING.md`, Releases). On Linux arm64 the gate is the ecosystem check. Release binaries are also published for Linux musl, macOS x86-64 and Windows arm64; no gate runs them yet.

## C++ Standard

```toml
[toolchain]
cxx_standard = "20"    # C++20 (default)
# cxx_standard = "23"  # C++23
```

The value is passed to the compiler as `-std=c++<value>` (`/std:c++<value>` with MSVC). With Clang and GCC, a package's `.c` sources are compiled as C (`-std=c17 -x c`).

## Standard Library

```toml
[toolchain]
stdlib = "libc++"      # LLVM's libc++ (common on macOS, recommended with Clang)
# stdlib = "libstdc++"  # GNU's libstdc++ (default on Linux with GCC)
```

The standard library choice affects ABI compatibility and cache keys.

### `import std;`

A package can import the standard library as a module (ADR 0009):

```cpp
import std;          // or import std.compat; for the C names as well

int main() {
    std::vector<std::string> names{"cmod"};
    std::cout << names.front() << '\n';
}
```

The toolchain ships the module as a source file. cmod finds it, compiles it
once per build the first time a package imports it, gives its BMI to every
compile that imports it and links its object into the programs. A build
that never imports `std` does not compile it.

| Compiler | Needs |
|---|---|
| LLVM Clang | libc++ with its module manifest (LLVM 18 or later). On macOS it is the default; on Linux set `stdlib = "libc++"` and install libc++ (Ubuntu: `libc++-18-dev libc++abi-18-dev`). Apple's `/usr/bin/clang++` ships no std module |
| GCC | GCC 15 or later |
| MSVC | A Visual Studio whose tools ship `modules\std.ixx` (checked with MSVC 14.52), run from a developer prompt |

cmod looks for the toolchain's module manifest (`libc++.modules.json`,
`libstdc++.modules.json`, or MSVC's `modules\modules.json`) where the
compiler reports it and where LLVM, Homebrew and Visual Studio install it.
Set `CMOD_STD_MODULE_MANIFEST` to its path if yours is elsewhere.

The module is compiled with the root's `cxx_standard`, target, `stdlib` and
profile, and none of a package's own flags. Every package that imports
`std` must use the root's `cxx_standard`; one that does not is reported
when the build reaches it. Packages that do not import `std` keep their own
standard.

## Compiler Detection

cmod resolves which binaries to invoke in a fixed order — there is no
config-file search or automatic Homebrew probing:

| Binary | 1. Environment variable | 2. Lookup | 3. Fallback |
|--------|------------------------|-----------|-------------|
| C++ compiler | `CXX` | first `clang++` on `PATH` | literal `clang++` (OS lookup at spawn) |
| Dependency scanner | `SCAN_DEPS` | the compiler's own: next to it, named like it (`clang++-20` → `clang-scan-deps-20`), or next to the binary it links to (Debian's `/usr/bin/clang++` → `/usr/lib/llvm-18/bin/`); then the first `clang-scan-deps` on `PATH` | literal `clang-scan-deps` |

The host tools of [code generator steps](building.md#code-generators) are built with `HOST_CXX` when it is set, and the scanner beside it; otherwise with the compiler above (for Clang with `--target=<host triple>`). `HOST_SCAN_DEPS`, when set, is the scanner of those host builds instead, with or without `HOST_CXX` (`SCAN_DEPS` goes with `CXX` only); GCC and MSVC ignore it. `HOST_TARGET` sets the host triple. See [Cross builds with code generators](building.md#cross-builds-with-code-generators).

The scanner is looked up beside the compiler so that it is the same LLVM: with only `clang-scan-deps-18` on `PATH` (Debian and Ubuntu packages), `CXX=clang++-20` scans with `clang-scan-deps-20`, and a plain `clang++` with LLVM 18's own scanner.

The environment variables take absolute precedence and accept full paths:

```bash
CXX=/opt/homebrew/opt/llvm/bin/clang++ \
SCAN_DEPS=/opt/homebrew/opt/llvm/bin/clang-scan-deps \
cmod build
```

`cmod toolchain show` prints the resolved configuration (compiler, standard,
target) and the compiler a build runs; `cmod toolchain check` runs it (see
[Validate toolchain](#validate-toolchain)).

### macOS note

Apple's Xcode `clang++` (what a bare `clang++` resolves to) does not support
C++20 modules the way cmod drives them — builds fail with errors like
`unknown type name 'module'`. Install LLVM via Homebrew and make it win one
of the two detection steps:

```bash
brew install llvm

# Option A: put it first on PATH (affects everything in the shell)
export PATH="/opt/homebrew/opt/llvm/bin:$PATH"

# Option B: pin just cmod's binaries (per-project .envrc works well)
export CXX=/opt/homebrew/opt/llvm/bin/clang++
export SCAN_DEPS=/opt/homebrew/opt/llvm/bin/clang-scan-deps
```

A versioned formula such as `llvm@18` works the same way, under `/opt/homebrew/opt/llvm@18/bin`. `cmod toolchain check` warns when the compiler it finds is Apple's.

## Toolchain Commands

### Show active toolchain

```bash
cmod toolchain show
```

Displays the resolved toolchain configuration:

```text
   Toolchain active configuration
    Compiler clang
    Resolved /opt/homebrew/opt/llvm@23/bin/clang++ (23.1.0)
    Standard C++20
      Target arm64-apple-darwin
        Host arm64-apple-darwin
```

It adds `Requires` (the `[toolchain] version` constraint), `Stdlib`, `Cross` and `Sysroot` lines when they apply.

### Validate toolchain

```bash
cmod toolchain check
```

Runs the compiler a build would use (`CXX`, or the one found as above) and reports its path and version, then:

- fails if it does not run, or if its version does not satisfy `[toolchain] version`;
- warns if it cannot build C++20 modules (Apple's clang, GCC before 14);
- for Clang, reports the dependency scanner, or warns that none was found and imports will be read from the source text.

### Compiler version

```toml
[toolchain]
compiler = "clang"
version = "18"        # any 18.x
# version = "18.1.0"  # 18.1.0 or a later 18.x
# version = "=18.1.8" # exactly 18.1.8
# version = ">=17, <20"
```

`version` is a constraint read as Cargo reads one. `cmod build` warns when the compiler does not satisfy it; `cmod toolchain check` fails.

## Cross-Compilation

### Setting the target

In `cmod.toml`:

```toml
[toolchain]
compiler = "clang"
target = "aarch64-unknown-linux-gnu"
sysroot = "/opt/aarch64-sysroot"
```

Or from the CLI:

```bash
cmod build --target aarch64-unknown-linux-gnu
```

The CLI `--target` flag overrides the manifest setting.

### Target Triples

Target triples follow the format: `<arch>-<vendor>-<os>-<env>`

| Triple | Platform |
|--------|----------|
| `x86_64-unknown-linux-gnu` | Linux x86_64 with glibc |
| `x86_64-unknown-linux-musl` | Linux x86_64 with musl |
| `aarch64-unknown-linux-gnu` | Linux ARM64 |
| `x86_64-apple-darwin` | macOS Intel |
| `arm64-apple-darwin` | macOS Apple Silicon |
| `x86_64-pc-windows-msvc` | Windows x86_64 with MSVC |

### Host target detection

cmod automatically detects the host target triple. Use `cmod toolchain show` to see it.

### Cross-compilation requirements

For cross-compilation, you need:

1. A cross-compiler targeting the desired platform
2. A sysroot with headers and libraries for the target
3. The `sysroot` field set in `[toolchain]`

A package with [code generator steps](building.md#cross-builds-with-code-generators) also builds its tools for the host: Clang needs nothing more, GCC needs `HOST_CXX` (a `g++` for the host), and MSVC cross builds with steps are not supported.

### Cache isolation

Each target triple gets its own cache namespace. The cache key includes the full toolchain tuple:

```
<compiler>-<version>-std<standard>-<stdlib>-<target>
```

This ensures that artifacts for different targets are never mixed.

## Compatibility Constraints

Use `[compat]` to declare compatibility requirements:

```toml
[compat]
cpp = ">=20"                            # Minimum C++ standard
llvm = ">=17"                           # Minimum LLVM version
abi = "itanium"                         # ABI variant: "itanium" or "msvc"
platforms = ["linux", "macos"]          # Supported platforms
```

This helps consumers know if your module is compatible with their toolchain.

## ABI Configuration

For libraries distributing precompiled BMIs, declare ABI metadata:

```toml
[abi]
version = "1.0"
variant = "itanium"                     # "itanium" or "msvc"
stable = true                           # Provides a stable ABI guarantee
min_cpp_standard = "20"
verified_platforms = ["x86_64-unknown-linux-gnu", "arm64-apple-darwin"]
breaking_changes = ["Removed deprecated foo::bar() API"]
```
