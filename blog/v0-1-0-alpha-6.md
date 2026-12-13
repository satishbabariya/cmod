---
title: "cmod 0.1.0-alpha.6: GCC projects can build git dependencies"
version: "0.1.0-alpha.6"
date: 2026-10-01
summary: "Every dependency is now built with the root package's compiler, and dependency BMIs are found by that compiler's file extension. A `compiler = \"gcc\"` project can build and `import` its git and path dependencies."
---

cmod 0.1.0-alpha.6 fixes a GCC project's first git dependency. Alpha.5 built the root package with GCC, but its git and path dependencies still got Clang's command line and a `.pcm`-only BMI lookup. Both broke any `compiler = "gcc"` project with a dependency. This release has no other changes.

## Fixes

### Dependencies build with the root package's compiler

Each git and path dependency was built with the compiler in its own `[toolchain]`. Every cmod-ecosystem port says `compiler = "clang"`, because that is what `cmod init` writes. So a `compiler = "gcc"` project passed Clang's `--target=` and `--precompile` to g++, which stopped at the first dependency:

```text
g++-14: error: unrecognized command-line option '--target=x86_64-unknown-linux-gnu'
g++-14: error: unrecognized command-line option '--precompile'; did you mean '--compile'?
```

A BMI only works with the compiler that wrote it, so the root's compiler now builds the whole graph: the root manifest's `[toolchain] compiler`, or Clang if it names none. Only the compiler family comes from the root. A dependency keeps its own `cxx_standard`, `stdlib`, `sysroot` and `[build]` flags. ([#127](https://github.com/satishbabariya/cmod/pull/127), [#111](https://github.com/satishbabariya/cmod/issues/111), [ADR 0002](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0002-build-dependencies-with-the-root-compiler.md))

When a dependency names a different compiler, `--verbose` says so, and cmod does not use it:

```text
Compiler github.com/cmod-ecosystem/json declares clang, building it with gcc like the root package
```

### GCC consumers can `import` a dependency's module

cmod looked for each dependency's BMI as `<module>.pcm`. GCC writes `.gcm` and MSVC writes `.ifc`, so under `compiler = "gcc"` a consumer's `import nlohmann.json;` got no module mapping, and g++ stopped with `Unknown CMI mapping`. The BMIs of git, path and workspace dependencies, and the ones `cmod test` and `cmod compile-commands` read, are now found by the backend's own extension. Clang builds look for `.pcm` as before. ([#128](https://github.com/satishbabariya/cmod/pull/128), [#114](https://github.com/satishbabariya/cmod/issues/114))

This is the consumer the CI job builds, with the json port as a git dependency:

```sh
export CXX=g++-14
cmod init --name consumer
sed -i 's/compiler = "clang"/compiler = "gcc"/' cmod.toml
cmod add github.com/cmod-ecosystem/json --branch cmod-support
# src/main.cpp is the file below
cmod resolve
cmod build --verbose
./build/debug/consumer
```

```cpp
// src/main.cpp
#include <cstdio>
#include <map>
#include <memory>
#include <string>
#include <typeinfo>
#include <vector>
import nlohmann.json;
int main() {
    auto j = nlohmann::json::parse("{\"gcc\":14}");
    std::printf("import nlohmann.json works: %s\n", j.dump().c_str());
    return 0;
}
```

It prints `import nlohmann.json works: {"gcc":14}`. The standard headers come before the `import` on purpose. With the import first, g++ 14 fails to instantiate the port's templates. The same happens with plain `g++ -fmodules-ts` and no cmod, so it is a g++ 14 limit, not a cmod one.

## Upgrading

The compiler family is part of the cache key. A dependency whose manifest names the same compiler as the root keeps its key, so a Clang project with Clang dependencies sees no change. A dependency whose manifest names a different compiler gets a new key, and the first build after upgrading rebuilds it once. The cache-key format and the lockfile did not change.

## How it was tested

The `GCC backend (ubuntu, g++-14)` CI job builds five consumers of git dependencies under `compiler = "gcc"`: fmt, json, spdlog, Catch2, and `json-import`, the consumer above. Before #127, the job had to rewrite each fetched dependency's `cmod.toml` with `sed`. That step is gone, so the ports build from their published manifests. Reverting #127 alone turned the job red, and reverting #128 made `json-import` fail with `Unknown CMI mapping`.

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.6](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.6)
- [ADR 0002: build every dependency with the root package's compiler](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0002-build-dependencies-with-the-root-compiler.md)
- [#127, dependencies build with the root compiler](https://github.com/satishbabariya/cmod/pull/127)
- [#128, BMI lookup by the backend's extension](https://github.com/satishbabariya/cmod/pull/128)
- [#130, the release PR](https://github.com/satishbabariya/cmod/pull/130)
- [Full diff from v0.1.0-alpha.5](https://github.com/satishbabariya/cmod/compare/v0.1.0-alpha.5...v0.1.0-alpha.6)
