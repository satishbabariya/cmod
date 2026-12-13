# Getting Started with cmod

This guide walks you through installing cmod, creating your first C++20 module project, and building it.

## Prerequisites

Before using cmod, ensure you have:

- **A compiler that builds C++20 modules** — LLVM Clang 18 or later (the default backend, with `clang-scan-deps`), GCC 14 or later, or MSVC from Visual Studio 18. On macOS, Apple's Xcode clang cannot build modules: install LLVM with Homebrew. See [Toolchains](toolchains.md#supported-compilers) for how cmod finds the compiler, and [Supported Platforms](toolchains.md#supported-platforms) for what each release is tested on.
- **Git** — used for dependency fetching (Git is the registry)
- **Rust 1.80 or later** — only to build cmod from source

## Installation

### Pre-built binary (Linux, macOS)

```bash
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh
```

The script downloads the latest release from GitHub into `~/.cmod/bin`. Pass options after `sh -s --`:

```bash
# A specific release
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --version v0.1.0-alpha.18

# Another directory
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --to /usr/local/bin
```

Release binaries are published for Linux (x86_64, aarch64, and x86_64 with musl), macOS (x86_64, Apple Silicon) and Windows (x86_64, ARM64). Each release is listed on the [releases page](https://github.com/satishbabariya/cmod/releases).

### Windows

Each release has a zip holding `cmod.exe`. In PowerShell:

```powershell
$v = "v0.1.0-alpha.18"
$zip = "cmod-$v-x86_64-pc-windows-msvc.zip"   # or aarch64-pc-windows-msvc
Invoke-WebRequest "https://github.com/satishbabariya/cmod/releases/download/$v/$zip" -OutFile $zip
Expand-Archive $zip -DestinationPath "$HOME\.cmod\bin" -Force
[Environment]::SetEnvironmentVariable("Path", "$HOME\.cmod\bin;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

Open a new terminal for the `Path` change. To build with MSVC (`compiler = "msvc"` in `[toolchain]`), run cmod from a Developer PowerShell or Developer Command Prompt for Visual Studio.

### From source

```bash
git clone https://github.com/satishbabariya/cmod.git
cd cmod
cargo install --path crates/cmod-cli
```

Verify the installation:

```bash
cmod --version
```

## Create Your First Project

### Initialize a new module

```bash
mkdir hello && cd hello
cmod init --name hello
```

This creates:

```
hello/
├── .gitignore       # Ignores /build/ (and a git repository is created, unless already in one)
├── .clang-format    # Style for cmod fmt
├── cmod.toml        # Project manifest
├── src/
│   ├── lib.cppm     # Module interface unit, exporting hello::greeting()
│   └── main.cpp     # Entry point, printing it
└── tests/
    └── main.cpp     # Test of the module
```

It already builds and runs: `cmod run` prints `Hello from local.hello!`. Pass `--vcs none` to `cmod init` to create no repository or `.gitignore`.

The generated `cmod.toml` includes `[package]`, `[module]`, `[toolchain]`, `[build]`, and empty tables such as `[dependencies]`. The key fields are:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2023"

[module]
name = "local.hello"
root = "src/lib.cppm"

[compat]
cpp = ">=20"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"
lto = false
parallel = true
incremental = true
```

### Write the module interface

Replace the generated `src/lib.cppm` with your module code:

```cpp
module;

#include <string>
#include <string_view>

export module local.hello;

export namespace hello {

inline auto greet(std::string_view name) -> std::string {
    return std::string("Hello, ") + std::string(name) + "!";
}

} // namespace hello
```

`tests/main.cpp` calls the generated `hello::greeting()`, so update or remove it before `cmod test`.

### Write the entry point

Replace the generated `src/main.cpp` with your code:

```cpp
#include <iostream>

import local.hello;

int main() {
    std::cout << hello::greet("world") << std::endl;
    return 0;
}
```

### Build and run

```bash
cmod build            # Compile in debug mode
cmod run              # Build and run the binary
```

You should see:

```
Hello, world!
```

### Build in release mode

```bash
cmod build --release
cmod run --release
```

`--release` compiles with `-O2` and `NDEBUG`. A `[build] optimization` key would win over the profile: `cmod init` before 0.1.0-alpha.19 wrote `optimization = "debug"`, and `--release` warns when a manifest still has it. See [`[build]`](configuration.md#build).

## Create a Library

To create a static library instead of a binary:

```bash
mkdir math-lib && cd math-lib
cmod init --name math-lib
```

Edit `cmod.toml` and change the build type:

```toml
[build]
type = "static-lib"
```

Build types are: `binary`, `static-lib`, `shared-lib`.

## Add Dependencies

cmod uses Git URLs as package identifiers. There is no central registry — dependencies are fetched directly from Git repositories.

The [cmod-ecosystem](https://github.com/cmod-ecosystem) organisation holds ports of existing libraries (fmt, spdlog, nlohmann/json, Catch2, GoogleTest, Abseil, protobuf and others) on their `cmod-support` branches:

```bash
cmod add github.com/cmod-ecosystem/fmt --branch cmod-support
```

This adds the dependency to `cmod.toml`, fetches it, and writes `cmod.lock`, which pins its exact commit for reproducible builds. Commit `cmod.lock` to version control. The fmt port exports the module `fmt`:

```cpp
import fmt;

int main() {
    fmt::print("Hello, {}!\n", "world");
}
```

`cmod run` builds fmt and the program, and prints `Hello, world!`. A dependency with a version constraint is added as `cmod add "github.com/acme/lib@^1.2"`; `cmod resolve` re-resolves and rewrites `cmod.lock` after you edit `[dependencies]` by hand. See [Dependencies](dependencies.md).

## Project Structure

A typical cmod project looks like this:

```
my-project/
├── cmod.toml           # Project manifest
├── cmod.lock           # Lockfile (generated, committed to VCS)
├── src/
│   ├── lib.cppm        # Module interface unit
│   ├── main.cpp        # Entry point (for binaries)
│   └── ...             # Implementation files
├── tests/              # Test files
└── build/              # Build artifacts (gitignored)
    ├── debug/
    └── release/
```

## Key Concepts

- **Git is the registry.** Dependencies are identified by Git URL (e.g., `github.com/fmtlib/fmt`). No central package server.
- **Modules are first-class.** cmod is designed for C++20 modules, not headers.
- **Lockfiles are mandatory.** `cmod.lock` pins exact commits and toolchain info for reproducible builds.
- **A package names its module.** The name a package's interface declares (`export module local.hello;`) is what importers write. By convention, a Git-hosted module uses the reverse-domain form of its repository (`github.com/acme/math` as `github.acme.math`), and a local one the `local.*` prefix; ports of existing libraries keep the library's name, such as `fmt`.

## Next Steps

- [Configuration Reference](configuration.md) — all `cmod.toml` options
- [CLI Reference](cli-reference.md) — every command and flag
- [Dependencies](dependencies.md) — version constraints, lockfiles, vendoring
- [C++20 Modules](modules.md) — module naming, partitions, build graph
- [Building](building.md) — build profiles, cross-compilation, hooks
- [Toolchains](toolchains.md) — compilers, `import std;`, cross-compilation
- [Examples](examples.md) — walkthrough of example projects
