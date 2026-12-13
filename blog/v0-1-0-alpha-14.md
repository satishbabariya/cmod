---
title: "cmod 0.1.0-alpha.14: short object names for deep sources"
version: "0.1.0-alpha.14"
date: 2026-12-10
summary: "Object names no longer grow with the project's path, so a git dependency with many sources builds from a deep directory on Windows, macOS and Linux. The release gate now includes a Windows check."
---

A project on Windows can now use a git dependency with many sources, such as llvm-tblgen as a host build dependency, from a directory as deep as `C:\Users\<name>\source\repos\<project>`. Object names no longer grow with the project's path. The release gate now includes a Windows check.

## Fixes

### Object names stay short when sources are deep in the file system

An object's name in `obj/` encodes its source's whole path. The sources of a git dependency live under the project's `build/deps/`, so their object names held the project's whole path, and so did the directory above them. Names grew longer than file systems allow:

- **Windows, MSVC.** From a project in `C:\Users\<name>\source\repos\<project>`, `cl` failed with `C1083: Cannot open compiler generated file`, because the path passed 260 characters. This was found with the llvm-tblgen port's README example, a git build dependency, built from a directory as deep as that.
- **macOS and Linux.** The build failed with "File name too long" from about 150 characters of project path, when one name passed 255 bytes.

Now a name of 96 characters or less is unchanged. A longer name keeps its last 64 characters, then `-` and 16 hex digits of the SHA-256 of the whole path, for example:

```text
_deps_llvm-tblgen_llvm_utils_TableGen_Common___AsmWriterInst_cpp-3d49f6ae350cc120.o
```

The names are deterministic, and two paths with the same tail still get different names.

## Upgrading

Objects whose names were longer than 96 characters get new names, so they are compiled once more after upgrading. The objects under the old names are removed. Shorter names are unchanged.

## How it was tested

The documented release gate gains a third check ([#216](https://github.com/satishbabariya/cmod/pull/216)). Before tagging, the cmod-ecosystem/llvm-tblgen `check` workflow runs with `cmod_ref` set to the commit to be tagged. It builds cmod from that commit on Windows (MSVC), Linux (Clang, GCC) and macOS, builds llvm-tblgen with it and compares the outputs with CMake's. It then builds two new projects that use llvm-tblgen as a host build dependency, one by path and one by git from a user-depth directory. After publishing, the workflow runs again with `cmod_version` set to the tag; on Windows it installs cmod with the README's PowerShell steps.

`scripts/release-smoke.sh` and `scripts/ecosystem-check.sh` remain part of the gate.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.14](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.14)
- [#215: keep object names short when sources are deep in the file system](https://github.com/satishbabariya/cmod/pull/215)
- [#216: add the Windows llvm-tblgen check to the release gate](https://github.com/satishbabariya/cmod/pull/216)
- [#217: release v0.1.0-alpha.14](https://github.com/satishbabariya/cmod/pull/217)
- [cmod-ecosystem/llvm-tblgen#5: check the README's git build dependency](https://github.com/cmod-ecosystem/llvm-tblgen/pull/5)
