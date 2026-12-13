---
title: "cmod 0.1.0-alpha.9: the commands around the build do what they say"
version: "0.1.0-alpha.9"
date: 2026-12-07
summary: "`emit-cmake`, `migrate cmake`, `vendor`, `graph`, `sbom`, `toolchain check` and `init` now produce working results, offline builds never fetch, and `add`, `remove` and `tidy --apply` keep `cmod.toml` as written. Workspace members are named by their package name."
---

The commands around the build now do what they say. `cmod emit-cmake` writes a CMakeLists.txt that CMake builds, and `cmod migrate cmake` produces a package that builds, fmt's own CMakeLists.txt included. Vendored dependencies are used, can be committed, and are verified, and `--offline` builds never fetch. `cmod graph` draws the module graph, `cmod sbom` writes valid CycloneDX, and every lockfile cmod writes passes `--verify`. Clang builds scan with the compiler's own `clang-scan-deps`, and `cmod toolchain check` checks the toolchain the build uses. `cmod init` sets up git and a package that runs, and joins the workspace it is created in. `cmod add`, `remove`, `tidy --apply` and `workspace add`/`remove` change only what they must in `cmod.toml`.

## What's new

### CMake export and migration

`cmod emit-cmake` listed every source in one target and nothing else, so CMake rejected every module interface ("not found in a FILE_SET of type CXX_MODULES"). Now:

- every package gets its own target: the package or each workspace member, its path dependencies, and its git dependencies checked out at their locked commits;
- module interfaces and partitions go in a `CXX_MODULES` file set;
- include directories and extra flags carry over, and targets link the targets of the dependencies they declare;
- it asks Clang for full BMIs (`-fno-modules-reduced-bmi`, where supported), as `cmod build` makes.

All eleven offline examples and the five real-world consumers CI builds now build and run with CMake 3.28 and Ninja.

`cmod migrate cmake` used to write `[module] root = "src/lib.cppm"`, a file that did not exist, and named the module `local.<project>` whatever the sources declared. It now picks the target the package is made from (an executable named after the project, else a library). It takes that target's sources, include directories, options and definitions, and those of the targets it links. It reads the module name and root from the source that exports it, and sets `[build] sources` and `exclude` when the sources are not all in `src/`. Flags set under `if()` are listed in TODO comments instead of applied.

### Vendoring and offline builds

`cmod vendor` wrote `vendor/github.com_user_repo`, but builds looked for `vendor/github.com/user/repo`, so a vendored dependency was never used. `cmod vendor` also copied each checkout with its `.git`, at whatever commit `build/deps/` had. Now:

- builds find what `cmod vendor` writes, and `--offline` never fetches, nor deletes a stale checkout. A dependency that is not vendored or checked out at its locked commit is an error;
- `cmod vendor` exports the locked commit's files, keeping executable bits and links, and records the commit and each file's SHA-256 in `.cmod-checksum.json`;
- it writes relative paths in `vendor/config.toml`, a `vendor/.gitignore` for build outputs, and honours `--offline`;
- a build refuses a vendored package at another commit or with a changed file (exit code 3 for a changed file), and `cmod verify` reports both. Files are checked against `.cmod-checksum.json`: a vendored copy with a `.git` instead is checked for its commit only, and a copy with neither is accepted unchecked.

```sh
cmod vendor
git add vendor
cmod --offline build
```

### `cmod init`

- It creates a git repository with `/build/` ignored, unless the directory is already in one. `--vcs none` creates neither.
- The generated module exports a greeting that `main` prints and the test checks, formatted as the `.clang-format` it writes, so `cmod fmt --check` passes.
- A name that cannot be a C++ identifier (`std`, a keyword, a leading digit, `.`) is refused.
- Inside a workspace, the new package is added to `[workspace] members`, unless a member pattern already matches it or `exclude` covers it. A name another member has is refused before anything is written.

```sh
mkdir hello && cd hello
cmod init               # a package named hello, in a new git repository
# or: cmod init --vcs none, for no repository and no .gitignore
```

### Workspace members are named by their package name

With `members = ["crates/*"]`, members were named by their directory (`crates/a`), while path dependencies were matched to members by their key (`a`). None matched, so `b` could build before `a`, and libraries were named `libcrates_a.a`. Members are now named by their `[package] name`, and a path dependency is matched to the member whose directory it points at, whatever its key.

- Two members sharing a name, or a name that cannot name a directory (`../x`), are an error.
- `exclude` now covers the directories inside an excluded one.
- `cmod workspace remove` takes a name or a directory, and excludes a member a glob matches instead of reporting it removed while leaving it in place.
- `cmod workspace add libs/util` names the scaffolded package `util`.

### Manifest edits keep the file as written

`cmod add`, `cmod remove` and `cmod tidy --apply` rewrote the whole `cmod.toml`, dropping every comment and adding every empty table. They now change `[dependencies]` only:

- removed dependencies go with their comments;
- new or changed ones are written as `name = "^1"`, or an inline table of the fields that differ from the defaults;
- the rest of the file is untouched, line endings included.

`cmod add x@^2` for a dependency given as a table (a git source, a path, features) now changes its version only. It used to replace it with `x = "^2"`, dropping its source and settings. `cmod workspace add` and `remove`, and with them `cmod init`, edit only `[workspace] members` and `exclude`.

## Upgrading

- Workspace members are named by their `[package] name`, so `-p crates/a` becomes `-p a`.
- Member build directories move (`build/debug/crates/a` to `build/debug/a`), so the first workspace build rebuilds those members.
- Two members sharing a package name are now an error.
- Run `cmod vendor` again to rewrite `vendor/` in the new layout.
- The first Clang build after upgrading may scan every source again.
- Manifest, lockfile and cache formats are unchanged.

## Security

rustls, the TLS library behind cmod's HTTPS connections (remote cache, BMI distribution, distributed build workers), is updated from 0.23.37 to 0.23.46, and rustls-webpki from 0.103.13 to 0.103.16, for three advisories:

- `Debug` formatting of a session could print TLS master secrets and resumption PSKs;
- an unauthenticated ServerHello could poison the key-exchange record that later handshakes to that host reuse;
- Brotli certificate decompression could allocate an attacker-chosen amount of memory.

## Fixes

- Every lockfile cmod writes verifies. `cmod add` and `cmod remove` kept the hash of the lockfile they loaded, so `cmod build --verify` rejected what they had just written. `cmod update` and a build's own resolve dropped the hash, which turned the check off.
- `cmod fmt --check`, `cmod lint --deny-warnings` and `cmod check` report their findings, such as `error: 2 file(s) need formatting: a/src/main.cpp, b/src/main.cpp`, instead of "build failed". The exit code is still 1.
- `cmod verify` and `cmod build --verify` find dependency checkouts, check vendored copies against their checksums, and report local changes to a checkout in `build/deps/`.
- `cmod graph` shows the graph. The tree starts from the units nothing imports, partitions included, and modules of dependencies are named after the dependency. `--format dot` draws the edges, `--format json` adds `external_imports`, and `--status` and `--timing` read the build state the build writes.
- `cmod sbom` writes valid CycloneDX: hashes without the `sha256:` prefix, a `bom-ref` per component, and an RFC 4122 serial number. The BOM of an fmt consumer and of the path-deps example validates against the CycloneDX 1.5 schema.
- Clang builds scan with the compiler's own `clang-scan-deps`: beside the compiler, named like it (`clang++-20` to `clang-scan-deps-20`), or beside the binary it links to (`/usr/bin/clang++` to `/usr/lib/llvm-18/bin/clang-scan-deps`), before `PATH`. Debian and Ubuntu, which install only versioned scanners, now scan.
- `cmod toolchain check` runs the compiler the build would (`CXX` or detection), reports its path and version, and fails if it does not run or does not satisfy `[toolchain] version`. It warns about compilers that cannot build modules (Apple clang, GCC before 14) and reports the dependency scanner. `cmod build` warns when the compiler does not satisfy `[toolchain] version`.

## How it was tested

- The release PR ([#160](https://github.com/satishbabariya/cmod/pull/160)) records that `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass, and that every included PR merged with CI green on all 21 checks.
- The tag is on the merge commit of [#165](https://github.com/satishbabariya/cmod/pull/165), which moved CI to Ubuntu 24.04 runners where Ubuntu 26.04 broke it. It also pinned the `x86_64` and `aarch64-unknown-linux-gnu` release builds to `ubuntu-24.04`, the image alpha.8 was built on, so the Linux binaries do not need Ubuntu 26.04's glibc.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md), section 0.1.0-alpha.9
- [GitHub release v0.1.0-alpha.9](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.9)
- [Full diff from v0.1.0-alpha.8](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.8...v0.1.0-alpha.9)
- Pull requests: [#148](https://github.com/satishbabariya/cmod/pull/148) (`emit-cmake`), [#149](https://github.com/satishbabariya/cmod/pull/149) (lockfile hash), [#150](https://github.com/satishbabariya/cmod/pull/150) (`migrate cmake`), [#151](https://github.com/satishbabariya/cmod/pull/151) (fmt, lint and check findings), [#152](https://github.com/satishbabariya/cmod/pull/152) (vendoring, offline), [#153](https://github.com/satishbabariya/cmod/pull/153) (`graph`), [#154](https://github.com/satishbabariya/cmod/pull/154) (`sbom`), [#155](https://github.com/satishbabariya/cmod/pull/155) (`clang-scan-deps`, `toolchain check`), [#156](https://github.com/satishbabariya/cmod/pull/156) (`init`), [#157](https://github.com/satishbabariya/cmod/pull/157) (workspace members), [#158](https://github.com/satishbabariya/cmod/pull/158) (`init` in a workspace), [#159](https://github.com/satishbabariya/cmod/pull/159) (manifest edits), [#160](https://github.com/satishbabariya/cmod/pull/160) (release), [#165](https://github.com/satishbabariya/cmod/pull/165) (CI runners, rustls)
