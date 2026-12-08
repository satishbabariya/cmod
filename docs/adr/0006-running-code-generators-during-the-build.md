# ADR 0006: Running code generators during the build

- Status: Proposed
- Date: 2026-12-08
- Issue: #22 (Tier 3)

## Context

ADR 0003 gave cmod templates that it renders itself. It left out "running a
program to produce a file", because that needs host-tool build-dependencies
and a sandbox story. Porting LLVM past `Support` needs exactly that. Most of
LLVM includes `.inc` files that `llvm-tblgen` writes from `.td` files, and
`llvm-tblgen` is built from `Support` and `TableGen` in the same tree.
SerenityOS works the same way: its IPC and protocol generators are built as
host tools (its "Lagom" build), and the headers they write are included by
the system.

What LLVM 19.1.7 does (`cd708029e0b2869e80abe31ddb175f7c35361f90`, paths
under `llvm/`):

- `include/llvm/IR/CMakeLists.txt:1-6` declares one step per output, such as
  `tablegen(LLVM IntrinsicEnums.inc -gen-intrinsic-enums)` on
  `Intrinsics.td`.
- `cmake/modules/TableGen.cmake:24-37`: under Ninja the step passes
  `-d <out>.d`, and CMake reads that depfile (`DEPFILE`) instead of globbing
  every `.td` file. Lines 74-81 add `--write-if-changed`, except for
  Visual Studio.
- `CMakeLists.txt:867-869` turns `LLVM_USE_HOST_TOOLS` on when
  cross-compiling. `cmake/modules/CrossCompile.cmake:122-140` then builds
  the tool in a second, `NATIVE`, build tree, with `CONFIGURATION Release`.

### What exists today

On main at 2a411d7:

- **`[build-dependencies]` is parsed and never read.** The field is
  `Manifest::build_dependencies` (`crates/cmod-core/src/manifest.rs:24-25`);
  its other mentions are struct literals in tests. The resolver locks
  `all_dependencies()` (`resolver.rs:128`), which is `[dependencies]` plus
  `[target.*.dependencies]` (manifest.rs:1391-1399), and `--locked` checks
  the same set (`resolver.rs:517`). So a build-dependency is never locked,
  fetched or built (section 1 below). The docs say otherwise:
  `docs/guide/configuration.md:103-110` ("Dependencies needed at build time
  (e.g., code generators)") and the schema RFC's example,
  `github.com/llvm/llvm-tblgen = "17.0"` (`rfc_unified_cmod_schema.md:37-38`).
  All eleven cmod-ecosystem ports have an empty `[build-dependencies]` table
  on `cmod-support`, and none has `[[generate]]` (checked through the GitHub
  API).
- **A binary package can only be an ordinary dependency.** It is built for
  the build's triple: `build.rs:647` for path dependencies, `:819` for git
  ones. Then `linkable_artifacts` (`commands/common.rs:734-740`) links its
  `.a`, or else every `.o`, into the consumer, giving a duplicate `main`
  (section 3).
- **One triple per build, one directory per profile.** `build_triple` is
  `--target`, then `[toolchain] target`, then the host's
  (`build.rs:2106-2114`); the host triple exists only as that fallback,
  `default_target` (`build.rs:2116-2130`). Every package builds into
  `build/<profile>` (`crates/cmod-core/src/config.rs:79-85`), whatever the
  triple. Cache keys carry the target (`crates/cmod-cache/src/key.rs:106-107`);
  the build state and the binaries do not. Section 3 shows one
  `mkinc/build/debug/mkinc` that is arm64, then x86-64.
- **`CXX` names the target compiler.** All three backends take their driver
  from `CXX` (`crates/cmod-build/src/compiler.rs:427-429`, `:870-872`,
  `:1261-1263`). Clang gets `--target=`. GCC ignores the triple and
  cross-compiles through a prefixed `CXX` (compiler.rs:855-856).
- **Hooks are the root's.** `[hooks]` (manifest.rs:740-759) is read from the
  root manifest only (`build.rs:170-180`, `:205-215`). `run_hook` runs
  `sh -c` in the root (`build.rs:2196-2243`). `--dry-run` turns hooks off
  (`build.rs:50`). A dependency's hooks never run (section 4).
- **Plugins are the root's, and their sandbox is a declaration, not an
  isolation boundary.** Plugins come from the root's `.cmod/plugins` and
  `[plugins]` (`commands/plugin.rs:281-305`). `run_plugin` enforces
  `check_execute` (plugin.rs:165) and a timeout (plugin.rs:229-262).
  `check_read`, `check_write` and `check_network`
  (`plugin_sandbox.rs:192-270`) have no callers outside that file's tests,
  and nothing reads `max_memory_mb` or `max_files`. Without a loadable
  `plugin.toml` a plugin runs with no checks (plugin.rs:101, 179-185). The
  child inherits cmod's environment and runs in the root (plugin.rs:200-207).
- **`[[generate]]` (ADR 0003).** `GenerateEntry` is `template` + `output`
  with `deny_unknown_fields` (manifest.rs:180-191). Headers are rendered
  before scanning, at `build.rs:441` (root, path dependencies), `:837` (git
  dependencies), `:1035` (workspace members) and `compile_commands.rs:80`.
  Only changed headers are written, atomically, with a record in
  `build/<profile>/gen/.cmod-generate.json`
  (`crates/cmod-build/src/generate.rs:13-19`), never through a link in a
  fetched package (generate.rs:21-27). The generated include directory is
  exported (common.rs:1178-1181). With ADR 0004, a changed generated header
  rebuilds exactly the units that include it.
- **Trust.** TOFU compares a dependency's origin URL with the trust
  database (`resolver.rs:276-303`) and records the first commit it saw
  (`resolver.rs:396-405`). Later resolves check only the origin. It attests
  nothing about the code.
- **Dependencies can already run programs, through flags.** cmod-security
  does not inspect flags (ADR 0005). In section 5, a git dependency's
  `extra_flags` (`-fno-integrated-as -B<dir>`) make clang run a script
  committed in that dependency: its checkout is always at
  `build/deps/<name>` (`dep_repo_dir`, `resolver.rs:541-544`), so the path
  is known in advance. So this ADR does not introduce build-time
  code execution by dependencies. It makes it a feature, which needs a
  policy.

## Fixtures

| Fixture | What | Role |
|---|---|---|
| `mkinc` + `calc` | a 14-line C++ generator; a consumer that `#include`s its output | acceptance; written by the script, no files in the repository |
| LLVM 19.1.7 TableGen | `llvm/` at the commit above, sparse, built by CMake | evidence only |

`mkinc` is what `llvm-tblgen` is from cmod's point of view: a package that
builds one host binary, run on a declared input to write an `.inc` that a
consumer includes. The LLVM slice shows what the small fixture lacks: a real
tool's size (section 6), version skew between tool and input (7), inputs
only the tool knows (8), and outputs rewritten on every run (9). It cannot
be an acceptance fixture. Building `llvm-tblgen` takes 245 compiles and 22
generator runs, and it cannot be a cmod package until `Support` and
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
echo "-- calc-hook as a path dependency of app"
pkg app app static-lib
printf '#define OP(name, n) int name##_id = n;\n#include "calc/ops.inc"\n' > app/src/app.cpp
printf '\n[dependencies]\ncalc = { path = "../calc-hook" }\n' >> app/cmod.toml
sed -i.bak 's/^type = "binary"/type = "static-lib"/' calc-hook/cmod.toml && rm calc-hook/cmod.toml.bak
(cd app && cmod build -j 1 2>&1 | grep -E 'error')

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

The run was on main at 2a411d7, on macOS arm64 with Homebrew clang 23.1.0.
cmod was built from that commit (`cargo build --release`), and Homebrew
LLVM's `bin` was first on `PATH`. Paths are shortened to `./`. The runs
share the user's object cache, so a unit an earlier run compiled shows as
cached, with no `Compiled` line.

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
duplicate symbol '_main' in:
ld: 1 duplicate symbols
clang++: error: linker command failed with exit code 1 (use -v to see invocation)
error: build failed: linking failed
-- mkinc's binary after a host build, then after --target x86_64-apple-darwin
Mach-O 64-bit executable arm64
Mach-O 64-bit executable x86_64
== 4. a pre-build hook: works in the root, not in a dependency
    Building calc (debug)
     Running pre-build hook: (cd ../mkinc && cmod build -q) && mkdir -p include/calc && ../mkinc/build/debug/mkinc ops.def include/calc/ops.inc
      Linked ./calc-hook/build/debug/calc
     Summary 1 modules (1 cached), 0.1s
    Finished ./calc-hook/build/debug/calc
exit=0
add=0 sub=1 mul=2 
-- the table is written into the source tree: ops.inc
-- calc-hook as a path dependency of app
./app/../calc-hook/src/main.cpp:4:10: fatal error: 'calc/ops.inc' file not found
1 error generated.
error: build failed: failed to compile: ./app/../calc-hook/src/main.cpp
== 5. a git dependency's extra_flags can already run a program from its tree
exit=0
-- flagsdep/tools/as ran: yes
```

### Reproduction, part 2: LLVM's TableGen

```sh
#!/bin/sh
# ADR 0006 reproduction, part 2: LLVM 19.1.7's TableGen, built by CMake.
# macOS only (stat -f, the SDK workaround below). Needs git, cmake, ninja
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

echo "== 9. --write-if-changed keeps the output's mtime"
T=tblgen/bin/llvm-tblgen
for flag in --write-if-changed ""; do
  before=$(stat -f %m IntrinsicEnums.inc); sleep 1
  # shellcheck disable=SC2086
  $T -gen-intrinsic-enums -I $I/llvm/IR -I $I $I/llvm/IR/Intrinsics.td -o IntrinsicEnums.inc $flag
  echo "${flag:-(no flag)}: mtime $( [ "$(stat -f %m IntrinsicEnums.inc)" = "$before" ] && echo kept || echo changed)"
done
```

The same machine, with CMake 4.4.3 and Ninja:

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
== 9. --write-if-changed keeps the output's mtime
--write-if-changed: mtime kept
(no flag): mtime changed
```

### What the output shows

1. **`[build-dependencies]` does nothing.** The lock is empty, `mkinc` is
   never built, and the include fails. The same entry under `[dependencies]`
   is locked (section 3).
2. **`[[generate]]` rejects unknown keys.** That is useful: a manifest using
   this ADR's syntax fails on an older cmod instead of building without its
   headers.
3. **An ordinary dependency is the wrong edge.** `mkinc` is built for the
   target. After `--target x86_64-apple-darwin` the same path holds an
   x86-64 binary. Rosetta 2 would run it and hide the bug; on Linux x86-64
   targeting aarch64 it would not run. Its `main` is also linked into the
   consumer.
4. **Hooks are the only way today, and they do not compose.** The root's
   hook works, by running cmod inside cmod and writing into the source tree.
   When the package is a dependency, its hook does not run and its
   consumer's build fails.
5. **A git dependency can already run a program during the build**,
   through flags cmod passes on unchecked.
6. **`llvm-tblgen` is a project, and its own build runs a generator.** It is
   245 compiles, 147 of them `Support`. Partway through, `llvm-min-tblgen` is
   built and run 22 times to write headers `llvm-tblgen` includes.
7. **The tool must be built from the locked source.** Homebrew's
   `llvm-tblgen` 23 rejects 19.1.7's `Intrinsics.td`. A tool from `PATH`
   would work or fail depending on the machine.
8. **The declared input is not the whole input.** The command line names
   `Intrinsics.td`. The depfile lists the 24 other `.td` files the tool
   read, and not that one.
9. **Some tools rewrite their outputs on every run.** Without
   `--write-if-changed`, the mtime changes when the content does not.

## Decision

In this section, "section N" is a section of this Decision and "N above"
an item of "What the output shows".

### 1. Host tools are `[build-dependencies]`

```toml
[build-dependencies]
mkinc = { path = "../mkinc" }
```

- An entry has `[dependencies]` syntax (version, git, rev, tag, path,
  features). It must resolve to a package with `[build] type = "binary"`.
  Anything else is an error naming the entry.
- It gives **one executable to the steps of the package that declares it**,
  and nothing else. No include directories, BMIs, objects or features reach
  the declaring package or its consumers. Importing one of its modules is
  an unresolved import, as for any package that is not a dependency.
  The duplicate `main` of 3 above cannot happen.
- It is built for the **host** (section 5), with everything it needs: its
  `[dependencies]`, its own `[build-dependencies]`, and its own steps.
  `llvm-tblgen` running `llvm-min-tblgen` (6 above) is a build-dependency
  inside a host build.
- **Cycles are errors.** The package graph over both kinds of edge must be
  acyclic. A package that needs itself as a tool, directly or not, fails
  resolution, and the error names the cycle. LLVM has the same constraint,
  hence `llvm-min-tblgen`.
- There is no `[target.*.build-dependencies]`. Steps are unconditional
  (Open questions).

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

- An entry has either `template` (ADR 0003, unchanged) or `tool`, never
  both. One table keeps everything generated before scanning in one place,
  with one output namespace. An older cmod rejects `tool` (2 above). A new
  top-level table would be silently ignored: `Manifest` does not deny
  unknown keys.
- `tool` is a key of the same manifest's `[build-dependencies]`.
- `args` is the argument vector. **There is no shell.** The tool is run
  directly, the same way on Windows. `run_hook`'s `sh -c` is not reused.
- **Placeholders** in `args` expand to absolute paths. `{inputs}` and
  `{outputs}` must be a whole argument; the others may be part of one
  (`"{root}/include"`). `{{` and `}}` are literal braces. Any other `{name}`
  is a load error.

  | Placeholder | Expands to |
  |---|---|
  | `{input}`, `{inputs}` | the only declared input (an error if there are more), or each as its own argument |
  | `{output}`, `{outputs}` | the same for outputs, at their staging paths (section 4) |
  | `{depfile}` | where the tool writes its depfile; only with `depfile = true` |
  | `{root}` | the package root |
  | `{gen}` | the staging include directory, for tools that take an output directory |

- `inputs`: files relative to the package root, no globs. Each must exist,
  inside the package and outside `build/`. The list may be empty.
- `outputs`: one or more paths relative to the generated include directory,
  under the normalisation and collision rules of template outputs: no two
  entries write one file.
- `depfile`: default `false`.

### 3. Inputs and outputs

- **Declared inputs** are hashed into the step's record (section 7).
- **Depfile inputs.** With `depfile = true`, the tool must write a
  Make-format depfile at `{depfile}`. If it does not, the step fails. ADR
  0004's parser (`depfile.rs`) reads it, and the files it names become
  inputs of the step. Paths inside the package are stored relative to it.
- **Undeclared inputs are not detected.** A step that reads a file it does
  not declare or list in its depfile is not rerun when that file changes.
  cmod cannot see reads without a sandbox. Two things limit the damage. The
  step runs in an empty directory, so a relative path to an undeclared file
  fails rather than working by accident. And `cmod build --force` reruns
  every step.
- **Outputs.** Each declared output must exist after a successful run; each
  missing one is named. Any other file left in the staging directory, except
  the depfile, is an **undeclared output**, and the build fails naming it: a
  consumer that included it would build here and fail in a clean tree.
  Writes outside the staging directory are not detected (section 9).
- **Failure.** A non-zero exit fails the build. cmod prints the step's
  stderr, tool and expanded arguments. Nothing from that run is installed,
  so the previous outputs stay, matching the record.

### 4. When steps run, and where outputs go

- For each package, in the build's existing order:
  1. its build-dependencies' host builds;
  2. its template entries, then its tool steps;
  3. scanning and compiling.

  Steps run where templates run today (`build.rs:441`, `:837`, `:1035`), so
  the root, path and git dependencies, and workspace members all get them.
- A package's steps are independent. An input may not be under `build/`, so
  no step reads another's output (Open questions). They may run in
  parallel, within `-j`.
- **Staging.** A step runs in an empty directory,
  `build/<profile>/gen/.steps/<n>/`, where `{output}`, `{depfile}` and
  `{gen}` point. After a successful run each output is compared with the
  installed file under `build/<profile>/gen/include/` and moved into place
  only if it differs, through `generate_headers`' write path (which refuses
  links in fetched packages). Then staging is removed. An unchanged output
  keeps its mtime whatever the tool did (9 above), and a failed run never
  leaves a half-written header where it can be included.
- Outputs never go into the source tree. They are exported with the
  generated include directory, as template outputs are.

### 5. Host builds

- **Triple:** the host's (`default_target`, build.rs:2116), whatever
  `--target` and `[toolchain] target` say. The host build's `cfg(...)`
  context (ADR 0003) is the host triple, `release`, the root compiler
  family, and the build-dependency's own features. The root's `--features`
  never reach it: host and target instances resolve features separately, as
  in Cargo's resolver v2.
- **Profile: always `release`.** LLVM builds native tools in Release
  (CrossCompile.cmake:134), and has `LLVM_OPTIMIZED_TABLEGEN` because a
  debug TableGen is slow. A fixed profile also lets debug and release
  builds share one tool build. Cargo's default for build scripts is the
  opposite (`opt-level = 0`), but generators like TableGen are not small
  scripts.
- **Compiler:** the root's family (ADR 0002).
  - `HOST_CXX`, when set, is the host driver for every backend.
  - Otherwise Clang uses the target build's driver with
    `--target=<host triple>`.
  - GCC and MSVC use the target's `CXX` only in a native build. In a cross
    build, `CXX` is the cross compiler (Context), and cmod cannot guess the
    native one. A cross build with GCC or MSVC, tools, and no `HOST_CXX`
    fails before building anything, and the error names `HOST_CXX`.
  - No manifest's `[toolchain] sysroot` or `target` applies to a host build.
- **Directory:** `<package root>/build/host/release/`, holding the host
  build's objects, BMIs, build state, `gen/` and binary. It never shares
  `build/<profile>/` with a target build, even when the triples match.
- **A package used both ways is built twice**, once per instance, from the
  same locked commit. An LLVM port compiles `Support` for `llvm-tblgen` and
  again for the target, as LLVM's own cross builds do (Open questions).
- The consumer gets the binary's path, `build/host/release/<package name>`
  (`.exe` on Windows).

### 6. Resolution and the lockfile

- The resolver locks `[dependencies]`, every `[target.*.dependencies]` and
  `[build-dependencies]`, transitively: a dependency's build-dependencies
  are locked because they are built. The TOFU origin check applies to them
  as to any git package.
- **The lockfile format does not change.** A build-dependency is one
  `[[package]]` like any other; a package used both ways has one entry, so
  both instances build one commit. `deps` keeps listing normal dependencies
  only, and no field is added; the integrity hash is unchanged.
- **The build's walk learns the build edges from the manifests**, as it
  learns features (ADR 0003, section 2). Today it treats `deps` as target
  edges when it cannot read a manifest (`commands/common.rs:971-977`), and
  builds for the target every locked package it does not rule out
  (common.rs:983-992). A package reached only through build edges must be
  ruled out of the target build, or it would be built for the target and
  linked, as in 3 above.
- **Existing locks do not change.** A graph without build-dependencies
  resolves to the same lock, byte for byte, including all eleven ports. A
  manifest that already declares build-dependencies gains their entries on
  its next resolve, and until then `--locked` fails with the existing
  "lockfile out of date" error, correctly, since the lock does not pin the
  tool.
- `cmod tidy` counts a build-dependency as used when a step names it.
  `cmod deps --tree` shows them, marked. `cmod audit` covers them. The SBOM
  lists them with CycloneDX `scope: excluded`, because they are run, not
  shipped.

### 7. Incremental builds and caching

- **The record.** ADR 0003's `.cmod-generate.json` gains, per step: the
  tool's identity (the hash of the binary as built); the expanded arguments,
  with the package root and build directory as markers so a moved checkout
  keeps its record; the environment of section 8; each input's hash and
  each depfile input's path, hash and mtime; each output's hash.
- **A step reruns when** an output is missing or edited, the tool's hash
  changed, the arguments or environment changed, a declared or depfile
  input changed (mtime, then hash, as in ADR 0004), the step is new, or
  `--force` is given. `touch` alone reruns nothing. A tool relinked to the same bytes reruns
  nothing, and `link_key` (ADR 0005) already skips that relink. The binary
  hash is never compared across machines, so it does not matter that tool
  builds are not reproducible.
- **Consumers** need nothing new. A changed output is a changed header to
  the units that include it (ADR 0004).
- **Step outputs never enter the local or remote artifact cache.** A
  shareable key would need a machine-independent tool identity, and a shared
  entry would carry one machine's tool output into another's build.
  Host-tool *compiles* are ordinary compiles and do use the cache, under
  keys with the host triple and the release profile. A fresh checkout
  restores `llvm-tblgen`'s objects, relinks, and reruns its steps.
- **The key format does not change.** A package with no steps and no
  build-dependencies keeps every key.

### 8. Environment

A step runs as `<tool> <args...>` in its empty staging directory, with
stdin from the null device, stdout and stderr captured (shown on failure,
and at `--verbose`), and no time limit, like a compile. Its environment is
cleared to:

- `PATH`, inherited, because a tool may run others, and `SystemRoot` on
  Windows;
- `TMPDIR`, `TMP` and `TEMP`, pointing into staging;
- `LC_ALL=C` and `SOURCE_DATE_EPOCH=0`;
- `CMOD_HOST`, `CMOD_TARGET` (the triple the outputs are for),
  `CMOD_PROFILE`, `CMOD_COMPILER` and `CMOD_PACKAGE`.

All of these except `PATH` are part of the record. So a cross build reruns
steps a native build ran, even though both share `build/<profile>/gen/`.

Steps must not use the network, and **cmod does not enforce that**. There
is no cross-platform mechanism (Open questions). The cleared environment
and the empty directory serve determinism, not security.

### 9. Security

A step runs code from two packages: the one that declares it and the one
that provides the tool. For the user's own packages that is like a hook.
For a git dependency it is a third party's program running on the user's
machine. 5 above shows a git dependency doing that today, through flags.
This ADR adds a supported way, under a rule:

- **Local packages need no consent.** The root, workspace members and path
  dependencies run their steps and tools.
- **Git packages need the root's consent.** A git package, fetched or
  vendored, that declares a step or provides a tool must be listed in the
  root manifest:

  ```toml
  [security]
  build_tools = ["github.com/cmod-ecosystem/llvm-project"]
  ```

  Without it the build fails before any host tool is built or any step
  runs, listing each package, its steps (tool and expanded arguments), and
  the line to add. Only the root's `[security]` counts, and `--untrusted`
  does not bypass it. Consent is per package name, at whatever commit the
  lock pins: the lock diff of `cmod update` is the review point, as for every
  other line of a dependency's code. `cmod audit` lists every package that
  runs code at build time, and whether it is listed.
- **There is no sandbox, and cmod does not claim one.** A listed package
  can read and write anything the user can, and use the network. The plugin
  sandbox is not reused: it enforces only a declared capability and a
  timeout (Context), so reusing it would advertise protection it does not
  give.
- **A dry run runs nothing.** It builds no tool and runs no step, as it runs
  no hook today (build.rs:50).
- **Step outputs stay out of shared caches** (section 7). A listed package
  cannot use the cache to reach other projects.

What others do:

| Tool | Build-time code from dependencies | Consent | Isolation |
|---|---|---|---|
| Cargo | `build.rs` and proc macros of every crate | none | none |
| CMake | `add_custom_command`, `execute_process` in anything `FetchContent` pulls in | none | none |
| Meson | `custom_target` in subprojects, `native: true` executables | none | none |
| Bazel | genrules in external repositories | none | sandbox for hermeticity (declared inputs), not presented as a defence against hostile code |
| cmod, this ADR | steps and tools of git packages | root's `[security] build_tools` | none |

### 10. Commands, workspaces, distributed builds

- **`--dry-run`** reports host builds' units, marked `host`, and one line
  per step with its reason: `outputs missing`, `tool would be rebuilt`,
  `tool changed`, `arguments changed`, `input changed: <path>`,
  `output edited: <path>` or `new step`. Consumers' units are marked through
  the headers they last included, as for templates.
- **`cmod explain`** does not change. It reaches steps through included
  headers (ADR 0004).
- **`cmod plan`** gains a `generate` array, with tool path, arguments,
  inputs and outputs. It is omitted when empty.
- **`cmod compile-commands`** renders templates, as it does today. It runs a
  tool step only when the tool is already built and up to date, and never
  builds one, just as it fetches nothing. Otherwise it warns and names
  `cmod build`. Host builds of local packages add entries with
  `--target=<host>`, after the target entries.
- **`cmod emit-cmake`**, in a native context, writes `add_executable` for
  each tool package and `add_custom_command(OUTPUT ... COMMAND
  $<TARGET_FILE:tool> ... DEPENDS tool <inputs> [DEPFILE ...]
  WORKING_DIRECTORY ... VERBATIM)` for each step. In a cross context it
  fails and names the steps: one CMake tree has one toolchain, which is why
  LLVM configures a second (CrossCompile.cmake:122-140).
- **Workspaces.** Members are local, so their steps need no consent. A
  member may be a build-dependency by path, and its host instance builds
  in `<member>/build/host/release/`. The workspace lock pins every member's
  build-dependencies.
- **Distributed builds.** Steps and host-tool compiles always run locally.
  A worker need not be the host's architecture, and GCC and MSVC workers
  cannot retarget.

## Consequences

- **Dependencies run programs at build time, by design.** The opt-in is
  explicit, per git package, in the root manifest. With no OS isolation it
  is the only control: a trust decision, not containment.
- **Builds with tools get slower.** A package used as a tool and as a
  library builds twice; an LLVM port compiles `Support` (147 units) for
  `llvm-tblgen` and again for the target. Host compiles are cached like any
  compile. `build/host/` appears in every tool package.
- **Locks.** Format and existing locks are unchanged. Manifests that already
  declare build-dependencies gain entries, and `--locked` fails until they
  are resolved again.
- **Older cmod** rejects a tool step at load time (2 above), so it cannot
  build one silently wrong. A manifest with build-dependencies and no steps
  still loads and does nothing, as today.
- **Undeclared inputs give stale outputs**, CMake's failure mode without
  `DEPFILE`. The empty directory, depfiles and `--force` limit it; they do
  not remove it.
- **No network enforcement.** It is a documented rule only.
- **GCC and MSVC cross builds with tools need `HOST_CXX`.**
- **Cache keys** change only for units whose included headers change (ADR
  0004). Host compiles get keys with the host triple and `release`.
- **SBOM and signing.** The SBOM gains build-dependencies with
  `scope: excluded`. Signing does not change: generated headers are inputs
  to the artifacts it signs.
- **Docs.** `docs/guide/configuration.md` and `rfc_unified_cmod_schema.md`
  (including its `llvm-tblgen` example) are updated with the
  implementation, not in this PR.

## Open questions

1. **Generated translation units.** Outputs here are included, never
   compiled. Generators that write `.cpp` files or module interfaces, such
   as `protoc` for consumers of the `protobuf` port, need an output flag
   that adds the file to the sources. Steps already run before scanning.
   LLVM's TableGen does not need this, and neither do SerenityOS's IPC
   headers.
2. **Conditional steps and arguments.** LLVM passes
   `--long-string-literals=0` when MSVC consumes the output
   (TableGen.cmake:71-73). That suggests `[target.'cfg(...)'.generate]` or
   cfg-selected `args`. It is deferred until a port needs it.
3. **Sharing host and target instances** when triple, profile and compiler
   coincide. That is LLVM's native build, and it would save the second
   `Support`. It needs one build directory to serve two contexts.
4. **Caching step outputs** under the tool's commit and host build key, so
   that a hit skips building the tool. For TableGen that is 245 compiles.
   It needs a cache-poisoning story, and a story for tools whose output
   depends on the machine.
5. **OS confinement.** On Linux, user and network namespaces plus Landlock
   for writes; hosts that restrict unprivileged user namespaces (Ubuntu
   24.04 by default) make that unreliable. On macOS `sandbox-exec` is
   deprecated. On Windows there is nothing cmod can drive unprivileged.
6. **Chained steps**, where one step's output is another's input. Nothing in
   LLVM's `Support` or `IR` layer needs them.
7. **Tools from `PATH`** (`bison`, `python`) are not allowed. Section 7 of
   the reproduction shows what an unlocked tool does. A `tool = { program = "bison", version
   = "..." }` form with a version check could come later.

## Acceptance for the implementation

Once this is accepted, the implementation is done when the following pass
in CI.

1. **Native build.** `calc`, with the step of Decision section 2 and
   `[build-dependencies] mkinc`, prints `add=0 sub=1 mul=2` on Linux x86-64
   (LLVM 17), macOS arm64, GCC 14 and MSVC (`mkinc.exe`, run with no
   shell). `cmod.lock` lists `mkinc`. `mkinc/build/host/release/mkinc`
   exists and `mkinc/build/debug/` does not.
2. **Cross build.** The consumer is a `static-lib` whose only source
   includes the table and no system header, so no sysroot or target linker
   is needed. Architectures are checked, not "it ran", since Rosetta 2 runs
   x86-64 tools. Linux x86-64, `--target aarch64-unknown-linux-gnu`: `file`
   reports the tool as x86-64 ELF and the consumer's object under
   `build/debug/obj/` as AArch64 ELF. macOS
   arm64, `--target x86_64-apple-darwin`: `lipo -archs` reports `arm64` for
   the tool and `x86_64` for the consumer's object.
3. **Incremental.** A second build runs and compiles nothing. Editing
   `ops.def` reruns the step and recompiles only `main.cpp`; `touch ops.def`
   reruns nothing. Changing `mkinc` so that it writes the same table
   rebuilds it and reruns the step, and recompiles nothing in `calc`.
   `--force` reruns the step.
4. **Depfile.** A `depfile = true` step reruns when a file listed only in
   its depfile changes.
5. **Errors**, each naming the step: an undeclared output; a missing
   output; a non-zero exit (stderr shown, previous output left in place); a
   missing depfile; an unknown placeholder; a `tool` not in
   `[build-dependencies]`; a build-dependency that is not a binary; a
   package that needs itself as a tool; a GCC or MSVC cross build without
   `HOST_CXX` (unit test).
6. **Consent.** `app` depends on `calc`, which build-depends on `mkinc`.
   With both as git packages (local repositories, as in the existing git
   e2e tests), the build fails before building `mkinc`, naming both and the
   `[security] build_tools` line. With the line it succeeds. With path
   dependencies no line is needed.
7. **Dry run.** On a clean tree it reports `mkinc`'s host build and the
   step (`outputs missing`), and leaves no `mkinc/build/`.
8. **Locks.** `cmod resolve` writes a byte-identical `cmod.lock` before and
   after the change for every manifest under `examples/` and in the e2e
   fixtures. A stale lock fails `--locked` with "lockfile out of date".
9. **emit-cmake.** The native export of `calc` builds with CMake 3.28+ and
   Ninja and prints the same output. A cross context fails and names the
   step.
