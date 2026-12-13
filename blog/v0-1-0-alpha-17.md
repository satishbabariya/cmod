---
title: "cmod 0.1.0-alpha.17: the std module reaches only packages with the build's standard"
version: "0.1.0-alpha.17"
date: 2026-12-13
summary: "A fix for builds that compile the standard library module: its BMIs now reach only the packages with the build's language standard. The release gate's llvm-tblgen check now also builds and tests LLVM's llvm-as, verify-uselistorder and opt."
---

A fix for builds that compile the standard library module: its BMIs now reach only the packages with the build's language standard. The release gate's llvm-tblgen check now also builds LLVM's `llvm-as`, `verify-uselistorder` and `opt` with this cmod, compares what they write with CMake's build on Windows, Linux and macOS, and runs about 2,500 of upstream's tests with them.

## Fixes

### The standard library module's BMIs go only to packages with the build's language standard

v0.1.0-alpha.16 added `import std;` (ADR 0009). Once a build had compiled the module, every later compile got its BMIs, a C++17 package among them. With MSVC that meant `/reference std=...` for a module built for C++20. Packages with another standard never get them now, whatever was built before them ([#230](https://github.com/satishbabariya/cmod/pull/230)).

This did not show up as a failure: a new case in `scripts/import-std-smoke.sh`, a C++17 path dependency built after one that imports `std`, passed with MSVC and GCC 15 before the change too.

## Documentation

- [ADR 0009](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0009-the-standard-library-module.md) now says which compiles get the module's BMIs. Once the build has compiled it, every compile of a package with the build's language standard gets them, whether or not the unit imports `std` itself, because MSVC and GCC need them to read a module that imports `std`. Packages of that standard built before the first import do not, so a build whose dependencies start importing `std` recompiles the packages after them.
- ADR 0009 and the toolchains guide also correct when a standard mismatch is reported. A package that imports `std` with another `cxx_standard` than the root's is an error when the build reaches that package, not before anything compiles, as the v0.1.0-alpha.16 CHANGELOG and guide said. Dependencies built before it may already be compiled.
- The ecosystem README says the maths program needs cmod 0.1.0-alpha.16 or later with MSVC.

## How it was tested

The release gate in CONTRIBUTING.md gains two things:

- **`scripts/import-std-smoke.sh target/release/cmod clang`** (ADR 0009): a library module and programs that import `std`, built once and linked. On Linux it needs Clang 18 or later with libc++ (Ubuntu: `clang-18 libc++-18-dev libc++abi-18-dev`), or GCC 15. CI also runs it with MSVC and GCC 15.
- **A larger llvm-tblgen check.** The cmod-ecosystem/llvm-tblgen `check` workflow now also builds `llvm-dis`, `FileCheck`, `llvm-as`, `verify-uselistorder` and `opt`: 56 library packages, with the AArch64 backend, whose tables the port's own `llvm-tblgen` generates. It compares what `llvm-dis`, `llvm-as` and `opt -O2` write for upstream's test inputs with what CMake's tools write, and runs about 2,500 of upstream's tests with them, on Windows (MSVC), Linux and macOS ([#235](https://github.com/satishbabariya/cmod/pull/235), [#238](https://github.com/satishbabariya/cmod/pull/238)).

The rest of the gate is unchanged: `scripts/release-smoke.sh`, `scripts/ecosystem-check.sh`, and the `Ecosystem` workflow on Linux, macOS and Windows (MSVC).

## Known issues

Filed while reviewing v0.1.0-alpha.16:

- [#231](https://github.com/satishbabariya/cmod/issues/231): MSVC builds never use `cl /scanDependencies`.
- [#232](https://github.com/satishbabariya/cmod/issues/232): `cmod compile-commands` gives no std BMI to code that reaches `std` only through a path dependency.
- [#233](https://github.com/satishbabariya/cmod/issues/233): public settings from a dependency declared only for another platform.
- [#234](https://github.com/satishbabariya/cmod/issues/234): a setting for the Windows subsystem (`WinMain` programs).

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.17](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.17)
- [ADR 0009: the standard library module](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0009-the-standard-library-module.md)
- [#230: give the std module only to packages with the build's standard](https://github.com/satishbabariya/cmod/pull/230)
- [#235](https://github.com/satishbabariya/cmod/pull/235) and [#238](https://github.com/satishbabariya/cmod/pull/238): what the llvm-tblgen port's check covers
- [#239: release v0.1.0-alpha.17](https://github.com/satishbabariya/cmod/pull/239)
- [cmod-ecosystem/llvm-tblgen#7](https://github.com/cmod-ecosystem/llvm-tblgen/pull/7), [#9](https://github.com/cmod-ecosystem/llvm-tblgen/pull/9) and [#11](https://github.com/cmod-ecosystem/llvm-tblgen/pull/11): llvm-dis, FileCheck, llvm-as, verify-uselistorder and opt in the port's check
