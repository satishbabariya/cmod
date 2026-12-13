---
title: "cmod 0.1.0-alpha.18: code generator steps for one compiler, platform or profile"
version: "0.1.0-alpha.18"
date: 2026-12-13
summary: "A `[target.'cfg(...)']` table can now hold `[[generate]]` entries (ADR 0006, Amendment 1), so a package can run a code generator with different arguments for one compiler, platform or profile. A `[target.*]` table with a key cmod does not know now fails to load instead of being ignored."
---

A `[target.'cfg(...)']` table can now hold `[[generate]]` entries (ADR 0006, Amendment 1), so a package can run a code generator with different arguments for one compiler, platform or profile. This lets the llvm-tblgen port pass `--long-string-literals=0` to `llvm-tblgen` exactly when the compiler is MSVC, as LLVM's CMake build does. A `[target.*]` table with a key cmod does not know now fails to load instead of being ignored.

## What's new

### `[[generate]]` entries in `[target.*]` tables

Until now a `[[generate]]` step ran with the same arguments in every build, so a package could not pass a tool a flag that only one compiler needs ([#237](https://github.com/satishbabariya/cmod/issues/237)). LLVM's CMake build gives `llvm-tblgen` `--long-string-literals=0` when the compiler is MSVC, because MSVC limits a string literal to 65,535 bytes; with the flag, string tables are written as arrays of characters.

A `[target.'cfg(...)']` table can now hold `[[generate]]` entries, templates or tool steps, under the same rules as `[[generate]]`'s own ([ADR 0006, Amendment 1](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0006-running-code-generators-during-the-build.md#amendment-1-conditional-generate-entries)):

```toml
[[target.'cfg(not(compiler = "msvc"))'.generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-writer", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmWriter.inc"]

[[target.'cfg(compiler = "msvc")'.generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-writer", "--long-string-literals=0", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmWriter.inc"]
```

- **Same keys as `[[generate]]`.** `tool` names a `[build-dependencies]` key of the package, here `llvm-tblgen`, and the placeholders, paths and `depfile` follow the same rules.
- **When they apply.** A matching block's entries are added after the `[[generate]]` entries, blocks in the order of their keys. The key is evaluated as for `[target.*.build]` blocks: the build's target, profile and compiler, and the package's features. So `compiler`, `profile` and `feature` can choose entries, as well as the platform.
- **Blocks only add.** A block cannot remove or change one of `[[generate]]`'s entries, and it may not write an output that `[[generate]]` or the same block writes; that is a load error. To vary an output, write it in two blocks whose conditions exclude each other, as above. If two blocks that write one output both match a build, the build fails naming both.
- **What counts every block, matching or not.** Consent for a fetched package's build tools, `cmod audit` and `cmod tidy` count the steps of every block, so a step cannot avoid consent by being put under a condition the reviewer's machine does not match. A package with entries only in blocks still gets a generated include directory, so its users' include paths do not depend on the build.
- **What sees only the matching blocks.** Which tools are built for the host and which steps run; `cmod plan`; and `cmod emit-cmake`, which writes the entries for the host's debug build and warns that CMake gets no conditions for them.
- **Outputs and messages.** An output that a block no longer writes is removed. `cmod build --verbose` lists the blocks that matched, and a block's step is named `[target.'<key>'.generate] step <n> (...)`.

## Changes in behaviour

### Unknown keys in a `[target.*]` table are an error

A `[target.*]` table may hold `dependencies`, `build`, `configure` and `generate`. Any other key now stops the manifest from loading, naming the table and the key:

```toml
[target.'cfg(unix)'.dependecies]   # misspelt
foo = "1"
```

```text
error: invalid manifest: .../cmod.toml: [target.'cfg(unix)']: `dependecies` is not a key of a target table; it may have `dependencies`, `build`, `configure`, `generate`
```

Before, such a key was ignored without a word: the misspelt table did nothing, and `cmod check` passed.

## Upgrading

- cmod v0.1.0-alpha.17 and older ignore `[[target.*.generate]]` blocks without a word, so a package that uses them needs this release or later. With an older cmod the blocks' outputs are never written, and the first compile that includes one fails.
- A manifest with a misspelt or unknown key under `[target.*]` that loaded before now fails to load. Fix or remove the key.

## How it was tested

- CI runs `scripts/generator-smoke.sh` with Clang, GCC and MSVC. It now checks that the block for the build's compiler runs and the other does not, that a second build does nothing, and that removing the block removes its output ([#240](https://github.com/satishbabariya/cmod/pull/240)).
- The release gate in CONTRIBUTING.md is unchanged from v0.1.0-alpha.17: `scripts/release-smoke.sh`, `scripts/ecosystem-check.sh` and the `Ecosystem` workflow on Linux, macOS and Windows (MSVC), `scripts/import-std-smoke.sh`, and the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.18](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.18)
- [ADR 0006, Amendment 1: conditional `[[generate]]` entries](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0006-running-code-generators-during-the-build.md#amendment-1-conditional-generate-entries)
- [#237: a `[[generate]]` step's arguments cannot vary by compiler](https://github.com/satishbabariya/cmod/issues/237)
- [#240: let a `[target.*]` table hold `[[generate]]` entries](https://github.com/satishbabariya/cmod/pull/240)
- [#241: release v0.1.0-alpha.18](https://github.com/satishbabariya/cmod/pull/241)
- [cmod-ecosystem/llvm-tblgen](https://github.com/cmod-ecosystem/llvm-tblgen)
