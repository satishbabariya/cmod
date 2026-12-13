# C++20 Modules in cmod

cmod is built around C++20 modules as the primary compilation model. This guide explains how modules work in cmod, naming conventions, partitions, and the build graph.

## What Are C++20 Modules?

C++20 modules replace the traditional `#include` model with a structured import system:

- **Faster builds** — module interfaces are compiled once into Binary Module Interfaces (BMIs/PCMs), not re-parsed per translation unit
- **Better isolation** — modules have explicit export boundaries; internal details are hidden
- **No header guards** — no `#pragma once` or include guards needed
- **Cleaner dependencies** — imports are explicit and ordered

## Module Units

cmod recognizes four kinds of module units:

### Module Interface Unit

The primary interface for a module. This is what consumers `import`.

```cpp
// src/lib.cppm
export module local.hello;

export namespace hello {
    auto greet(std::string_view name) -> std::string;
}
```

The file path is specified in `cmod.toml` as `module.root`:

```toml
[module]
name = "local.hello"
root = "src/lib.cppm"
```

### Implementation Unit

Contains the implementation of exported declarations. Not importable by consumers.

```cpp
// src/hello.cpp
module local.hello;

namespace hello {
    auto greet(std::string_view name) -> std::string {
        return std::string("Hello, ") + std::string(name) + "!";
    }
}
```

### Partition Unit

Modules can be split into partitions for internal organization. Partitions use the `:partition` syntax.

```cpp
// src/ops.cppm — partition interface
export module local.math:ops;

export namespace math {
    auto add(int a, int b) -> int;
    auto multiply(int a, int b) -> int;
}
```

```cpp
// src/stats.cppm — another partition
export module local.math:stats;

export namespace math {
    auto mean(const std::vector<double>& data) -> double;
}
```

The primary module interface re-exports partitions:

```cpp
// src/lib.cppm — primary interface
export module local.math;

export import :ops;
export import :stats;
```

Consumers only need `import local.math;` to access everything.

### Legacy Unit

Non-module translation units (traditional `.cpp` files with `#include`). cmod handles these as regular object file compilations.

## Module Naming

A module's name is the one its interface declares (`export module local.hello;`), and `[module] name` in `cmod.toml` must match it: `cmod check` reports a mismatch. Importers use that name.

### Reverse-Domain Git Path Format

By convention, a module published in a Git repository is named after the repository in a reverse-domain format:

| Git URL | Module Name |
|---------|-------------|
| `https://github.com/fmtlib/fmt` | `github.fmtlib.fmt` |
| `https://gitlab.com/org/infra/log` | `gitlab.org.infra.log` |
| `git@github.com:user/repo.git` | `github.user.repo` |

This keeps module names unique without a central authority. `cmod check --verbose` warns when `[module] name` does not start with the form of `[package] repository`. It is a convention, not a rule: ports of existing libraries keep the library's own module name (the cmod-ecosystem fmt port exports `fmt`).

### Local Modules

Modules that are not published to a Git repository use the `local.*` prefix:

```toml
[module]
name = "local.my_project"
root = "src/lib.cppm"
```

`cmod init` generates local module names automatically (e.g., `local.hello` for a project named "hello").

### Reserved Prefixes

The following names are reserved, and `cmod check` fails on them:

- `std`, `std.*` — reserved for the C++ standard library modules
- `stdx`, `stdx.*` — reserved for future C++ standard extensions

## The Standard Library Module

A package can `import std;` (or `import std.compat;`) with LLVM Clang and libc++, GCC 15 or MSVC (ADR 0009). cmod compiles the module the toolchain ships once per build, when something imports it, and links it into programs and tests. See [`import std;`](toolchains.md#import-std) for what each toolchain needs.

## The Module Graph

cmod builds a **Directed Acyclic Graph (DAG)** of module dependencies before any compilation begins:

1. **Source scanning** — the compiler's dependency scanner reports each source's imports (P1689): `clang-scan-deps` for Clang, `g++ -fdeps-format=p1689r5` for GCC 14+. It runs with the package's compile flags, so include paths and macros decide which `import`s count (one inside `#if 0` does not). Each result is kept in `build/<profile>/.cmod-scan-state.json` with the headers the scan read, and reused until the source, the compiler or its flags, or one of those headers changes. Without a scanner (Clang without `clang-scan-deps`, GCC before 14, and MSVC), imports are read from the source text, which does not see the preprocessor.
2. **Name resolution** — imported module names are matched to source files and dependencies
3. **DAG construction** — dependency edges are created between module units
4. **Topological sort** — the graph is sorted to determine correct compilation order
5. **Parallel execution** — independent modules are compiled concurrently

### Build Order

Modules must be compiled in dependency order:

1. Partitions are compiled first (`:ops`, `:stats`)
2. The primary interface is compiled next (depends on partitions)
3. Implementation units are compiled (depend on the interface)
4. The final link step combines all object files

### Viewing the Graph

```bash
cmod graph                          # ASCII visualization
cmod graph --format dot             # DOT format for Graphviz
cmod graph --format json            # JSON for programmatic use
cmod graph --status                 # Annotate with build status
cmod graph --critical-path          # Highlight the longest chain
```

### Explaining Rebuilds

```bash
cmod explain local.math
```

Shows why a module would be rebuilt (source changed, dependency BMI changed, compiler flags changed, etc.).

## File Conventions

cmod discovers source files in the `src/` directory by default (configurable via `[build].sources`, with `exclude` patterns):

| Extension | Usage |
|-----------|-------|
| `.cppm` | Module interface units and partition interfaces (by convention) |
| `.ixx`, `.mpp` | Other module interface extensions (`.ixx` is MSVC's) |
| `.cpp` | Implementation units and entry points (`main.cpp`) |
| `.cc`, `.cxx` | Alternative C++ file extensions |
| `.c` | C sources, compiled as C |

A unit's kind comes from its module declaration, not its extension: a file that declares `export module name;` is an interface (a partition with `name:part`), one that declares `module name;` an implementation unit, and any other file an ordinary translation unit. The fmt port's interface is `src/fmt.cc`. Assembly (`.S`, `.s`, `.asm`) is never discovered; list it in [`[build] assembly`](configuration.md#assembly-sources).

## Importing Dependencies

After adding a dependency, import its module by name:

```toml
# cmod.toml
[dependencies]
"github.com/cmod-ecosystem/fmt" = { branch = "cmod-support" }
```

```cpp
// src/main.cpp
import fmt;

int main() {
    fmt::print("Hello, {}!\n", "world");
}
```

The name to import is the module the dependency's interface declares (its `[module] name`), not its Git URL. `cmod graph` shows each imported module with the dependency that provides it. A dependency that is a header-only or header-based library is used with `#include` instead; its include directories reach your package.

## Module Interface with Global Module Fragment

Use the global module fragment for `#include` directives that must precede the module declaration:

```cpp
module;                          // Start of global module fragment

#include <string>                // Standard library headers
#include <string_view>
#include <vector>

export module local.hello;       // Module declaration

// Everything after this is part of the module
export namespace hello {
    auto greet(std::string_view name) -> std::string;
}
```

The global module fragment (`module;` ... `export module ...;`) is where you place `#include` directives for headers that haven't been modularized yet.
