---
title: "cmod 0.1.0-alpha.16: import std, and a library written as modules"
version: "0.1.0-alpha.16"
date: 2026-12-12
summary: "A package can now `import std;` (ADR 0009) with LLVM Clang and libc++, GCC 15 and MSVC. The ecosystem check gains sebsjames/maths, a library of 49 C++20 modules, and porting it fixed three bugs in import reading, GCC rebuilds and `cmod test` hashing."
---

A package can now `import std;` (ADR 0009). cmod builds the standard library module the toolchain ships, once per build, with LLVM Clang and libc++, GCC 15 and MSVC. The ecosystem check gains its first library written as C++20 modules from the start, sebsjames/maths: 49 modules that import each other, on Linux, macOS and Windows. Porting it found three cmod bugs, fixed here: MSVC builds lost an import followed by a comment, GCC rebuilt every unit that imports a module on each build, and `cmod test` hashed every BMI once per test.

## What's new

### `import std;`

A package can import the standard library as a module, `std` or `std.compat` ([ADR 0009](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0009-the-standard-library-module.md)):

```cpp
import std;          // or import std.compat; for the C names as well

int main() {
    std::vector<std::string> names{"cmod"};
    std::cout << names.front() << '\n';
}
```

The toolchain ships the module as a source file. cmod finds it, compiles it once per build the first time a package imports it, gives its BMI to every compile that imports it, and links its object into the programs and test binaries. A build that never imports `std` does not compile it. A static library never archives the module's object, so two libraries that import `std` do not each carry it.

| Compiler | Needs |
|---|---|
| LLVM Clang | libc++ with its module manifest (LLVM 18 or later). On macOS it is the default; on Linux set `stdlib = "libc++"` and install libc++ (Ubuntu: `libc++-18-dev libc++abi-18-dev`). Apple's `/usr/bin/clang++` ships no std module |
| GCC | GCC 15 or later |
| MSVC | A Visual Studio whose tools ship `modules\std.ixx` (checked with MSVC 14.52), run from a developer prompt |

On Linux with Clang:

```toml
[toolchain]
compiler = "clang"
cxx_standard = "20"
stdlib = "libc++"
```

- cmod looks for the toolchain's module manifest (`libc++.modules.json`, `libstdc++.modules.json`, or MSVC's `modules\modules.json`) where the compiler reports it and where LLVM, Homebrew and Visual Studio install it. Set `CMOD_STD_MODULE_MANIFEST` to its path if yours is elsewhere.
- The module is compiled under `build/<profile>/std/` with the root's `cxx_standard`, target, `stdlib` and profile, and none of a package's own flags. A host build of a build tool has its own copy.
- Every package that imports `std` must use the root's `cxx_standard`. One that does not is reported as an error naming it. Packages that do not import `std` keep their own standard.
- Apple Clang, a GCC before 15, and Clang with libstdc++ on a non-Apple target are reported as errors, each with what to change.
- `compile_commands.json` gives each importing unit the module's BMI, and builds the module if it is missing, so clangd can resolve `import std;`.

### sebsjames/maths in the ecosystem check

[cmod-ecosystem/maths](https://github.com/cmod-ecosystem/maths/tree/cmod-support) ports [sebsjames/maths](https://github.com/sebsjames/maths), a library written as C++20 modules from the start ([#227](https://github.com/satishbabariya/cmod/pull/227)). Its 49 modules (`sm.vec`, `sm.vvec`, `sm.mat` and others) import and re-export each other; there are no headers. The ecosystem program imports two of them from the port:

```cpp
#include <iostream>
import sm.vec;
import sm.vvec;

int main() {
    sm::vec<float, 3> a = {1, 2, 3};
    sm::vec<float, 3> b = {4, 5, 6};
    std::cout << "maths: cross " << a.cross(b) << " dot " << a.dot(b) << '\n';
    sm::vvec<int> v = {3, 1, 2};
    std::cout << "maths: sum " << v.sum() << " max " << v.max() << '\n';
    return 0;
}
```

The `Ecosystem` workflow runs it on Linux, macOS and Windows (MSVC). With MSVC it needs this release or later.

## Changes in behaviour

- **A git dependency gets the public defines and flags of only the git packages it depends on** (ADR 0008), from the lock's dependency edges ([#223](https://github.com/satishbabariya/cmod/pull/223)). Before, each git package was compiled with those of every git package built before it, so whether a package got another's definitions depended on the build order, and adding an unrelated dependency could recompile one. The root and workspace members still get those of every git package in the build.

## Fixes

- **An import followed by a comment is read right** ([#228](https://github.com/satishbabariya/cmod/pull/228)). Where imports come from the source text, as they do in MSVC builds, `export import sm.grid; // for gridfeatures` was read as a module named `sm.grid; // for gridfeatures`. The importer was compiled without `sm.grid`'s BMI and failed with `C2230: could not find module 'sm.grid'`. A word that only starts with `import`, such as `important();`, is no longer taken for one. A partition import (`import :part;`) in a file that opens with the global module fragment (`module;`) is now qualified with its module's name, not an empty one.
- **`cmod test` hashes each BMI and object once per run** ([#226](https://github.com/satishbabariya/cmod/pull/226)). Every test binary's key hashed every BMI and object of the package, so each run, even one with nothing to do, read them once per test: for sebsjames/maths, 451 MB of BMIs for each of its 159 tests. With the fix, its whole `cmod test`, building and running 133 tests, takes 49 s with a release cmod.
- **GCC builds that import a module do nothing the second time** ([#225](https://github.com/satishbabariya/cmod/pull/225)). g++ lists each imported module in the dependency file as `<module>.c++-module`, which is no file. cmod took it for a missing header and compiled every importer again on each build.

## How it was tested

- CI runs `scripts/import-std-smoke.sh`, new in this release, with Clang (Ubuntu's Clang 18 with libc++ on Linux), GCC 15 (the `gcc:15` image) and MSVC. A library module and the program using it both `import std;`; the script checks that the module is compiled once, that the program runs, that a second build compiles and links nothing, and that `compile_commands.json` names the module's BMI ([#225](https://github.com/satishbabariya/cmod/pull/225)).
- The Windows leg of the `Ecosystem` workflow now puts its projects under a directory named `ecosystem-José`, as under a user folder like `C:\Users\José`, to exercise the UTF-16LE response files of v0.1.0-alpha.15 with the real `lib.exe` and `link.exe`. The spdlog program now fails to compile unless `SPDLOG_COMPILED_LIB` and `SPDLOG_FMT_EXTERNAL` reach it ([#224](https://github.com/satishbabariya/cmod/pull/224)).
- The release gate in CONTRIBUTING.md is unchanged from v0.1.0-alpha.15: `scripts/release-smoke.sh`, `scripts/ecosystem-check.sh` and the `Ecosystem` workflow on Linux, macOS and Windows (MSVC), and the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.16](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.16)
- [ADR 0009: the standard library module](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0009-the-standard-library-module.md)
- [ADR 0008: defines and flags a package passes to the code that uses it](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0008-defines-and-flags-a-package-passes-to-its-users.md)
- [#223: give a git dependency only the public flags of the packages it uses](https://github.com/satishbabariya/cmod/pull/223)
- [#224: check the ports from a non-ASCII directory on Windows](https://github.com/satishbabariya/cmod/pull/224)
- [#225: build the standard library module for `import std`](https://github.com/satishbabariya/cmod/pull/225)
- [#226: hash each BMI and object once per `cmod test` run](https://github.com/satishbabariya/cmod/pull/226)
- [#227: add sebsjames/maths to the ecosystem check](https://github.com/satishbabariya/cmod/pull/227)
- [#228: read an import that a comment follows](https://github.com/satishbabariya/cmod/pull/228)
- [#229: release v0.1.0-alpha.16](https://github.com/satishbabariya/cmod/pull/229)
- [cmod-ecosystem/maths](https://github.com/cmod-ecosystem/maths/tree/cmod-support)
