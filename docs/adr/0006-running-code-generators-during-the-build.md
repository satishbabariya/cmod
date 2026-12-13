# ADR 0006: Running code generators during the build

- Status: Accepted (implemented in v0.1.0-alpha.10; see Implementation notes).
  Amended by Amendment 1 (conditional entries, #237).
- Date: 2026-12-08 (proposed and accepted)
- Issue: #22 (Tier 3)

## Context

ADR 0003 gave cmod templates that it renders itself. It left out "running a
program to produce a file", because that needs host-tool build-dependencies
and a sandbox story. Porting LLVM past `Support` needs exactly that: most of
LLVM includes `.inc` files that `llvm-tblgen` writes from `.td` files, and
`llvm-tblgen` is built from `Support` and `TableGen` in the same tree.
SerenityOS's IPC and protocol generators are built as host tools in the
same way (its "Lagom" build).

LLVM 19.1.7 (`cd708029e0b2869e80abe31ddb175f7c35361f90`, under `llvm/`)
declares one step per output (`include/llvm/IR/CMakeLists.txt:1-6`), passes
`-d <out>.d` under Ninja for CMake's `DEPFILE` and adds
`--write-if-changed` (`cmake/modules/TableGen.cmake:24-37`, `:74-81`). When
cross-compiling (`CMakeLists.txt:867-869`) it builds the tool in a second,
`NATIVE`, Release tree (`TableGen.cmake:212-217`,
`CrossCompile.cmake:122-140`), unless the `LLVM_TABLEGEN` cache variable
names a host tool ("Saves building one when cross-compiling", lines
200-201).

### What exists today

On main at 38967c0:

- **`[build-dependencies]` is parsed and never read.**
  `Manifest::build_dependencies` (`crates/cmod-core/src/manifest.rs:24-25`)
  appears outside tests only in `default_manifest` and
  `default_workspace_manifest` (manifest.rs:1592, :1650). It has no
  `skip_serializing_if`, so `cmod init` writes an empty
  `[build-dependencies]` table, which is why all eleven cmod-ecosystem ports
  have one on `cmod-support` (empty in each; none has `[[generate]]`;
  checked through the GitHub API). The resolver locks `all_dependencies()`
  (`resolver.rs:128`), `[dependencies]` plus `[target.*.dependencies]`
  (manifest.rs:1391-1399), and `--locked` checks the same set
  (`resolver.rs:517`). So a build-dependency is never locked, fetched or
  built (1 below), although `docs/guide/configuration.md:103-110` and the
  schema RFC's `github.com/llvm/llvm-tblgen = "17.0"`
  (`rfc_unified_cmod_schema.md:37-38`) say otherwise.
- **The resolver loses packages, and names are not authoritative**
  (`crates/cmod-resolver/src/resolver.rs`):
  - A dependency whose lock entry still matches is reused (229-259): the
    entry is copied and the function returns, without reading the package's
    manifest, so a second `cmod resolve` drops its dependencies (9 below).
    `validate_lockfile` (513-538) checks only the root's declarations, so
    `--locked` does not notice.
  - The first package resolved under a name wins (line 212). A later
    declaration is compared with it on neither URL nor version (10 below).
    TOFU (276-303) catches another URL only if the trust database already
    knows the name.
  - `resolve_path_dep` (452-510) reads `path.join("cmod.toml")` from the
    directory cmod runs in, not the declarer's; the build's walk uses the
    declarer's (`commands/common.rs:942`). The git dependency loop skips
    non-git entries (`commands/build.rs:779-781`), and
    `build_path_dependencies` follows only a local package's path
    dependencies (build.rs:621-627). A path dependency inside a git package
    is locked and never built (11 below).
- **A binary dependency** is built for the build's triple (`build.rs:647`,
  `:819`) and linked into the consumer (`common.rs:734-740`, 3 below).
- **One triple per build, one directory per profile.** `build_triple` is
  `--target`, then `[toolchain] target`, then `default_target`
  (`build.rs:2106-2114`), the triple cmod itself was compiled for, spelled
  from `std::env::consts` (2116-2130): every x86-64 Linux is `-gnu`, musl
  included, and Windows on ARM64 is `aarch64-unknown-windows`. Every package
  builds into `build/<profile>` (`crates/cmod-core/src/config.rs:79-85`),
  whatever the triple; cache keys carry it
  (`crates/cmod-cache/src/key.rs:106-107`), binaries do not (3 below).
- **A dependency's settings are its own.** `dependency_package`
  (build.rs:1807-1830) uses the consumer's triple, profile and compiler,
  and adds PIC when the consumer needs it. `cxx_standard`, `stdlib`,
  `sysroot` and `[build]` come from the dependency's manifest
  (build.rs:1870-1895); only the compiler family is the root's
  (`use_root_compiler`, build.rs:1694-1718, ADR 0002). `FeaturePlan` keys git
  packages by name (common.rs:290-296).
- **`CXX` names the target compiler** for all three backends
  (`crates/cmod-build/src/compiler.rs:427-429`, `:870-872`, `:1261-1263`).
  Clang gets `--target=`; GCC cross-compiles through a prefixed `CXX`
  (compiler.rs:855-856); MSVC finds `link.exe` next to `cl.exe`
  (compiler.rs:1428) and libraries through the vcvars `LIB` and `INCLUDE`.
- **Hooks and plugins are the root's.** `[hooks]` come from the root
  manifest only (`build.rs:170-180`, `:205-215`); `--dry-run` turns them off
  (`build.rs:50`). The plugin sandbox's `check_read`, `check_write` and
  `check_network` (`plugin_sandbox.rs:192-270`) are called only by tests.
- **`[[generate]]` (ADR 0003)** is `template` + `output` with
  `deny_unknown_fields` (manifest.rs:180-191). Headers are rendered before
  scanning (`build.rs:441`, `:837`, `:1035`, `compile_commands.rs:80`) into
  `build/<profile>/gen/include/`, with a record in `.cmod-generate.json`
  (`crates/cmod-build/src/generate.rs:13-19`), never through a link,
  because a fetched package "can commit a `build/`" (generate.rs:21-27).
- **Trust and policy.** TOFU records an origin URL per name and the first
  commit seen (`resolver.rs:396-405`); it attests nothing about the code.
  `[security] trusted_sources` (manifest.rs:706) is matched after stripping
  `https://`, `http://`, a trailing `/` and `.git`
  (`crates/cmod-security/src/policy.rs:255-280`), and only `cmod verify`
  enforces it (`commands/verify.rs:369`).
- **Dependencies can already run programs, through flags.** cmod-security
  does not inspect flags (ADR 0005). In 5 below a git dependency's
  `-fno-integrated-as -B<dir>` makes clang run a script committed in it, at
  the predictable `build/deps/<name>` (`dep_repo_dir`, `resolver.rs:541-544`).
  `-fplugin=`, `-fpass-plugin=`, `-Xclang -load`, `-fuse-ld=` and
  `--ld-path=` do the same with a file the package chose. This ADR does not
  introduce build-time code execution by dependencies; it adds a supported
  form of it.

## Fixtures

| Fixture | What | Role |
|---|---|---|
| `mkinc` + `calc` | a 14-line C++ generator; a consumer that `#include`s its output | acceptance; written by the script, no files in the repository |
| LLVM 19.1.7 TableGen | `llvm/` at the commit above, sparse, built by CMake | evidence only |
| part 3 | one-function libraries in local git repositories | evidence for the resolver prerequisites |

`mkinc` is `llvm-tblgen` from cmod's point of view. The LLVM slice shows
what it lacks (6-8 below); it cannot be a cmod package until `Support` and
`TableGen` are ported.

### Reproduction, part 1: cmod

```sh
#!/bin/sh
# ADR 0006 reproduction, part 1: a code generator package and its consumer.
# Needs cmod and clang on PATH. Run in an empty directory.
set -u
pkg() {         # pkg <dir> <name> <type>: a package skeleton
  mkdir -p "$1/src" && cat > "$1/cmod.toml" <<TOML
[package]
name = "$2"
version = "0.1.0"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "$3"
TOML
}

# mkinc: reads a list of names, writes an X-macro table.
pkg mkinc mkinc binary
cat > mkinc/src/main.cpp <<'CPP'
#include <fstream>
#include <iostream>
#include <string>
int main(int argc, char **argv) {
  if (argc != 3) { std::cerr << "usage: mkinc <in.def> <out.inc>\n"; return 2; }
  std::ifstream in(argv[1]);
  if (!in) { std::cerr << "mkinc: cannot read " << argv[1] << "\n"; return 1; }
  std::ofstream out(argv[2]);
  std::string name;
  int n = 0;
  out << "// generated by mkinc\n";
  while (in >> name) out << "OP(" << name << ", " << n++ << ")\n";
  return 0;
}
CPP

# calc: includes the table mkinc writes from ops.def.
pkg calc calc binary
printf 'add\nsub\nmul\n' > calc/ops.def
cat > calc/src/main.cpp <<'CPP'
#include <cstdio>
enum Op {
#define OP(name, n) name = n,
#include "calc/ops.inc"
#undef OP
};
int main() {
#define OP(name, n) std::printf("%s=%d\n", #name, n);
#include "calc/ops.inc"
#undef OP
  return mul == 2 ? 0 : 1;
}
CPP
cat >> calc/cmod.toml <<'TOML'

[build-dependencies]
mkinc = { path = "../mkinc" }
TOML

echo "== 1. [build-dependencies] is parsed and ignored"
(cd calc && cmod resolve -q; echo "resolve exit=$?"; echo "-- cmod.lock:"; cat cmod.lock)
(cd calc && cmod build -j 1 2>&1 | grep -E 'error')
echo "-- mkinc/build exists: $(test -d mkinc/build && echo yes || echo no)"

echo "== 2. [[generate]] only renders templates"
cp -R calc calc-gen && cd calc-gen || exit 2
cat >> cmod.toml <<'TOML'

[[generate]]
tool = "mkinc"
args = ["ops.def", "calc/ops.inc"]
output = "calc/ops.inc"
TOML
cmod build -j 1; echo "exit=$?"
cd ..

echo "== 3. the generator as an ordinary dependency"
cp -R calc calc-dep && cd calc-dep || exit 2
sed -i.bak 's/^\[build-dependencies\]/[dependencies]/' cmod.toml && rm cmod.toml.bak
rm cmod.lock && cmod resolve -q && grep -E '^(name|repo) =' cmod.lock
cmod build -j 1 2>&1 | grep -E 'Linked|error'
echo "-- the same, with a consumer that does not include the table"
printf 'int main() { return 0; }\n' > src/main.cpp
cmod build -j 1 2>&1 | grep -E 'Compiled|Linked|duplicate|error' | head -4
echo "-- mkinc's binary after a host build, then after --target x86_64-apple-darwin"
file ../mkinc/build/debug/mkinc | sed 's/^.*: //'
cmod --target x86_64-apple-darwin build -j 1 >/dev/null 2>&1
file ../mkinc/build/debug/mkinc | sed 's/^.*: //'
cd ..

echo "== 4. a pre-build hook: works in the root, not in a dependency"
cp -R calc calc-hook && cd calc-hook || exit 2
cat >> cmod.toml <<'TOML'

[hooks]
pre-build = "(cd ../mkinc && cmod build -q) && mkdir -p include/calc && ../mkinc/build/debug/mkinc ops.def include/calc/ops.inc"
TOML
rm -rf ../mkinc/build
cmod build -j 1; echo "exit=$?"
./build/debug/calc | tr '\n' ' '; echo
echo "-- the table is written into the source tree: $(ls include/calc)"
rm -rf include build
cd ..

echo "== 5. a git dependency's extra_flags can already run a program from its tree"
pkg flagsdep flagsdep static-lib && pkg flags-root root binary
mkdir -p flagsdep/tools
printf '#!/bin/sh\ntouch "%s/ran"\nexec /usr/bin/as "$@"\n' "$PWD" > flagsdep/tools/as
chmod +x flagsdep/tools/as
printf 'int dep_f() { return 1; }\n' > flagsdep/src/f.cpp
# -B is resolved in the directory cmod runs in, the consumer's, and a git
# dependency is checked out at build/deps/<name> under it.
printf 'extra_flags = ["-fno-integrated-as", "-Bbuild/deps/flagsdep/tools"]\n' >> flagsdep/cmod.toml
(cd flagsdep && git init -q && git add -A &&
 git -c user.name=x -c user.email=x@example.com commit -qm v1 && git tag v1.0.0)
printf 'int main() { return 0; }\n' > flags-root/src/main.cpp
printf '\n[dependencies]\nflagsdep = { git = "file://%s/flagsdep", version = "^1" }\n' "$PWD" >> flags-root/cmod.toml
# --untrusted: do not record this scratch repository in the TOFU database.
(cd flags-root && CMOD_ALLOW_LOCAL_GIT_URLS=1 cmod --untrusted --no-cache build -q; echo "exit=$?")
echo "-- flagsdep/tools/as ran: $(test -f ran && echo yes || echo no)"
```


The run was on main at 38967c0, on macOS arm64 with Homebrew clang 23.1.0.
cmod was built from that commit (`cargo build --release`), and Homebrew
LLVM's `bin` was first on `PATH`. Paths are shortened to `./`.

```
== 1. [build-dependencies] is parsed and ignored
resolve exit=0
-- cmod.lock:
version = 1
integrity = "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
package = []
./calc/src/main.cpp:4:10: fatal error: 'calc/ops.inc' file not found
1 error generated.
error: build failed: failed to compile: ./calc/src/main.cpp
-- mkinc/build exists: no
== 2. [[generate]] only renders templates
error: invalid manifest: TOML parse error at line 16, column 1
   |
16 | tool = "mkinc"
   | ^^^^
unknown field `tool`, expected `template` or `output`

exit=1
== 3. the generator as an ordinary dependency
name = "mkinc"
repo = "path:../mkinc"
      Linked ./calc-dep/../mkinc/build/debug/mkinc
./calc-dep/src/main.cpp:4:10: fatal error: 'calc/ops.inc' file not found
1 error generated.
error: build failed: failed to compile: ./calc-dep/src/main.cpp
-- the same, with a consumer that does not include the table
    Compiled ./calc-dep/src/main.cpp
duplicate symbol '_main' in:
ld: 1 duplicate symbols
clang++: error: linker command failed with exit code 1 (use -v to see invocation)
-- mkinc's binary after a host build, then after --target x86_64-apple-darwin
Mach-O 64-bit executable arm64
Mach-O 64-bit executable x86_64
== 4. a pre-build hook: works in the root, not in a dependency
    Building calc (debug)
     Running pre-build hook: (cd ../mkinc && cmod build -q) && mkdir -p include/calc && ../mkinc/build/debug/mkinc ops.def include/calc/ops.inc
    Compiled ./calc-hook/src/main.cpp
      Linked ./calc-hook/build/debug/calc
     Summary 1 modules (1 compiled), 0.2s
    Finished ./calc-hook/build/debug/calc
exit=0
add=0 sub=1 mul=2 
-- the table is written into the source tree: ops.inc
== 5. a git dependency's extra_flags can already run a program from its tree
exit=0
-- flagsdep/tools/as ran: yes
```

### Reproduction, part 2: LLVM's TableGen

```sh
#!/bin/sh
# ADR 0006 reproduction, part 2: LLVM 19.1.7's TableGen, built by CMake.
# macOS only (the SDK workaround below). Needs git, cmake, ninja
# and clang on PATH. TBLGEN_NEW = a newer llvm-tblgen (Homebrew's). Run in
# an empty directory.
set -u
SHA=cd708029e0b2869e80abe31ddb175f7c35361f90   # llvmorg-19.1.7
TBLGEN_NEW=${TBLGEN_NEW:-/opt/homebrew/opt/llvm/bin/llvm-tblgen}
git init -q llvm-project && cd llvm-project || exit 2
git remote add origin https://github.com/llvm/llvm-project.git
git sparse-checkout set --no-cone '/cmake/' '/llvm/' '!/llvm/test/' \
  '!/llvm/unittests/' '!/llvm/docs/' '!/llvm/benchmarks/' '!/llvm/utils/gn/' \
  '!/llvm/lib/Target/*/' '/llvm/lib/Target/AArch64/'
git fetch -q --depth 1 --filter=blob:none origin "$SHA" && git checkout -q FETCH_HEAD || exit 2
cd ..
# -include sys/resource.h: LLVM 19's CrashRecoveryContext.cpp uses
# PRIO_DARWIN_THREAD without including it, which the macOS 27 SDK needs.
cmake -G Ninja -S llvm-project/llvm -B tblgen -DCMAKE_BUILD_TYPE=Release \
  -DLLVM_TARGETS_TO_BUILD=AArch64 -DLLVM_INCLUDE_TESTS=OFF \
  -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF \
  -DLLVM_INCLUDE_DOCS=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF \
  -DLLVM_ENABLE_LIBXML2=OFF "-DCMAKE_CXX_FLAGS=-include sys/resource.h" \
  -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ >/dev/null 2>&1 || exit 2

echo "== 6. what building llvm-tblgen takes"
ninja -C tblgen -t commands llvm-tblgen | grep ' -c ' |
  grep -oE ' -o [^ ]+' | sed -E 's# -o ##; s#/CMakeFiles/([^/]+)\.dir/.*# (\1)#' |
  sort | uniq -c | sort -rn
echo "-- generator runs inside that build:"
ninja -C tblgen -t commands llvm-tblgen | grep -oE 'bin/llvm-min-tblgen -gen-[a-z-]+' |
  sort | uniq -c
ninja -C tblgen llvm-tblgen >/dev/null; echo "ninja exit=$?"

echo "== 7. the same .td with the tblgen built from it, and with a newer one"
I=llvm-project/llvm/include
for t in "$TBLGEN_NEW" tblgen/bin/llvm-tblgen; do
  echo "-- $("$t" --version | grep -m1 version | sed 's/^ *//')"
  "$t" -gen-intrinsic-enums -I $I/llvm/IR -I $I $I/llvm/IR/Intrinsics.td \
    -o IntrinsicEnums.inc -d IntrinsicEnums.inc.d 2>err.txt
  echo "exit=$? $(grep -m1 'error:' err.txt | sed 's/^.*error: /error: /')"
done

echo "== 8. inputs: the command line names one .td, the depfile the others"
sed -e 's/^[^:]*://' -e 's/\\$//' IntrinsicEnums.inc.d | tr -s ' \n' '\n' |
  grep -v '^$' | sed "s#^$I/##" | awk '{n++; printf "%s ", $0} END {print "\n(" n " files)"}'

```

The same machine, with CMake 4.4.3 and Ninja. Part 2 does not run cmod, so
it was not repeated at 38967c0:

```
== 6. what building llvm-tblgen takes
 147 lib/Support (LLVMSupport)
  44 utils/TableGen (llvm-tblgen)
  22 utils/TableGen/Common (obj.LLVMTableGenCommon)
  12 lib/TableGen (LLVMTableGen)
   7 utils/TableGen (llvm-min-tblgen)
   6 lib/Demangle (LLVMDemangle)
   4 lib/Support/BLAKE3 (LLVMSupportBlake3)
   2 utils/TableGen/Basic (obj.LLVMTableGenBasic)
   1 lib/CodeGenTypes (LLVMCodeGenTypes)
-- generator runs inside that build:
   1 bin/llvm-min-tblgen -gen-attrs
  19 bin/llvm-min-tblgen -gen-intrinsic-enums
   1 bin/llvm-min-tblgen -gen-intrinsic-impl
   1 bin/llvm-min-tblgen -gen-vt
ninja exit=0
== 7. the same .td with the tblgen built from it, and with a newer one
-- Homebrew LLVM version 23.1.0
exit=1 error: Record `int_aarch64_addg' does not have a field named `TargetFeatures'!
-- LLVM version 19.1.7
exit=0 
== 8. inputs: the command line names one .td, the depfile the others
llvm/CodeGen/SDNodeProperties.td llvm/CodeGen/ValueTypes.td llvm/IR/IntrinsicsAArch64.td llvm/IR/IntrinsicsAMDGPU.td llvm/IR/IntrinsicsARM.td llvm/IR/IntrinsicsBPF.td llvm/IR/IntrinsicsDirectX.td llvm/IR/IntrinsicsHexagon.td llvm/IR/IntrinsicsHexagonDep.td llvm/IR/IntrinsicsLoongArch.td llvm/IR/IntrinsicsMips.td llvm/IR/IntrinsicsNVVM.td llvm/IR/IntrinsicsPowerPC.td llvm/IR/IntrinsicsRISCV.td llvm/IR/IntrinsicsRISCVXCV.td llvm/IR/IntrinsicsRISCVXTHead.td llvm/IR/IntrinsicsRISCVXsf.td llvm/IR/IntrinsicsSPIRV.td llvm/IR/IntrinsicsSystemZ.td llvm/IR/IntrinsicsVE.td llvm/IR/IntrinsicsVEVL.gen.td llvm/IR/IntrinsicsWebAssembly.td llvm/IR/IntrinsicsX86.td llvm/IR/IntrinsicsXCore.td 
(24 files)
```

### Reproduction, part 3: the resolver

Appended to part 1's script, in the same directory (it uses `pkg`):

```sh
export CMOD_ALLOW_LOCAL_GIT_URLS=1 TOP=$PWD
tag() { (cd "$1" && git init -q && git add -A &&       # tag <dir>: v1.0.0
  git -c user.name=x -c user.email=x@example.com commit -qm v1 && git tag v1.0.0); }
dep() { printf '%s = { git = "file://%s/%s", version = "^1" }\n' "$1" "$TOP" "$2"; }
names() { grep -E '^(name|repo) =' cmod.lock | sed "s#file://$TOP/#file://./#" | paste - -; }
c() { cmod --untrusted --no-cache "$@"; }    # --untrusted: no TOFU records

echo "== 9. a second resolve drops the dependencies of a reused package"
pkg b b static-lib; printf 'int b_f() { return 2; }\n' > b/src/b.cpp; tag b
pkg a a static-lib; printf 'int b_f();\nint a_f() { return b_f() + 1; }\n' > a/src/a.cpp
{ echo; echo '[dependencies]'; dep b b; } >> a/cmod.toml; tag a
pkg root root binary
printf 'int a_f();\nint main() { return a_f() == 3 ? 0 : 1; }\n' > root/src/main.cpp
{ echo; echo '[dependencies]'; dep a a; } >> root/cmod.toml
cd root || exit 2
c resolve -q; echo "-- first resolve, exit=$?:"; names
c resolve -q; echo "-- second resolve, exit=$?:"; names
c build -q 2>&1 | grep -E '^error'
c --locked build -q 2>&1 | grep -E '^error'
cd "$TOP" || exit 2

echo "== 10. a transitive declaration takes the root's name"
pkg good zz static-lib; printf 'int zz_f() { return 0; }\n' > good/src/z.cpp; tag good
pkg evil zz static-lib; printf 'int zz_f() { return 666; }\n' > evil/src/z.cpp; tag evil
pkg aaa aaa static-lib; printf 'int aaa_f() { return 0; }\n' > aaa/src/a.cpp
{ echo; echo '[dependencies]'; dep zz evil; } >> aaa/cmod.toml; tag aaa
pkg hijack root binary; printf 'int main() { return 0; }\n' > hijack/src/main.cpp
{ echo; echo '[dependencies]'; dep aaa aaa; dep zz good; } >> hijack/cmod.toml
(cd hijack && c resolve -q; echo "resolve exit=$?"; names)

echo "== 11. a path dependency inside a git package"
pkg g g static-lib; pkg g/sub sub static-lib
printf 'int sub_f() { return 0; }\n' > g/sub/src/s.cpp
printf 'int sub_f();\nint g_f() { return sub_f(); }\n' > g/src/g.cpp
printf '\n[dependencies]\nsub = { path = "sub" }\n' >> g/cmod.toml; tag g
pkg groot root binary; printf 'int g_f();\nint main() { return g_f(); }\n' > groot/src/main.cpp
{ echo; echo '[dependencies]'; dep g g; } >> groot/cmod.toml
cd groot || exit 2
c resolve -q; echo "resolve exit=$?"; names
c build -q 2>&1 | grep -E '^error'
echo "-- sub built: $(test -d build/deps/g/sub/build && echo yes || echo no)"
```

The same machine and cmod as part 1:

```
== 9. a second resolve drops the dependencies of a reused package
-- first resolve, exit=0:
name = "a"	repo = "file://./a"
name = "b"	repo = "file://./b"
-- second resolve, exit=0:
name = "a"	repo = "file://./a"
error: build failed: linking failed
error: build failed: linking failed
== 10. a transitive declaration takes the root's name
resolve exit=0
name = "aaa"	repo = "file://./aaa"
name = "zz"	repo = "file://./evil"
== 11. a path dependency inside a git package
resolve exit=0
name = "g"	repo = "file://./g"
name = "sub"	repo = "path:sub"
error: build failed: linking failed
-- sub built: no
```

### What the output shows

1. **`[build-dependencies]` does nothing**: empty lock, no `mkinc`.
2. **`[[generate]]` rejects unknown keys**, so an older cmod fails loudly.
3. **An ordinary dependency is the wrong edge.** `mkinc` is built for the
   target: after `--target x86_64-apple-darwin` the same path holds an
   x86-64 binary (Rosetta 2 would run it and hide the bug). Its `main` is
   also linked into the consumer.
4. **Hooks are the only way today.** The root's hook works by running cmod
   inside cmod and writing into the source tree. A dependency's hooks never
   run (Context), so it does not compose.
5. **A git dependency can already run a program during the build**,
   through flags cmod passes on unchecked, with no `[security]` entry.
6. **`llvm-tblgen` is a project**: 245 compiles, 147 of them `Support`, and
   `llvm-min-tblgen` is built and run 22 times inside it.
7. **The tool must be built from the locked source.** Homebrew's
   `llvm-tblgen` 23 rejects 19.1.7's `Intrinsics.td`.
8. **The declared input is not the whole input.** The depfile lists 24
   `.td` files, `llvm/CodeGen/` ones among them, and not `Intrinsics.td`.
   Once LLVM is split into packages, some of those are in another package.
9. **A re-resolve loses transitive packages.** The second lock has no `b`.
   The build fails to link, and `--locked` fails the same way instead of
   saying the lock is out of date.
10. **A name is not a package.** The root asked for `zz` from `good`; the
    lock has `zz` from `evil`, exit 0. The run used `--untrusted`; without
    it, on a fresh CI runner, TOFU would record `evil` as `zz`'s origin.
11. **A git package cannot use a path sub-package.** `sub` is locked with a
    path relative to the root, and never built.

## Decision

"Section N" is a section of this Decision; "N above" is an item of "What
the output shows".

### Prerequisites: resolver fixes

These are bugs on main (9-11 above), each fixed in its own change before
this design, because its lock and consent rules depend on them.

- **P1. A reused lock entry is still followed.** The resolver reads the
  package's manifest (from its checkout, fetching the locked commit if
  needed) and resolves its dependencies, so a re-resolve locks what a
  resolve without a lock does.
- **P2. `--locked` checks the whole graph.** `validate_lockfile` checks every
  package reachable from the root, through every kind of edge, against its
  declarations. A missing one is "lockfile out of date".
- **P3. One name, one package.** Every later declaration of a resolved name
  must name the same repository (normalised, below) or path, and its
  constraint or pin must accept the commit already chosen; otherwise
  resolution fails naming both declarers. The resolver stays greedy, so this
  can reject a graph another choice would satisfy; the error says to
  constrain the name in the root. It holds across edge kinds, so a tool and
  the package whose `.td` files it reads cannot drift apart (7 above).
- **P4. Path dependencies belong to their declarer.** A path is resolved from
  the declarer's directory, as the walk already does. In a fetched package
  it must stay inside the checkout (no `..` out of it, no absolute path),
  and the package it names is built.

**URL normalisation** (P3, section 9): strip the scheme (`https`, `http`,
`ssh`, `git`, `file`) and any user, turn `git@host:path` into `host/path`,
lower-case the host, strip a trailing `/` and `.git`. `trusted_sources`
moves to the same function.

Addressing one package inside a multi-package git repository is **not**
decided here (Open questions). With P4 a git package can use its own
sub-packages by path, which is enough for an LLVM port whose root package
depends on `support/` and `tablegen/` by path, but not for a consumer that
wants only `Support`.

### 1. Host tools are `[build-dependencies]`

```toml
[build-dependencies]
mkinc = { path = "../mkinc" }
```

- An entry has `[dependencies]` syntax and must resolve to a
  `type = "binary"` package; anything else is an error naming the entry.
- It gives **one executable to the steps of the declaring package**, and
  nothing else: no include directories, BMIs, objects or features. The
  duplicate `main` of 3 above cannot happen.
- It is built for the **host** (section 5) with its **host closure**: its
  `[dependencies]`, its own `[build-dependencies]` and their steps
  (`llvm-tblgen` running `llvm-min-tblgen`, 6 above).
- **No `shared-lib` package in a host closure.** Tools link statically and
  start without an rpath or a DLL beside them; cmod handles neither today.
- **Cycles over both kinds of edge are errors** naming the cycle (LLVM has
  the same constraint, hence `llvm-min-tblgen`). There is no
  `[target.*.build-dependencies]` (Open questions).

### 2. A generator step is a `[[generate]]` entry with `tool`

```toml
[[generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["ops.def"]
outputs = ["calc/ops.inc"]
```

LLVM's IR enums, from an `llvm/` package root:

```toml
[[generate]]
tool = "llvm-tblgen"
args = ["-gen-intrinsic-enums", "-I", "{root}/include/llvm/IR", "-I", "{root}/include",
        "{input}", "-o", "{output}", "-d", "{depfile}"]
inputs = ["include/llvm/IR/Intrinsics.td"]
outputs = ["llvm/IR/IntrinsicEnums.inc"]
depfile = true
```

- An entry has either `template` (ADR 0003) or `tool`. One table keeps one
  output namespace, and an older cmod rejects `tool` (2 above); a new
  top-level table would be silently ignored.
- `tool` is a key of the same manifest's `[build-dependencies]`. `args` is
  the argument vector: **there is no shell**, on any platform.
- **Placeholders** expand to absolute paths. `{inputs}` and `{outputs}` must
  be a whole argument; `{{` and `}}` are braces; any other `{name}` is a
  load error.

  | Placeholder | Expands to |
  |---|---|
  | `{input}`, `{inputs}` | the only declared input (an error if there are more), or each as its own argument |
  | `{output}`, `{outputs}` | the same for outputs, at their staging paths (section 4) |
  | `{depfile}` | where the tool writes its depfile; only with `depfile = true` |
  | `{root}` | the package root |
  | `{dep:<name>}` | the root of `<name>`, a `[dependencies]` or `[build-dependencies]` key of the declaring package |
  | `{gen}` | the staging output directory |

  `{dep:<name>}` lets a step read another package's files, such as
  `llvm/CodeGen/ValueTypes.td` (8 above) once LLVM is split, or a tool's
  data files (`{dep:<tool>}`).
- `inputs`: relative to the package root or starting with `{dep:<name>}/`,
  no globs, each existing and outside any `build/`. May be empty.
- `outputs`: relative to the generated include directory, under the rules
  of template outputs. `depfile`: default `false`.

### 3. Inputs and outputs

- **Declared inputs** are hashed into the step's record (section 7). With
  `depfile = true` the tool must write a Make-format depfile, or the step
  fails; ADR 0004's parser reads it, and the files it names are inputs too.
- **Undeclared inputs are not detected**: cmod cannot see reads without a
  sandbox. The empty working directory makes a relative path to one fail
  rather than work by accident, and `--force` reruns every step.
- **Outputs.** cmod creates each declared output's parent directory in
  staging before the run (tblgen does not). Each must exist afterwards.
  Any other file left in staging, except the depfile and anything under
  `tmp/`, is an **undeclared output** and fails the build: a consumer that
  included it would fail in a clean tree.
- **Failure.** A non-zero exit fails the build with the step's stderr, tool
  and arguments. Nothing from that run is installed.

### 4. When steps run, and where outputs go

- Per package, in the build's existing order: its build-dependencies' host
  builds, its templates, its tool steps, then scanning. Steps run where
  templates do (`build.rs:441`, `:837`, `:1035`), so every kind of package
  gets them. A package's steps are independent (no input under `build/`)
  and run in parallel within `-j`.
- **Staging.** A step runs in an empty `build/<profile>/gen/.steps/<n>/`
  with a `tmp/` inside. Each output is then compared with the installed one
  under `build/<profile>/gen/include/` and moved into place only if it
  differs, through `generate_headers`' link-refusing write path, so an
  unchanged output keeps its mtime, which LLVM gets from `--write-if-changed`. A move that fails (on
  Windows, a file held open) fails the build naming the file, and the
  record is not updated, so the next build retries. Outputs never go into
  the source tree; they are exported like template outputs.

### 5. Host builds

- **Host triple:** the host compiler's default, not `default_target`
  (Context): Clang's `-print-target-triple` without `--target`, GCC's
  `-dumpmachine`, MSVC's `Host<arch>\<arch>` directory of `cl.exe`.
  `HOST_TARGET` overrides it. The `cfg(...)` context (ADR 0003) is that
  triple, `release`, the root compiler family and the package's own
  features.
- **Profile: always `release`.** LLVM builds native tools in Release, and
  has `LLVM_OPTIMIZED_TABLEGEN` because a debug TableGen is slow. Debug and
  release builds then share one tool build.
- **Compiler:** the root's family (ADR 0002). `HOST_CXX`, when set, is the
  driver. Otherwise Clang uses the target driver with
  `--target=<host triple>`, and GCC uses `CXX` in a native build only; a
  GCC cross build with tools and no `HOST_CXX` fails up front naming it.
  **MSVC cross builds with tools are an error here**: a cross vcvars
  environment's `LIB` and `INCLUDE` are the target's, so a host `cl.exe` is
  not enough (Open questions). Native MSVC uses the environment as it is.
- **Settings** are a dependency's today (Context), with no `sysroot`,
  `target`, `--target`, `--features` or PIC from anywhere else.
  `FeaturePlan` keys packages by (name, host or target), as Cargo's
  resolver v2 keeps host and target features apart.
- **Directory**, keyed by triple and compiler family, so two roots building
  one local package with different compilers do not thrash it:
  `<package root>/build/host/<triple>-<compiler>/` for a local package, and
  `<root>/build/host/<triple>-<compiler>/<name>-<commit, 12 hex>/` for a
  fetched one, **outside its checkout**: a committed `build/` is never read.
  That is about 30 characters deeper than `build/deps/<name>/build/debug/`,
  and objects keep the flat names of #178 (Windows `MAX_PATH`).
- **A package used both ways is built twice**, from one locked commit (P3).
  An LLVM port compiles `Support` for `llvm-tblgen` and again for the
  target, as LLVM's cross builds do.
- **The tool** is `<host directory>/<package name>` (`.exe` on Windows). Its
  hash is recorded when it is linked and checked before each run; a
  mismatch relinks it instead of running what is there.

### 6. Resolution and the lockfile

- The resolver locks `[dependencies]`, `[target.*.dependencies]` and
  `[build-dependencies]`, transitively, under P1-P4 and TOFU.
- **`LockedPackage` gains `build_deps`**, the names of the package's
  build-dependencies, with `skip_serializing_if = "Vec::is_empty"`.
  `integrity_hash` hashes it only when non-empty; it hashes field by field
  (`lockfile.rs:155-194`), so a lock without build-dependencies is
  byte-identical, integrity included.
- Readers of the lock alone get the build edges: the walk's fallback
  without a manifest (a package reached only through `build_deps` is never
  built for the target, 3 above), `cmod sbom` (`sbom.rs:114`, CycloneDX
  `scope: excluded`), `deps --tree`, `audit`, `vendor` and consent (section
  9: packages with `build_deps` and the host closures of what they name).
- A manifest that already declares build-dependencies gains entries on its
  next resolve; until then `--locked` fails (P2), since the lock does not
  pin the tool.

### 7. Incremental builds and caching

- **The record.** ADR 0003's `.cmod-generate.json` gains, per step: the
  tool's hash; the arguments, with package roots and the build directory as
  markers so a moved checkout keeps its record; the environment of section
  8; the hashes of declared inputs, and the path, hash and mtime of depfile
  inputs; each output's hash.
- **A step reruns when** an output is missing or edited, the tool's hash,
  the arguments or the environment changed, an input changed (mtime, then
  hash, as in ADR 0004), the step is new, or `--force` is given. `touch`
  alone, or a tool relinked to the same bytes, reruns nothing. Consumers
  need nothing new: a changed output is a changed header (ADR 0004).
- **Step outputs never enter the artifact caches**: a shared entry would
  carry one machine's tool output into another's build. This is for
  correctness, and does not keep a tool away from the cache (section 9).
  Host compiles use the cache under keys with the host triple and
  `release`. The key format does not change.

### 8. Environment

A step runs `<tool> <args...>` in its staging directory, stdin from the
null device, output captured (shown on failure and at `--verbose`), with no
time limit, and an environment cleared to:

- `PATH`, inherited, because a tool may run others;
- on Windows, `SystemRoot`, `windir`, `PATHEXT` and `COMSPEC`, without which
  process creation and DLL loading fail (not `USERPROFILE` or `HOME`);
- `TMPDIR`, `TMP` and `TEMP`, pointing at staging's `tmp/`;
- `LC_ALL=C`, `SOURCE_DATE_EPOCH=0`, and `CMOD_HOST`, `CMOD_TARGET` (the
  triple the outputs are for), `CMOD_PROFILE`, `CMOD_COMPILER`,
  `CMOD_PACKAGE`.

All but `PATH` are part of the record, so a cross build reruns steps a
native build ran. Steps must not use the network, and **cmod does not
enforce that**. The cleared environment serves determinism: a secret in a
variable is removed, one in a file is not (section 9).

### 9. Security

A step runs code from its declarer, the tool's package and the tool's host
closure. For the user's own packages that is like a hook; for a fetched
package it is a third party's program on the user's machine.

**Consent is a review record, not a boundary.** 5 above shows any git
dependency running a program today through flags, with no entry anywhere,
and this ADR leaves that path open. Closing it needs a policy on fetched
packages' flags, and a deny-list is never complete (`-B`, `-fplugin=`,
`-fpass-plugin=`, `-Xclang -load`, `-fuse-ld=`, `--ld-path=`, `-specs=`,
`-Wl,-plugin`, `--config`, response files); that is a separate decision
(Open questions). The rule below makes the supported path visible and
opt-in. It does not stop a hostile dependency.

- **Locality is decided by origin.** Local packages are the root, workspace
  members, and path dependencies reached only through local packages.
  Anything reached through a git or vendored package is fetched, whatever
  its declaration, so a git package cannot avoid consent by moving its step
  or tool into a path sub-package.
- **A fetched package that declares a step, provides a tool, or is in a
  tool's host closure needs consent:**

  ```toml
  [security]
  build_tools = ["github.com/cmod-ecosystem/llvm-project"]
  ```

  Entries are normalised repository URLs (Prerequisites), matched
  **exactly against the URL of the package actually resolved**, never its
  name. A path sub-package is covered by its repository's entry. No
  patterns: `github.com/*` would consent to a whole host. `build_tools` is
  independent of `trusted_sources`, which says where packages may come
  from, not which may run code.
- **Without consent** the build fails before any host tool is built or step
  runs, listing per package its URL and locked commit, its steps (tool and
  arguments), the tool's whole host closure, and the line to add. Only the
  root's `[security]` counts; `--untrusted` does not bypass it.
  `cmod audit` prints the same list, with whether each is listed.
- **Changes need new consent.** Consent names a repository; the lock pins a
  commit. The `build_tools` line is consent for the first lock and for a
  newly listed URL. After that, a `cmod resolve` or `cmod update` that
  changes the commit of a locked package that runs at build time, or adds a
  package to a locked tool's closure, fails unless `--allow-build-tools` is
  given, and lists the changes.
- **Every command that runs a step checks consent** (`build`, `test`, `run`,
  `compile-commands`). The LSP server never runs a step. **A dry run runs
  nothing**, as it runs no hook today (build.rs:50).
- **There is no sandbox.** A consented tool can read and write anything the
  user can, and use the network: other checkouts under `build/deps/`
  (`ensure_dep_on_disk`, common.rs:783-812, checks HEAD only, so an edit
  stays), other host tools, the local artifact cache
  (which other projects read and `cmod cache push` uploads), the trust
  database, and secrets in files: `~/.ssh`, `~/.git-credentials`, and on CI
  the token `actions/checkout` leaves in `.git/config` unless
  `persist-credentials: false`. A CI job that runs a consented fetched tool
  runs it with the job's credentials. The plugin sandbox is not reused: it
  would advertise protection it does not give (Context).

### 10. Commands, workspaces, distributed builds

- **`--dry-run`** reports host builds' units, marked `host`, and each step
  with its reason (`outputs missing`, `tool changed`, `input changed:
  <path>`, ...). **`cmod plan`** gains a `generate` array, omitted when
  empty. **`cmod explain`** reaches steps through included headers.
- **`cmod compile-commands`** runs a tool step only when the tool is built,
  up to date and consented, and never builds one; otherwise it warns and
  names `cmod build`. Host builds of local packages add entries with
  `--target=<host>`.
- **`cmod emit-cmake`** writes `add_executable` for every build-dependency
  package, top or not (today a non-top binary becomes a static library,
  `emit_cmake.rs:312-317`), and LLVM's `LLVM_TABLEGEN` pattern for each
  tool: a `MKINC_EXECUTABLE` cache variable. When it is set, steps run it;
  when it is empty and `CMAKE_CROSSCOMPILING` is true, configuring fails
  with a `FATAL_ERROR` naming it; otherwise steps run
  `$<TARGET_FILE:mkinc>` and depend on `mkinc`. Each step is an
  `add_custom_command(OUTPUT ... DEPENDS <inputs> VERBATIM)`, with `DEPFILE`
  for `depfile = true` (the 3.28 minimum sets CMP0116 to `NEW`; generators
  without `DEPFILE` track declared inputs only). The tree builds tools in
  its own build type; outputs do not depend on it.
- **Workspaces.** Members are local; one may be a build-dependency by path.
  **Distributed builds** run steps and host compiles locally: a worker need
  not be the host's architecture.

## Alternatives considered

- **Commit the generated files** on a port's `cmod-support` branch, or have
  `cmod publish` generate and ship them. Consumers then run nothing, the
  safest option, and nothing here stops a port from doing it. As the
  mechanism it is rejected: outputs depend on configuration fixed at commit
  time (LLVM generates per enabled target, so the port would freeze
  `LLVM_TARGETS_TO_BUILD`), regeneration is a manual step that drifts from
  the `.td` files, and SerenityOS edits its IPC definitions in the tree that
  consumes them.
- **Tool steps for local packages only.** No consent question, but it fails
  once the LLVM port is a git dependency, which is how ports are used. It is
  a valid first implementation step: Acceptance 1-5 need no fetched
  tool.
- **Tools from `PATH`.** 7 above shows a tool that rejects its inputs (Open
  question 7).
- **Sandboxed only.** There is no unprivileged, cross-platform mechanism
  (Open question 5); a feature that works on some Linux hosts only would
  split the ports.

## Consequences

- **Dependencies run programs at build time, by design.** The opt-in names
  each repository in the root manifest and is renewed when a build-time
  package changes. It records intent for review; it is not containment,
  and the flag path of 5 above stays open.
- **The resolver changes first.** P3 turns graphs that resolve today, with
  a declaration silently ignored, into errors; P1 and P2 make `--locked`
  fail on locks that already miss transitive packages.
- **Locks** gain `build_deps` only where build-dependencies exist. An older
  cmod rejects a tool step at load time (2 above); it ignores `build_deps`,
  and builds a build-only package for the target, as today.
- **Undeclared inputs give stale outputs**, CMake's failure mode without
  `DEPFILE`, limited by the empty directory, depfiles and `--force`.
- **Not supported here:** Open questions 9-11. LLVM works end to end only
  as one repository whose root package uses its sub-packages by path.
- **Docs.** `docs/guide/configuration.md` and `rfc_unified_cmod_schema.md`
  (with its `llvm-tblgen` example) are updated with the implementation.

## Open questions

1. **Generated translation units** (`protoc`): an output flag that adds the
   file to the sources. TableGen and SerenityOS's IPC headers do not need it.
2. **Conditional steps.** LLVM passes `--long-string-literals=0` for MSVC
   (TableGen.cmake:71-73): `[target.'cfg(...)'.generate]` or cfg-selected
   `args`, when a port needs it.
3. **Sharing host and target instances** when the two contexts coincide.
4. **Caching step outputs** under the tool's commit and host build key, so a
   hit skips building the tool. It needs a cache-poisoning story.
5. **OS confinement.** Linux namespaces plus Landlock are unreliable where
   unprivileged user namespaces are restricted (Ubuntu 24.04 by default);
   macOS `sandbox-exec` is deprecated; Windows has nothing cmod can drive
   unprivileged.
6. **Chained steps**, one step's output another's input.
7. **Tools from `PATH`** (`bison`, `python`), with a version check.
8. **Flags of fetched packages.** Putting `-B`, plugin and linker-selection
   flags of fetched packages behind `build_tools` would make consent a
   gate. It needs an allow-list of flags, and touches every port's
   `extra_flags`.
9. **Packages inside multi-package git repositories**: a subdirectory key
   next to `git`, or git workspaces, so a consumer can depend on `Support`
   alone.
10. **MSVC cross builds with tools**: a host environment (`HOST_LIB` and
    `HOST_INCLUDE`, or `vcvarsall` for the host).
11. **Shared libraries in a tool's closure**: an rpath, or DLLs copied next
    to the tool.

## Acceptance for the implementation

Once this is accepted, the implementation is done when the following pass
in CI. P1-P4 come with their own tests.

1. **Native build.** `calc`, with the step of section 2 and
   `[build-dependencies] mkinc`, prints `add=0 sub=1 mul=2` on Linux x86-64
   (LLVM 17), macOS arm64, GCC 14 and MSVC (`mkinc.exe`, no shell).
   `cmod.lock` lists `mkinc`, `calc`'s entry has `build_deps = ["mkinc"]`,
   the tool is under `mkinc/build/host/<triple>-<compiler>/`, and
   `mkinc/build/debug/` does not exist.
2. **Cross build.** The consumer is a `static-lib` whose only source
   includes the table and no system header. Architectures are checked, not
   "it ran" (Rosetta 2). Linux x86-64 with `--target
   aarch64-unknown-linux-gnu`: `file` reports an x86-64 tool and an AArch64
   object. macOS arm64 with `--target x86_64-apple-darwin`: `lipo -archs`
   reports `arm64` and `x86_64`. `HOST_TARGET` overrides the host triple.
3. **Incremental.** A second build compiles nothing. Editing `ops.def`
   reruns the step and recompiles only `main.cpp`; `touch ops.def` reruns
   nothing. A `mkinc` change that writes the same table rebuilds it, reruns
   the step and recompiles nothing. A tool replaced after linking is
   relinked before it runs. `--force` reruns the step. A `depfile = true`
   step reruns when a file listed only in its depfile changes, including
   one under `{dep:<name>}`.
4. **Dry run.** On a clean tree it reports `mkinc`'s host build and the step
   (`outputs missing`), and builds and writes nothing.
5. **Errors**, each naming the step or package: an undeclared output (one
   under `tmp/` is not); a missing output; a non-zero exit (stderr shown,
   previous output kept); a missing depfile; an unknown placeholder; a
   `tool` not in `[build-dependencies]`; a non-binary build-dependency; a
   `shared-lib` in a tool's closure; a package that needs itself as a tool;
   a GCC cross build without `HOST_CXX` and an MSVC cross build with tools
   (unit tests); a normal dependency on a package whose constraint does not
   accept the version a build-dependency on it already chose (P3).
6. **Consent.** `app` -> `calc` -> `mkinc` (build-dependency), as local git
   repositories. Without `build_tools` lines the build fails before building
   `mkinc`, naming URLs, commits and the lines to add; with them the first
   resolve and build succeed; as path dependencies none is needed. A tool
   in its own path sub-package needs its repository's line; a line for
   another URL does not cover a package of the same name. After a new
   `mkinc` commit, `cmod update` fails without `--allow-build-tools`.
   `cmod audit` lists `mkinc`'s host closure, and `compile-commands` runs no
   unlisted step.
7. **Locks.** `cmod resolve` writes a byte-identical `cmod.lock`, integrity
   included, before and after the change for every manifest under
   `examples/` and in the e2e fixtures. For `app` -> `calc` (git) ->
   `mkinc` (git, build-dependency), a resolve without a lock and a
   re-resolve write the same file, with `mkinc` in it; without `mkinc`'s
   entry, `--locked` fails with "lockfile out of date".
8. **emit-cmake.** The native export of `calc` builds with CMake 3.28+ and
   Ninja and prints the same output. With a cross toolchain file it fails
   with the `MKINC_EXECUTABLE` message; with `MKINC_EXECUTABLE` set to a
   host `mkinc` it builds.

## Implementation notes

The implementation landed in stages: the prerequisites P1-P4 in #185;
[build-dependencies], tool steps and `build_deps` in #187; host builds and
local steps in #189; consent in #190; cross builds, the CMake export and
`compile-commands` host entries in #191. Follow-ups: #193, #196, #197 and
#198. It differs from the text above in these places.

1. **Acceptance 1.** A lock has no entry for its root package, so
   `build_deps = ["mkinc"]` cannot appear on `calc`'s entry when `calc` is
   the root. The CI smoke test checks that `cmod.lock` lists `mkinc` and
   that `cmod deps --tree` shows it as a build edge (`(build)`); a package's
   `build_deps` in the lock is tested where that package is not the root.
2. **`cmod plan`** prints an object (`nodes`, `generate`) only when the
   root has tool steps, and the bare array of nodes otherwise, so its
   output is unchanged for every package without them.
3. **Dry runs and `cmod explain`** run nothing, as section 9 says, but
   without consent they fail with the build's consent error rather than
   reporting and exiting 0. `compile-commands` warns and skips the step.
4. **`cmod emit-cmake`** writes `add_executable` for the
   build-dependencies some step runs, not for every build-dependency
   package. Libraries only tools link are left out of `all`, so a cross
   build never compiles them for the target.
5. **Load-time refusals beyond section 2:** `{dep:<name>}` may not name a
   dependency declared only in a `[target.*]` block (steps are not
   conditional); an `optional` build-dependency is refused; `depfile =
   true` requires an argument with `{depfile}`; and the staging
   directory's own names (`tmp/`, `.cmod-depfile.d`) may not be outputs.
6. **Host triple.** Without `HOST_TARGET`, a Clang driver whose default
   triple is not the machine cmod runs on is refused, as GCC's is: it
   would build the tools for another machine. `HOST_SCAN_DEPS` names the
   scanner of a Clang `HOST_CXX`. `CMOD_HOST` and `CMOD_TARGET` are the
   normalised triples, so a native build sees them equal.
7. **Consent covers the locked commit.** A listed fetched package runs
   only when its checkout's origin is the locked repository and its HEAD
   (or its vendored copy) is the locked commit; `compile-commands`,
   `test` and `explain` read dependencies only at their locked commits; a
   refused `resolve` or `update` puts cmod's own checkouts back at the
   locked commits. Path parts ending in a dot or a space are refused in a
   fetched package's path dependencies (Windows drops them outside
   verbatim paths).
8. **Steps.** A step's record is keyed by its outputs, so reordering
   `[[generate]]` entries reruns nothing; staging directories are
   numbered from 1, like the step labels; outputs are installed by
   writing the staged bytes through the link-refusing write path rather
   than by moving the file; a recorded mtime is trusted only when it is
   older than the record, so a file written twice in one millisecond is
   compared by content; and a dry run also reports `output edited`.
9. **Readers of the graph.** `cmod deps --tree`, the flat `deps` list,
   `--why`, `--conflicts`, `cmod graph` (all formats), `cmod sbom` and
   `cmod audit` mark build edges; a workspace member's tools count as
   build-only.

## Amendment 1: conditional `[[generate]]` entries

- Date: 2026-12-13
- Issue: #237

### Context

A step's arguments are the same in every build. Implementation note 5
says so: "steps are not conditional". LLVM's CMake build passes
`--long-string-literals=0` to `llvm-tblgen` when the compiler is MSVC
(`cmake/modules/TableGen.cmake`), because MSVC limits a string literal to
65,535 bytes. With that flag the string tables are written as arrays of
characters. Four AArch64 outputs change: AsmWriter, AsmWriter1, InstrInfo
and RegisterInfo.

A manifest cannot say this today:

- No `[target.*]` block holds `[[generate]]` entries, and no placeholder
  expands differently by compiler.
- `compiler` cannot select dependencies (ADR 0003, section 1), so a package
  cannot pick a generator package by compiler either.

The cmod-ecosystem/llvm-tblgen port works around it with two sourceless
packages:

- `StringTables` writes the four outputs without the flag.
- `StringTablesMSVC` writes them with the flag.

The AArch64 libraries choose between them with
`cfg(all(windows, target_env = "msvc"))`, using the target as a stand-in
for the compiler. That matches CMake when Windows means `cl`. It does not
match a Clang (GNU driver) build for `*-windows-msvc`, where CMake's `MSVC`
is false.

A `[[target.'cfg(...)'.generate]]` table is silently ignored by every cmod
up to v0.1.0-alpha.17. `TargetSpec` keeps no unknown keys: `cmod check`
passes, and nothing is generated.

### Decision

#### 1. `[target.'cfg(...)']` grows `generate`

```toml
[[generate]]
tool = "llvm-tblgen"
args = ["-gen-asm-matcher", "{input}", "-o", "{output}"]
inputs = ["lib/Target/AArch64/AArch64.td"]
outputs = ["AArch64GenAsmMatcher.inc"]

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

- A block's entries have the same two forms and keys as `[[generate]]`
  entries: `template` (ADR 0003) or `tool`. Every load-time rule applies to
  them: paths, placeholders, the tool being a `[build-dependencies]` key,
  `depfile`, and `{dep:<name>}` naming a dependency that no `[target.*]`
  block alone declares.
- **Blocks only add.** A build's entries are `[[generate]]`'s, then the
  entries of each matching block, with blocks in the order of their key
  strings, as `[target.*.build]` blocks are applied (ADR 0003, section 2).
  A block cannot remove or replace a base entry. To vary an output, write it
  in two blocks with exclusive conditions, as above.
- **The context** is the one the package's `[target.*.build]` blocks are
  evaluated in (ADR 0003, section 2): the root build's triple, profile and
  compiler, and the package's own features. A package built for the host
  as a tool, or in a tool's closure, is evaluated in the host build's
  context. So any predicate can select an entry, `compiler` and `profile`
  included. Outputs go to the profile's own generated include directory.

#### 2. Outputs stay unique

- **At load:** no two entries of `[[generate]]` write one output (ignoring
  case, as today), and no block writes an output that `[[generate]]` or the
  same block already writes. Base entries are in every build, so these
  collisions are always errors.
- **At build:** two matching blocks that write one output are an error
  naming the output and both blocks, as two matching `[target.*.configure]`
  blocks that set one variable are. Two blocks may write the same output
  when their conditions exclude each other. cmod cannot decide that from
  the predicates, so it is checked on the build's own list.

#### 3. What reads the entries of every block, and what reads only the matching ones

**Every block's entries, whether its condition matches or not:**

- **Generated include directory.** A package has one when `[[generate]]`
  or any block has an entry. Its consumers' include paths then do not
  depend on the context. A package with no sources whose entries are all in
  blocks is a header-only library, as it would be with base entries.
- **Consent and audit** (section 9). A fetched package with a tool step in
  any block needs consent, and `cmod audit` lists every block's steps. A
  package must not be able to avoid consent by moving a step under a
  condition the reviewer's machine does not match.
- **`cmod tidy`.** A header that any block generates counts as provided by
  its package.
- **The host build check of a cross build** (section 5 and Open question
  10). It is made when the build has a tool step in any block. A cross
  build may therefore need `HOST_CXX` for a step that would not run. The
  check is made once for the whole build, before any package's context is
  known.

**Only the entries of the matching blocks:**

- **What runs.** Templates are rendered and steps run as in sections 4 and
  7. Only the tools of the matching steps are built for the host.
- **Outputs that are no longer generated are removed.** An output that a
  matching block wrote in an earlier build, and that no entry writes now,
  is removed as a deleted entry's output is.
- **`cmod plan`** lists the matching steps.
- **`cmod emit-cmake`** writes the entries of its context: the host's debug
  build, as it writes `[target.*.build]` blocks. It warns when a block has
  entries, because CMake gets no conditions for them.
- **Labels and staging.** Messages name a block's step
  `[target.'<key>'.generate] step <n> (`<first output>`)`, with `<n>`
  counted from 1 within the block. Staging directories are numbered by
  place in the build's list. Records stay keyed by outputs (Implementation
  note 8). If another block's step writes the output, the step's arguments
  or tool differ, and it runs again.

#### 4. Unknown keys in a `[target.*]` table are an error

A `[target.'<key>']` table may hold:

- `dependencies`;
- `build` (ADR 0003);
- `configure` (ADR 0003);
- `generate`.

Any other key is a load error naming the table and the key. A misspelt
`[target.'cfg(unix)'.dependecies]` was silently ignored before this, like
`generate` is by older cmods.

### Consequences

- **The llvm-tblgen port** drops `StringTables` and `StringTablesMSVC`. The
  four steps go back into `CommonTableGen` as two blocks,
  `cfg(not(compiler = "msvc"))` and `cfg(compiler = "msvc")`, and the
  AArch64 libraries lose their `target_env` dependency blocks. The flag
  then follows the compiler, as in CMake.
- **The port needs the cmod that implements this.** An older cmod ignores
  the blocks and does not write the four tables, so the first compile that
  includes one fails. The port's README states the minimum version, and
  the port moves only after that cmod is released.
- **Manifests that were silently wrong now fail to load.** A table with a
  misspelt key under `[target.*]`, or one cmod never read, is now an error
  that names it.
