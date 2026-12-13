---
title: "cmod 0.1.0-alpha.15: every ecosystem port with MSVC, and public defines and flags"
version: "0.1.0-alpha.15"
date: 2026-12-11
summary: "Every cmod-ecosystem port now builds with MSVC on Windows, checked on every change. A package can pass defines, and a short list of flags, to the code that uses it (ADR 0008), and MSVC builds link programs whose main() is in a library and archive large libraries."
---

Every cmod-ecosystem port now builds with MSVC on Windows, and the ecosystem check runs there on every change: all 11 of its programs build from a new project and run, and a second build does nothing. A package can now pass defines, and a short list of flags, to the code that uses it (ADR 0008). The fmt and spdlog ports use it. MSVC builds also link programs whose `main()` is in a library, archive libraries of a few hundred objects, and say why `cl` rejected its options.

## What's new

### Defines and flags for the code that uses a package

`[build] extra_flags` are a package's own: they never reached the compiles of the packages that use it. Two new `[build]` keys do, as CMake's `PUBLIC` compile definitions and options do ([ADR 0008](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0008-defines-and-flags-a-package-passes-to-its-users.md)):

```toml
[build]
# spdlog built as a library over an external fmt: its users' compiles must
# agree, or they build spdlog header-only over its bundled fmt.
public_defines = ["SPDLOG_COMPILED_LIB", "SPDLOG_FMT_EXTERNAL"]
# fmt's headers require it with MSVC; Clang and GCC get nothing.
public_flags = ["/utf-8"]
```

- **`public_defines`** entries are `NAME` or `NAME=VALUE`, passed as `-D`. `NAME` is an identifier; `VALUE` has no spaces. Anything else stops the manifest from loading, naming the entry.
- **`public_flags`** accepts only flags from a fixed list, each passed only to the compilers that need it. Today that is `/utf-8`, for MSVC, which fmt's headers require. A flag that could add code to another package's compiles, such as `-include` or `/FI`, is never accepted: it would bypass the `[security] build_tools` consent of ADR 0006.
- Both reach the package's own compiles and every compile of a package that uses it, directly or through other packages: path, git and workspace dependencies, module interfaces, `cmod test` binaries, host tools and `compile_commands.json`. A header-only package passes them on too.
- Both may appear in `[target.*.build]` blocks.
- They are compile flags, so they are part of each compile's cache key. Changing either list recompiles the package and everything that uses it.
- `cmod emit-cmake` writes them as `target_compile_definitions` and `target_compile_options`, `PUBLIC` (`INTERFACE` for a target with nothing to compile), with `$<$<CXX_COMPILER_ID:MSVC>:/utf-8>` for the MSVC-only flag.

Older cmod versions ignore both keys in `[build]` and reject them in a `[target.*.build]` block, so a port can adopt them in `[build]` without breaking users of an older cmod.

Two ports use them. fmt lists `public_flags = ["/utf-8"]` ([cmod-ecosystem/fmt#1](https://github.com/cmod-ecosystem/fmt/pull/1)), so its users build with MSVC. spdlog moves its two definitions to `public_defines` ([cmod-ecosystem/spdlog#2](https://github.com/cmod-ecosystem/spdlog/pull/2)). Before, on every platform, spdlog's users were compiled without them and built spdlog header-only over its bundled fmt, instead of calling the compiled library.

### The ecosystem check runs with MSVC on Windows

The `Ecosystem` workflow has a Windows x86-64 MSVC leg ([#218](https://github.com/satishbabariya/cmod/pull/218)). Every program under `ecosystem/` is built with `compiler = "msvc"` from a new project, as on Linux and macOS, and a second build must do nothing. Its first run failed all 11 programs on Windows. The fixes below, and changes to the abseil, protobuf, fmt and spdlog ports, made all 11 pass on Windows, Linux and macOS.

`scripts/ecosystem-check.sh` now compares expected lines without `\r`, since Git for Windows checks `expected.txt` out with CRLF. A manual run of the workflow can name the programs to check.

## Changes in behaviour

- **MSVC programs are linked as console programs** (`/SUBSYSTEM:CONSOLE`), as CMake links them. A GUI program whose entry point is `WinMain`, with no `main()`, now fails to link. cmod has no setting for the Windows subsystem yet (CMake's `WIN32`); that is now tracked in [#234](https://github.com/satishbabariya/cmod/issues/234).

## Fixes

- **MSVC programs whose `main()` is in a library link.** `link.exe` infers the subsystem only from a `main()` in the objects it is given, so a program whose `main()` comes from a library, such as Catch2's, failed with `LNK1561: entry point must be defined` ([#219](https://github.com/satishbabariya/cmod/pull/219)).
- **MSVC builds of large libraries link.** `lib` and `link` now get their arguments in a response file (`@<output>.rsp`), as CMake runs them. A Windows command line holds at most 32,767 characters, so archiving Abseil's 157 objects from a project in a user's temporary directory failed with `The filename or extension is too long. (os error 206)`. A response file with a non-ASCII path, such as one under `C:\Users\José`, is written as UTF-16LE ([#221](https://github.com/satishbabariya/cmod/pull/221)).
- **A failed `cl` shows its command-line errors.** `cl` prints compile errors to stdout, but errors in its options, such as a GCC flag it does not know, to stderr. cmod showed only stdout, so such a failure printed no reason. It now shows both, for `link` and `lib` too ([#219](https://github.com/satishbabariya/cmod/pull/219)).

## How it was tested

The release gate in CONTRIBUTING.md now runs the `Ecosystem` workflow on the release branch before tagging, on Linux, macOS and Windows (MSVC), with cmod built from the branch, and again with `cmod_version` set to the tag after publishing; on Windows it installs cmod with the README's PowerShell steps. The gate still requires `scripts/release-smoke.sh`, `scripts/ecosystem-check.sh`, and the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.15](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.15)
- [ADR 0008: defines and flags a package passes to the code that uses it](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0008-defines-and-flags-a-package-passes-to-its-users.md)
- [#218: check the ecosystem ports with MSVC on Windows](https://github.com/satishbabariya/cmod/pull/218)
- [#219: link MSVC programs as console programs, and show `cl`'s stderr](https://github.com/satishbabariya/cmod/pull/219)
- [#220: let a package pass defines and flags to the code that uses it](https://github.com/satishbabariya/cmod/pull/220)
- [#221: run MSVC's `lib` and `link` through a response file](https://github.com/satishbabariya/cmod/pull/221)
- [#222: release v0.1.0-alpha.15](https://github.com/satishbabariya/cmod/pull/222)
- [cmod-ecosystem/fmt#1](https://github.com/cmod-ecosystem/fmt/pull/1), [cmod-ecosystem/spdlog#2](https://github.com/cmod-ecosystem/spdlog/pull/2), [cmod-ecosystem/abseil-cpp#3](https://github.com/cmod-ecosystem/abseil-cpp/pull/3), [cmod-ecosystem/protobuf#3](https://github.com/cmod-ecosystem/protobuf/pull/3)
