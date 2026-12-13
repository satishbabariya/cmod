---
title: "cmod 0.1.0-alpha.10: code generators, platform-specific builds and assembly"
version: "0.1.0-alpha.10"
date: 2026-12-09
summary: "Packages can run code generators from `[build-dependencies]` while they build, with `[security] build_tools` consent for fetched ones, select sources and flags per platform, profile, compiler or feature, render configured headers, and build assembly. `cmod.lock` now locks every target's dependencies, and the resolver is stricter."
---

Packages can now generate code while they build, and say what differs by platform. In short:

- A `[[generate]]` step runs a tool from `[build-dependencies]`, built for the machine cmod runs on, and reruns only when its tool, arguments or inputs change: the mechanism LLVM's TableGen needs ([ADR 0006](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0006-running-code-generators-during-the-build.md)). A fetched package runs code at build time only when the root lists its repository in `[security] build_tools`.
- `[target.'cfg(...)'.build]` selects sources, include directories and flags per platform, profile, compiler or feature, and `[configure]` renders CMake-style configured headers ([ADR 0003](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0003-conditional-build-settings-and-generated-headers.md)).
- `[build] assembly` builds `.S`, `.s` and `.asm` sources with the right assembler ([ADR 0005](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0005-assembly-sources.md)).
- `cmod.lock` locks every target's dependencies.
- The resolver was hardened: one dependency name is one package, git URLs are parsed strictly, a fetched package's path dependencies stay in its checkout, and cmod replaces or deletes only checkouts it cloned.

`cmod emit-cmake` exports all of this to CMake. Linux links dependency chains GNU ld used to reject, GCC compiles C as C, and MSVC links static-library dependencies.

Many existing manifests and lockfiles are affected. Read [Upgrading](#upgrading) before you update.

## What's new

### Conditional build settings

A `[target.*]` table can now have a `build` block. When its key matches, its `sources`, `exclude`, `include_dirs`, `extra_flags` and `assembly` are appended to `[build]`. Besides the platform keys, a build block can test `profile` (`"debug"`, `"release"`), `compiler` (`"clang"`, `"gcc"`, `"msvc"`) and `feature` (a feature declared in `[features]`).

```toml
[build]
type = "static-lib"
include_dirs = ["include"]

[target.'cfg(unix)'.build]
sources = ["src/unix"]
extra_flags = ["-pthread"]

[target.'cfg(windows)'.build]
sources = ["src/windows"]
exclude = ["*_posix.cpp"]

[target.'cfg(profile = "debug")'.build]
extra_flags = ["-DMYLIB_ENABLE_ASSERTIONS=1"]
```

- Matching blocks apply in the order of their keys as strings.
- A directory only a non-matching block names is not compiled, even inside `src`.
- A dependency's blocks are evaluated with your build's target, profile and compiler, and with the dependency's own features. Its matching `include_dirs` reach your package.
- `cmod fmt`, `lint`, `check` and `tidy` read every platform's sources, so `cmod tidy --apply` never removes a dependency that only another platform uses.
- `cmod build --verbose` lists the blocks that matched for each package.
- `cmod emit-cmake` writes the settings of a debug build for the build's triple, and warns that the blocks are not translated into CMake conditions.

### Generated headers from templates

A `[[generate]]` entry renders a template in CMake `configure_file` syntax (`#cmakedefine`, `#cmakedefine01`, `${VAR}`, `@VAR@`) with the variables of `[configure]`, overridden by the `[target.*.configure]` blocks that match. cmod renders templates itself and runs no program. This is LLVM's `abi-breaking.h`:

```toml
[build]
type = "static-lib"
include_dirs = ["include"]

[configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = false
LLVM_ENABLE_REVERSE_ITERATION = false

[target.'cfg(profile = "debug")'.configure]
LLVM_ENABLE_ABI_BREAKING_CHECKS = true

[[generate]]
template = "include/llvm/Config/abi-breaking.h.cmake"
output = "llvm/Config/abi-breaking.h"
```

`cmod build` writes `build/debug/gen/include/llvm/Config/abi-breaking.h` with the value `1`, and `cmod build --release` writes the release copy with `0`.

- Headers are generated for every package the build compiles, before its sources are scanned. A header is written only when its content changes, so changing a `[configure]` value rebuilds exactly the units that include a changed header.
- The generated directory comes first on the package's include path, and reaches its consumers as `include_dirs` do.
- A template that uses an undefined variable fails the build, naming the package, the template and every missing variable. CMake would read it as false.
- `cmod build --dry-run` lists each header it would write and why. `cmod emit-cmake` writes each entry as CMake's `configure_file`.

### Code generators: `[build-dependencies]` and tool steps

A package that needs a program to write its headers, as most of LLVM needs `llvm-tblgen`, can now say so. `[build-dependencies]` used to be parsed and ignored; it is now resolved and locked. A `[[generate]]` entry with `tool` runs a build-dependency. This is the `calc` test fixture, whose tool `mkinc` turns `ops.def` into a header:

```toml
[package]
name = "calc"
version = "0.1.0"

[build]
type = "binary"

[build-dependencies]
mkinc = { path = "../mkinc" }

[[generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["ops.def"]
outputs = ["calc/ops.inc"]
```

- A build-dependency must be a `type = "binary"` package. It is never linked into your package. In `cmod.lock`, the entry of the package that declares it lists its tools in a new `build_deps` field, written only when not empty.
- The tool is built for the host, in `release`, into `<package>/build/host/<triple>-<compiler>/`, never `build/debug` or `build/release`.
- A step runs with no shell, in an empty staging directory, with stdin from the null device and an environment cleared to `PATH`, the temporary directories, `LC_ALL=C`, `SOURCE_DATE_EPOCH=0` and `CMOD_HOST`, `CMOD_TARGET`, `CMOD_PROFILE`, `CMOD_COMPILER` and `CMOD_PACKAGE`.
- A non-zero exit, a missing output, an output that is a link, any other file left outside the step's `tmp/`, or a missing depfile with `depfile = true` fails the build and installs nothing. Outputs are installed in `build/<profile>/gen/include/` only when their content changed.
- A step reruns only when an output is missing or edited, the tool, arguments, environment or an input's content changed, it is new, or with `--force`.
- `cmod build --dry-run` reports the host build's units marked `host` and each step with its reason. `cmod plan` adds a `generate` array. `cmod explain` names the step behind a header it would write again. The LSP server never runs a step.

### Consent for build-time code: `[security] build_tools`

A fetched package (a git or vendored package, or one inside its checkout) that runs a step, is a tool, or is in a tool's host closure runs code on your machine during the build. It now runs only when the root manifest lists its repository:

```toml
[security]
build_tools = ["github.com/acme/calc", "github.com/acme/mkinc"]
```

- Each entry is one repository URL, matched exactly against the normalised URL the package was resolved from (scheme, user, the host's case and a trailing `/` or `.git` aside): no patterns, no prefixes, never by package name.
- Only the root's `[security]` counts, and `--untrusted` does not bypass it.
- Without consent, `cmod build`, `test`, `run`, `plan` and `build --dry-run` stop before anything is built (exit code 3), naming each package with its URL, locked commit and steps, and the exact line to add.
- The line is consent for the commits locked when it is added. A `cmod resolve`, `update` or `add` that moves such a package to another commit fails until given `--allow-build-tools`:

```sh
cmod update --allow-build-tools
```

- `cmod audit` lists each fetched build-time package, its role, URL, commit and steps, and whether `build_tools` lists it.

Consent is a review record, not a sandbox. A consented tool runs with your permissions. See the [security guide](https://github.com/satishbabariya/cmod/blob/main/docs/guide/security.md).

### Cross builds with code generators

A build for another platform with tool steps used to be refused. It now builds its tools for the host and everything else for the target, so `cmod build --target aarch64-unknown-linux-gnu` on x86-64 Linux runs an x86-64 `mkinc` and compiles an AArch64 consumer.

| Variable | Meaning |
|---|---|
| `HOST_CXX` | The compiler that builds tools, of the root's compiler family. The host triple is asked of it. |
| `HOST_TARGET` | The host triple, instead of what the host compiler reports. It also names the `build/host/<triple>-<compiler>/` directory. |
| `HOST_SCAN_DEPS` | Clang only: the `clang-scan-deps` that host builds scan with. It never reaches the target build. |

- Without `HOST_CXX`, Clang builds the tools with the target build's driver and `--target=<host triple>`, and none of the target's `--target`, `[toolchain] target`, sysroot or flags reach them.
- GCC builds tools with `CXX` only in a native build. A GCC cross build with steps and no `HOST_CXX` fails before anything is built, naming `HOST_CXX`.
- MSVC cross builds with steps stay an error.

### Assembly sources

cmod used to skip `.S`, `.s` and `.asm` files without a word. A package now names its assembly files in `[build] assembly`, with `exclude`'s pattern syntax. Assembly is listed, never discovered, and `[target.*.build]` blocks pick the flavour per compiler and platform. From the `llvm-blake3-asm` test fixture (LLVM 19.1.7's BLAKE3):

```toml
[target.'cfg(all(target_arch = "x86_64", compiler = "msvc"))'.build]
assembly = ["blake3_*_x86-64_windows_msvc.asm"]

[target.'cfg(all(target_arch = "x86_64", not(any(compiler = "msvc", windows, target_os = "cygwin"))))'.build]
assembly = ["blake3_*_x86-64_unix.S"]
```

- `.S` and `.s` go through the Clang or GCC driver with the package's include directories, defines and `extra_flags`. `.asm` is MASM, assembled under MSVC by the `ml64.exe` next to `cl.exe`.
- A pattern that matches no file is an error, in any block, whether or not it applies, so a typo in the MSVC pattern also fails on Linux.
- Assembly units are never cached and are assembled on every build, about 0.1 s per file. Reassembling to the same bytes relinks nothing.
- `cmod check` and `cmod build --verbose` name the assembly files no pattern lists.

### Commands that read the graph

- `cmod emit-cmake` exports generator steps. Every tool becomes an `add_executable` target with a cache variable named after it (`MKINC_EXECUTABLE` for `mkinc`), following LLVM's `LLVM_TABLEGEN` pattern, and each step an `add_custom_command`. It also exports packages with C sources and assembly.
- `cmod compile-commands` has entries for the host builds of local tools, so editors index them.
- `cmod graph` lists build-dependencies marked `(build)`, `--format dot` draws a dashed edge labelled `build`, and `--format json` marks them with `"edge_kind": "build"`. `cmod deps`, `deps --why` and `deps --conflicts` mark build edges too.

## Changes in behaviour

- **`cmod.lock` locks every target's dependencies.** The resolver kept only the `[target.*.dependencies]` blocks that matched `--target`, so the same manifest gave a different lock on each host. As in Cargo, the lockfile now covers `[dependencies]` and every target block, matching or not, of the package, every workspace member and every dependency. A lock made on any host passes `--locked` for any target. The build fetches, builds and links only what its target uses.
- **Path and git dependencies compile for the root build's triple** (`--target`, else the root's `[toolchain] target`, else the host). A dependency's own `[toolchain] target` no longer applies when it is built as a dependency.
- **`compile_commands.json` lists the commands the build runs.** C units show `-std=c17 -x c`, interfaces their `--precompile` command, and assembly units their driver or `ml64` line. Module units get the same BMIs as in the build, in a fixed order.
- **`cfg(...)` keys are parsed when the manifest loads.** The triple is normalised first, so `target_arch = "aarch64"` and `target_os = "macos"` match on Apple Silicon (`arm64-apple-darwin`). An unknown key is an error with a suggestion for a likely typo, instead of silently false.
- **`cmod run`, `test`, `compile-commands` and `plan` honour `--features` and `--no-default-features`.** `cmod run` also honours `--offline`, `--locked` and `--target`.

## Upgrading

The full list is in the CHANGELOG. In short:

**Manifests that now fail to load**

- A `[target.*]` key with an unknown `cfg` key or bare word (`cfg(taget_os = "linux")`, `cfg(linux)`), a `target_family` other than `unix` or `windows`, or one that is neither `cfg(...)` nor a target triple.
- Unquoted values: `cfg(target_os = linux)` used to match Linux. Write `cfg(target_os = "linux")`.
- `profile`, `compiler` or `feature` in a `[target.*.dependencies]` block. Make the dependency optional and enable it from `[features]` with `dep:`.
- A key in a `[target.*.build]` block other than `sources`, `exclude`, `include_dirs`, `extra_flags` and `assembly`.
- One dependency declared in `[dependencies]` and a target block with a different source, version requirement or pin. Only `features` may differ, and they now add up.
- A dependency name with a `.` or `..` segment, a `:`, a `~` before a digit, a control character, a trailing `.` or space, or any character outside ASCII.

`target_os = "darwin"` still loads, but is deprecated in favour of `"macos"`: it matches macOS for now, with a warning.

**Locks to resolve again**

- A lock for a graph with `[target.*.dependencies]` or `[build-dependencies]` gains entries on the next `cmod resolve`. Until then, `cmod resolve --locked` rejects it as outdated, so run `cmod resolve` once.
- `--locked` rejects a lock that lacks a package some dependency declares, as a second `cmod resolve` of an earlier cmod could write.
- In a workspace whose members depend on each other by path, entries are renamed (`path:../calc` becomes `path:calc`) and gain their dependencies ([#188](https://github.com/satishbabariya/cmod/issues/188)).

**Refused as security violations (exit code 3)**

- A git URL with `?`, `#`, `\`, whitespace or a percent-escape, more than one `@` before the host, a `.` or `..` path segment, or a non-ASCII host. Write it as `https://host/path` or `git@host:path`.
- A git dependency whose manifest declares a path dependency outside its own repository. Depend on that package by `git` instead.
- A fetched package that runs build-time code without a `[security] build_tools` entry.
- A `[publish] registry` over `http://` or `git://`, or SSH with a user other than `git`. A local registry needs `CMOD_ALLOW_LOCAL_GIT_URLS=1`.

**Other resolver changes**

- A graph that declares one name from two repositories, or with requirements no single version meets, fails to resolve, naming both declarations. Constrain the name in the root manifest.
- Two names that differ only in case or in `/` against `_` (`a/zz` and `a_zz`) fail to resolve. Rename one.
- A checkout in `build/deps/` of another repository, cloned by an earlier cmod, is an error: delete it or run `cmod clean`. So is a checkout at another commit than the lock's that this cmod did not clone itself: it used to be deleted and cloned again, and is now left alone.
- A `[security] trusted_sources` pattern with a `*` other than a whole last segment (`github.com*`) now matches nothing. Write `github.com/*`.

**One-time rebuilds**

- With `compiler = "gcc"`, `.c` units compile once more, now as C.
- On Windows, the first build recompiles every module implementation unit, non-module unit and assembly source, because object names no longer contain subdirectories.

**Now applied**

- `[target.'cfg(...)'.build]` blocks used to be parsed and ignored. A manifest that already has one now builds with its settings where its key matches.
- A manifest with `[build] assembly` needs this version: older versions ignore the key in `[build]` and the link fails.
- For a package with tool steps, `cmod plan` prints an object with `nodes` and `generate`, instead of an array.

Lockfile and cache formats are unchanged, and a package that uses none of the new tables keeps its cache keys.

## Fixes

- Linux links a dependency that only another dependency calls: under Clang and GCC, archives are linked as one group (`-Wl,--start-group` ... `-Wl,--end-group`) for every target but Apple and MSVC ones ([#184](https://github.com/satishbabariya/cmod/issues/184)).
- GCC compiles `.c` files as C (`-std=c17 -x c`), not as C++.
- MSVC binaries and DLLs link their static-library dependencies.
- `cmod emit-cmake` exports packages with C sources, adding `C` (and `ASM` or `ASM_MASM`) to `LANGUAGES`.
- A `-Xclang` before a dropped module option no longer leaks into C units.
- Windows objects go directly in `obj/`, so a removed source's object is pruned ([#176](https://github.com/satishbabariya/cmod/issues/176)).
- A second `cmod resolve` keeps the dependencies of the packages it reuses. With `root -> a -> b`, it used to drop `b` ([#180](https://github.com/satishbabariya/cmod/issues/180)).
- `--locked` checks the whole dependency graph, not only the root's dependencies ([#181](https://github.com/satishbabariya/cmod/issues/181)).
- One name is one package: a dependency can no longer take over a name the root declares from another repository ([#182](https://github.com/satishbabariya/cmod/issues/182)).
- A git package's path dependencies are resolved and built in its checkout, and may not leave it ([#183](https://github.com/satishbabariya/cmod/issues/183)).
- A dependency whose `cmod.toml` does not load fails `cmod resolve`, `test` and `compile-commands`, naming the file, instead of being skipped.
- The `[publish] registry` URL gets the check dependency URLs get ([#194](https://github.com/satishbabariya/cmod/issues/194)).

## How it was tested

The release PR ([#200](https://github.com/satishbabariya/cmod/pull/200)) introduced `scripts/release-smoke.sh`. It uses a cmod binary the way a new user would, from empty directories outside the repository, with a fresh HOME:

- `init`, `build`, `run` and `test` a new package, and check that a second build does nothing;
- `add` a git dependency from cmod-ecosystem, build and run it, then use `--locked`, `deps --tree`, `sbom`, `verify` and `audit`;
- build and run a workspace, and a package with tests;
- run a local code generator;
- try a fetched generator: refused without consent (exit code 3, nothing built), then built and run with consent;
- build the CMake export.

It passed on the release build on macOS arm64 before tagging, together with `cargo test --all --no-fail-fast` (1384 tests). It now also runs in the e2e CI jobs on Linux (LLVM 17) and macOS, and runs again on the binary `install.sh` fetches after publishing.

CI also builds the `mkinc` + `calc` generator fixture with Clang on Linux and macOS, GCC 14 and MSVC. It cross-builds `calc-lib` for AArch64 on x86-64 Linux and for x86-64 on arm64 macOS, and checks that the tool is the host's and the object the target's. Three LLVM 19.1.7 slices, `llvm-abibreak`, `llvm-blake3` and `llvm-blake3-asm`, are test fixtures.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.10
- [GitHub release v0.1.0-alpha.10](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.10)
- [Full diff from v0.1.0-alpha.9](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.9...v0.1.0-alpha.10)
- [ADR 0003: conditional build settings and generated headers](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0003-conditional-build-settings-and-generated-headers.md)
- [ADR 0005: assembly sources](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0005-assembly-sources.md)
- [ADR 0006: running code generators during the build](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0006-running-code-generators-during-the-build.md)
- Pull requests: [#131](https://github.com/satishbabariya/cmod/pull/131) (ADR 0003), [#166](https://github.com/satishbabariya/cmod/pull/166) (`cfg` keys), [#167](https://github.com/satishbabariya/cmod/pull/167) and [#169](https://github.com/satishbabariya/cmod/pull/169) (generated headers), [#168](https://github.com/satishbabariya/cmod/pull/168) (target locks, build blocks), [#171](https://github.com/satishbabariya/cmod/pull/171) and [#173](https://github.com/satishbabariya/cmod/pull/173) (ADR 0005, assembly), [#177](https://github.com/satishbabariya/cmod/pull/177) (GCC C units, MSVC links), [#178](https://github.com/satishbabariya/cmod/pull/178) (Windows object names), [#179](https://github.com/satishbabariya/cmod/pull/179) (ADR 0006), [#185](https://github.com/satishbabariya/cmod/pull/185) (resolver), [#186](https://github.com/satishbabariya/cmod/pull/186) (archive groups), [#187](https://github.com/satishbabariya/cmod/pull/187), [#189](https://github.com/satishbabariya/cmod/pull/189), [#190](https://github.com/satishbabariya/cmod/pull/190) and [#191](https://github.com/satishbabariya/cmod/pull/191) (ADR 0006 stages), [#193](https://github.com/satishbabariya/cmod/pull/193) (stale checkouts), [#197](https://github.com/satishbabariya/cmod/pull/197) (workspace path dependencies), [#198](https://github.com/satishbabariya/cmod/pull/198) (build edges, `HOST_SCAN_DEPS`, registry URL), [#200](https://github.com/satishbabariya/cmod/pull/200) (release)
