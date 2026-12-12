# ADR 0009: The standard library module (`import std;`)

- Status: Accepted
- Date: 2026-12-12
- Issue: #22 (milestone after the MSVC ports)

## Context

C++23 makes the standard library a module: `import std;` (and
`import std.compat;`, which also declares the C library's names in the
global namespace). The three toolchains cmod drives ship it as a source
file that each build must compile itself, like any module interface, with a
JSON manifest describing it. cmod builds none of it today:

```
src/main.cpp:1:8: fatal error: module 'std' not found
```

What each toolchain ships, checked on 2026-12-12:

| Toolchain | Manifest | Sources | Found by |
|---|---|---|---|
| LLVM Clang 23, Homebrew (macOS) | `lib/c++/libc++.modules.json` | `share/libc++/v1/std.cppm`, `std.compat.cppm` | no flag finds it: `-print-library-module-manifest-path` says `<NOT PRESENT>`, with or without `-L` |
| Clang 18, Ubuntu `libc++-18-dev` | `/usr/lib/llvm-18/lib/libc++.modules.json` | `/usr/lib/llvm-18/share/libc++/v1/std.cppm` | the flag does not exist before Clang 19 |
| GCC 15.3 | `libstdc++.modules.json` in its library directory | `include/c++/15.3.0/bits/std.cc`, `std.compat.cc` | `g++ -print-file-name=libstdc++.modules.json` |
| GCC 14.4 | none | none | GCC 14 has no std module |
| MSVC 14.52 (VS 18) | `%VCToolsInstallDir%\modules\modules.json` (its own format: `"module-sources": ["std.ixx", "std.compat.ixx"]`) | `std.ixx`, `std.compat.ixx` there | the developer environment's `VCToolsInstallDir`, or the directory three levels above `cl.exe` |

What each compiler accepts, checked by building the module by hand and
importing it:

- **Clang** builds libc++'s `std.cppm` in about 2.5 s with
  `-Wno-reserved-module-identifier` and the manifest's system include
  directory. An importer compiled with another language standard fails:
  `C++23 was disabled in precompiled file 'std.pcm' but is currently
  enabled`. `-O2` and `-DNDEBUG` in the importer alone are accepted. On
  Linux, an importer compiled against libstdc++ (Clang's default there)
  loads libc++'s module without a word, and would mix two standard
  libraries.
- **GCC 15** builds `bits/std.cc` with `-fmodules` in 1.3 s.
- **MSVC** builds `std.ixx` with `/std:c++20 /EHsc`. Importers with
  `/utf-8`, `/DNDEBUG /O2`, `/MDd` or `/std:c++latest` compile with warning
  C5050 ("possible incompatible environment"). One with
  `/D_HAS_EXCEPTIONS=0 /EHs-c-` crashes `cl` (exit -1073741819).
- The module's object file holds its initializer, so a program that imports
  `std` must link it once.

## Decision

### 1. Built when something imports it

A build compiles the standard library module only when one of its packages
(the root, a path, git or workspace dependency, a `cmod test` binary)
imports `std` or `std.compat` and nothing in the build provides a module of
that name. A build that does not import it pays nothing, and `cmod init`'s
template does not change.

`std.compat` imports `std`, so it is built after `std`, with its BMI.

### 2. Found in the toolchain

For the build's compiler (ADR 0002: every package builds with the root's):

1. **`CMOD_STD_MODULE_MANIFEST`**, if set: the path of a manifest in the
   Clang/GCC format.
2. **Clang**: `clang++ -print-library-module-manifest-path`, then
   `libc++.modules.json` in `lib/c++/`, `lib/` and `lib/<triple>/` beside
   the compiler's `bin/`.
3. **GCC**: `g++ -print-file-name=libstdc++.modules.json`.
4. **MSVC**: `modules\modules.json` under `VCToolsInstallDir`, else three
   directories above `cl.exe`; each `module-sources` entry is a module
   named after the file (`std.ixx` is `std`).

A `source-path` is relative to the manifest. A manifest's
`system-include-directories` go to the module's own compile only.

### 3. Built once per build, from build-wide settings

One copy of each module per build, shared by every package in it, under the
root's build directory: `build/<profile>/std/<key>/`. `<key>` hashes the
compiler, its version, the target, `stdlib`, the sysroot, the language
standard and the profile. A host build (ADR 0006) has its own, for the host.

It is compiled with the backend's own flags for the profile (optimization,
`NDEBUG`, `/EHsc`) and nothing from any package's `extra_flags`,
`include_dirs` or public settings (ADR 0008), plus what the module itself
needs: Clang `-Wno-reserved-module-identifier`, and the manifest's include
directories. Once the build has compiled it, every compile of a package
with the build's language standard is given its BMI, as a dependency's is
(`-fmodule-file=std=...`, GCC's module mapper, `/reference std=...`),
whether or not the unit imports `std` itself: MSVC and GCC need it to read
a module that imports `std` even where the unit does not. A package with
another standard never gets it, whatever was built before it. Which
packages of the build's standard get it depends on the build order (those
built before the first import do not), so a build whose dependencies start
importing `std` recompiles the packages after them.

The language standard is the root's `cxx_standard`. A package that imports
`std` with another standard is an error naming it, when the build reaches
that package (dependencies built before it may already be compiled): Clang
refuses the mismatch, and one program cannot link two copies of the
module's initializer.

A rebuilt toolchain or a changed setting gives another key, so the module
is rebuilt; an unchanged one compiles nothing (the source and the headers
it includes are tracked, as any unit's are).

### 4. Linked once, into programs

The module's objects are linked into every executable, shared library,
`cmod test` binary and host tool of a build that imported it, once. A static
library never archives them, so two libraries that import `std` do not each
carry its initializer.

### 5. What it needs, as errors that name the fix

- **Clang on a non-Apple target with libstdc++** (its default on Linux):
  "`import std;` with Clang needs libc++: set `[toolchain] stdlib =
  "libc++"`".
- **Apple Clang** (`/usr/bin/clang++`): it ships no std module; use LLVM's
  Clang.
- **GCC before 15**: no std module; GCC 15 or later.
- **No manifest found**: names the places searched and
  `CMOD_STD_MODULE_MANIFEST`.
- **`cxx_standard` below 20**: modules need C++20.

### 6. Tools

`compile_commands.json` gives each importing unit the module's BMI, as the
build does, and builds the module if it is missing, so clangd can resolve
`import std;`. `cmod build --dry-run` does not compile it. `cmod test`
gives it to the test files that import it, and links it into each test
binary of a build that compiled it.

### 7. GCC's module names in dependency files

g++ lists each module a unit imports as a prerequisite named
`<module>.c++-module`, which is no file. cmod took it for a header that had
gone missing, so every unit importing a module compiled again on each
build. Such entries are not headers.

## Consequences

- `import std;` works with LLVM Clang and libc++ (macOS by default, Linux
  with `stdlib = "libc++"`), GCC 15 and MSVC.
- CI's GCC 14 leg cannot test it; the GCC tests use GCC 15 where it is
  available and skip otherwise.
- The first build that imports `std` takes a few seconds longer; later ones
  do not.
- Mixing language standards among the packages that import `std` is not
  supported. Packages that do not import it keep their own standard
  (abseil's C++17 next to a C++20 root).
- **Out of scope:** header units (`import <vector>;`), and importing `std`
  in a package that turns exceptions off with MSVC's `_HAS_EXCEPTIONS=0`,
  which crashes `cl`.
