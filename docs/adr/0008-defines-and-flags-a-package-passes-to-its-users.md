# ADR 0008: Defines and flags a package passes to the code that uses it

- Status: Accepted
- Date: 2026-12-11
- Issue: #22 (the ecosystem ports on Windows with MSVC)

## Context

The ecosystem check (`scripts/ecosystem-check.sh`) gained a Windows leg that
builds every consumer with MSVC (#218). Two failures there have the same
cause.

**fmt.** Every program that includes fmt fails to compile with MSVC:

```
include\fmt/base.h(442): error C2338: static assertion failed:
'Unicode support requires compiling with /utf-8'
```

fmt's CMake build gives `/utf-8` to MSVC compiles of fmt and of everything
that links it (`CMakeLists.txt`, `setup_target`:
`target_compile_options(${target} ${kind} $<$<AND:$<COMPILE_LANGUAGE:CXX>,$<CXX_COMPILER_ID:MSVC>>:/utf-8>)`,
where `kind` is `PUBLIC`). The check is in fmt's public header, so the
consumer's own compile needs the flag, and so does spdlog's compile, and
spdlog's consumer's, since spdlog's headers include fmt's.

**spdlog.** The port builds spdlog as a compiled library over the fmt port,
with `extra_flags = ["-DSPDLOG_COMPILED_LIB", "-DSPDLOG_FMT_EXTERNAL"]`.
spdlog's CMake build makes both definitions `PUBLIC`. In cmod they reach
only spdlog's own compiles. Its consumer's `main.cpp` is compiled without
them, so on every platform it builds spdlog header-only, over spdlog's
bundled copy of fmt. The consumer's object defines
`spdlog::details::registry::instance()` and `spdlog::logger::log_it_`
itself (checked with `nm` on macOS with v0.1.0-alpha.14). The library's copies
are never linked, and the program mixes two builds of spdlog and two
copies of fmt, which breaks the one-definition rule. The ecosystem check
passed because the copies happen to agree.

### What exists today

- **`[build] extra_flags`** are a package's own compile flags. A
  dependency's flags never reach its consumers' compiles.
- **Include directories** do: a dependency's `include_dirs` and generated
  include directory are added to every compile of the packages that use it,
  transitively, through `DepArtifacts` (`crates/cmod-cli/src/commands/common.rs`).
- **System libraries and frameworks** reach their consumers' links (ADR
  0007). ADR 0007 keeps them to plain names, because a fetched package must
  not pass its consumers' linker arbitrary options.

## Decision

### 1. Two lists in `[build]`

```toml
[build]
public_defines = ["SPDLOG_COMPILED_LIB", "SPDLOG_FMT_EXTERNAL"]
public_flags = ["/utf-8"]
```

- **`public_defines`**: preprocessor definitions, each `NAME` or
  `NAME=VALUE`. cmod passes each as `-DNAME` or `-DNAME=VALUE`, which Clang,
  GCC and `cl` all accept.
- **`public_flags`**: compiler options from a fixed list (section 3).
- Both apply to the package's own compiles **and** to every compile of a
  package that uses it, directly or through other packages, as CMake's
  `PUBLIC` does. A package with nothing to compile (header-only) still
  passes them on, as `INTERFACE` does.
- Both may appear in `[target.*.build]` blocks, appended to `[build]`'s, as
  `extra_flags` is.

### 2. Defines are names and values, not options

An entry is `NAME` or `NAME=VALUE`:
- `NAME` starts with an ASCII letter or `_` and holds only ASCII letters,
  digits and `_`, at most 128 characters;
- `VALUE` holds printable ASCII characters other than spaces, at most 256.

Anything else stops the manifest from loading, naming the entry. Each entry
is one argument (`-DNAME=VALUE`), never split, so it can only ever define a
macro. A dependency's public header can already `#define` anything, so
this gives a package no power it lacks.

### 3. Flags come from a list cmod knows

A flag that reached every compile of every package using a dependency
could inject or run code in all of them: `/FI` and `-include` add a header
to every source, `-fplugin=` and `-Xclang -load` load code into the
compiler, `-B` picks the programs the driver runs. That would bypass the
consent ADR 0006 asks before a fetched package runs a build tool. So
`public_flags` accepts only the flags in this table; anything else stops
the manifest from loading.

| Flag | What it means | MSVC | Clang, GCC |
|---|---|---|---|
| `/utf-8` | Sources and the execution character set are UTF-8 | passed as is | nothing: they read and write UTF-8 already |

A flag is passed only to the compilers the table names, so a package lists
it in plain `[build]`, as fmt's CMake build uses
`$<CXX_COMPILER_ID:MSVC>`. A new entry needs a change to cmod and a line in
this table.

### 4. Order and repeats

A compile gets the package's own `extra_flags`, then its own public
defines and flags, then those of its dependencies, in the order cmod
collects dependency artifacts. An entry already present is not added
again.

### 5. Where they apply

Everywhere a dependency's include directories do:
- the root package's compiles, and those of path dependencies, git
  dependencies and workspace members;
- module interfaces as well as implementation units, so a module and the
  code importing it are compiled with the same definitions;
- `cmod test` binaries;
- host builds of build tools (ADR 0006), from their own host closure;
- `compile_commands.json`, which describes the root's and the workspace
  members' compiles.

They are compile flags, so they are part of each compile's cache key and of
its command: changing a dependency's public defines recompiles everything
that uses it. Links do not change.

### 6. `cmod emit-cmake`

A target with public defines or flags gets
`target_compile_definitions(<target> PUBLIC ...)` and
`target_compile_options(<target> PUBLIC ...)` (`INTERFACE` for a target
with nothing to compile). A flag for MSVC alone is written as
`$<$<CXX_COMPILER_ID:MSVC>:/utf-8>`.

## Consequences

- **The fmt port** lists `public_flags = ["/utf-8"]`, and its consumers
  build with MSVC. An earlier cmod ignores an unknown `[build]` key, so the
  manifest still loads and builds everywhere it did.
- **The spdlog port** moves its two definitions to `public_defines`. Its
  consumers then call the compiled library. With an earlier cmod, they
  build spdlog header-only, as they did before.
- **No arbitrary compile flags reach a consumer.** A package that needs one
  outside section 3's table cannot pass it on. Adding a flag to the table
  is a decision about whether it is safe in every compile of every package
  that uses the dependency.
