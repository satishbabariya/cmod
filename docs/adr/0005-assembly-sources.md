# ADR 0005: Assembly sources

- Status: Accepted (implemented in v0.1.0-alpha.10)
- Date: 2026-12-08 (proposed and accepted)
- Issue: #22 (Tier 3)

## Context

ADR 0003 left two things out that issue #22 lists for a full port of LLVM's
`Support` library: assembly sources and per-file compile flags. LLVM's BLAKE3
hasher needs assembly on x86-64. This ADR decides assembly only. Per-file
flags are not decided here (see "Per-file compile flags: not decided here"),
because LLVM has no working need for them and they carry hazards of their
own.

LLVM's `BLAKE3/CMakeLists.txt` (at the commit the fixtures use) builds
`blake3.c`, `blake3_dispatch.c`, `blake3_portable.c` and `blake3_neon.c`
everywhere, then adds assembly on x86-64 (lines 26-75). It picks the flavour
by compiler, not by platform ABI:

| Line | Condition | Files |
|---|---|---|
| 27 | `if (MSVC)`: cl and clang-cl | `blake3_{sse2,sse41,avx2,avx512}_x86-64_windows_msvc.asm`, `enable_language(ASM_MASM)` |
| 40 | `elseif(WIN32 OR CYGWIN)`: every other compiler on Windows, including Clang for `x86_64-pc-windows-msvc` | `blake3_*_x86-64_windows_gnu.S` |
| 55 | everything else | `blake3_*_x86-64_unix.S` |

On other architectures, or with `LLVM_DISABLE_ASSEMBLY_FILES`, it defines
`BLAKE3_NO_AVX512`, `BLAKE3_NO_AVX2`, `BLAKE3_NO_SSE41` and `BLAKE3_NO_SSE2`
(`disable_blake3_x86_simd`, lines 14-16). That is the configuration ADR 0003's
`llvm-blake3` fixture uses on every target, because cmod cannot build the
assembly.

The `.S` branches also put `-mavx512vl` on the avx512 file. The comment says
it is for "Clang before 7" (lines 49 and 69). Clang 23 assembles
`blake3_avx512_x86-64_unix.S` and `_windows_gnu.S` without it (checked, and
section 4 of the reproduction does the same). LLVM never compiles BLAKE3's
four intrinsics files (`blake3_{sse2,sse41,avx2,avx512}.c`), the ones that
need `-msse4.1`-style flags. So the LLVM port needs no per-file flags.

### What exists today

On main at 84b6092:

- **Discovery.** `discover_sources` and `discover_sources_multi` keep files
  with the extensions `cppm ixx mpp cpp cc cxx c`
  (`crates/cmod-build/src/runner.rs:1859` and `:1905`). `.S`, `.s` and `.asm`
  are skipped without a message. `discover_build_sources` (runner.rs:1939)
  and `discover_all_sources` (runner.rs:1967) build on
  `discover_sources_multi`. The same functions feed `cmod fmt`
  (`commands/fmt.rs:44`), `lint` (`lint.rs:26`, `:122`), `migrate`
  (`migrate.rs:1277`, which classifies each file), `tidy`, `check`, `status`,
  `graph`, `explain`, dependency builds (`build.rs:610`, `:780`,
  `common.rs:1149`, `:1227`) and test discovery under `tests/`
  (`test.rs:303`). Adding an extension to those lists reaches all of them.
- **Exclude patterns** are matched against the path relative to each source
  directory and against the file name (runner.rs:1910-1920).
- **Compiling, per backend.** Flags come from `BackendConfig::extra_flags`
  (`crates/cmod-build/src/compiler.rs:184`), one flat list for the package.
  `build.rs:1797-1830` (and `:985-1025` for workspace members) pushes into it,
  in order: `-DCMOD_FEATURE_*`, the generated include directory, the
  `include_dirs`, the user's `extra_flags`, the conventional `include/`, and
  the PIC flag. Under MSVC the include directories are the same `-I` strings.
  - Clang's `compile_implementation` (compiler.rs:446-500) has a C branch
    (452-472). It drops `-std=c++*` and every token starting with `-fmodule`,
    and adds `-std=c17 -x c`. A user's `-Xclang -fmodules-...` pair loses its
    second half, and the `-Xclang` then applies to whatever follows.
  - GCC's `compile_implementation` (compiler.rs:824-845) has no C branch and
    runs g++ with `-std=c++NN -fmodules-ts`.
  - MSVC's `implementation_args` (compiler.rs:1070-1088) runs
    `cl <common flags> /c /Fo<obj> ... <source>`. `link.exe` and `lib.exe` are
    found by `sibling_tool` (compiler.rs:1098-1106), which looks next to
    `cl.exe` and falls back to the bare name on `PATH`.
- **Headers and the cache (ADR 0004).** A node built without a header list is
  not stored in the cache and rebuilds on every build.
- **Linking.** `link_phase` skips the link when `link_key` is unchanged
  (runner.rs:1411-1423). `link_key` (runner.rs:1355-1389) hashes the objects
  by the output hashes the build state recorded, so a unit that recompiles to
  the same bytes does not cause a link. The dry run does not do this. It
  reports the link as running whenever any unit rebuilds (runner.rs:554-567).
- **Module names.** A non-module unit is a graph node named after its file
  stem (`commands/build.rs:1282-1288`). `ModuleGraph::module_names`
  (`crates/cmod-build/src/graph.rs:96`) returns every node's name, and
  imports are sorted into local and external by that set (build.rs:1332). So
  a local `foo.cpp` without a module declaration already makes `import foo;`
  of a dependency's `foo` look local.
- **cfg.** `x86_64-w64-mingw32` has `target_os = "mingw32"`, an empty
  `target_env` and the `windows` family (`crates/cmod-core/src/cfg.rs:952-955`).
  `x86_64-pc-cygwin` has an empty family (cfg.rs:578-584), so it matches
  neither `unix` nor `windows`. Build blocks may test `compiler`
  (cfg.rs:106-111).
- **`compile_commands.json`** is not the command the build runs.
  `BuildPlan::compile_commands` (plan.rs:331-390) writes the backend's
  `common_flags` plus `-c -o`, for every language. For a `.c` file it writes
  `clang++ -std=c++17 ...` while the build runs `-std=c17 -x c` (1d below).
- **emit-cmake** writes `project(<name> VERSION <v> LANGUAGES CXX)` and sets
  only `CMAKE_CXX_STANDARD` and `CMAKE_CXX_STANDARD_REQUIRED`
  (`commands/emit_cmake.rs:357-363`). It lists `.c` sources as plain sources,
  and CMake cannot pick a linker language for them (section 5 below).
- **Manifest.** `Build` does not deny unknown keys
  (`crates/cmod-core/src/manifest.rs:413-445`), so a new `[build]` key is
  parsed and dropped. `TargetBuild` collects unknown keys, and loading
  rejects them (`TARGET_BUILD_KEYS`, manifest.rs:263-283, 957-970).
- **Tests.** `collect_obj_files` (`commands/test.rs:799-830`) links every
  object in the package's object directory, except `main`'s, into each test
  binary.
- **Distributed builds** send the source and the expected outputs. The
  command is left empty for the worker's own backend to fill in
  (`crates/cmod-build/src/distributed.rs:747-759`).
- **Security.** cmod-security does not inspect compiler flags. Every flag in
  `extra_flags` reaches the compiler unchanged.

## Fixtures

No new files in the repository. The script copies ADR 0003's acceptance
fixture, `crates/cmod-cli/tests/fixtures/llvm/llvm-blake3` (LLVM 19.1.7,
`cd708029e0b2869e80abe31ddb175f7c35361f90`), and fetches assembly files from
that same commit. It writes a driver, `src/b3sum.c`, and makes the package a
binary. The driver hashes `"abc"` and 64 KiB. The 64 KiB input is 64 chunks,
so it reaches `hash_many`, not only `compress_in_place`. It prints the first
8 bytes of each hash.

| Directory | Contents | Shows |
|---|---|---|
| `blake3-asm` | the fixture plus the four `_unix.S` | 1: assembly is not built; `compile_commands.json`; a new key today |
| `inc` | five one-line assembly files | 2: assembler-level includes |
| (none) | `f.s` | 3: `.s` units and the flags every unit gets |
| `flavour` | the avx512 `.S` of two flavours, and `cfgpkg`, a one-file package | 4: which flavour each triple needs, and what cfg matches |
| `emit` | the fixture as it is | 5: `cmod emit-cmake` with C sources |
| `blake3-intrin` | the fixture with the intrinsics files not excluded | 6: evidence for the per-file-flags question this ADR leaves open |

The x86-64 runs cross-compile with `--target x86_64-apple-darwin`. On a Linux
x86-64 host, set `X86=x86_64-unknown-linux-gnu RUN_X86=`.

### Reproduction

```sh
#!/bin/sh
# ADR 0005 reproduction. Needs cmod and clang on PATH, curl, and
# CMOD_SRC = a cmod checkout (for ADR 0003's llvm-blake3 fixture).
# Section 5 also needs cmake and ninja.
set -u
SHA=cd708029e0b2869e80abe31ddb175f7c35361f90   # llvmorg-19.1.7
RAW=https://raw.githubusercontent.com/llvm/llvm-project/$SHA/llvm
FIX=${CMOD_SRC:?a cmod checkout}/crates/cmod-cli/tests/fixtures/llvm/llvm-blake3
X86=${X86:-x86_64-apple-darwin}      # x86_64-unknown-linux-gnu on Linux
RUN_X86=${RUN_X86-arch -x86_64}      # RUN_X86= on an x86-64 host
fetch() { mkdir -p "$(dirname "$2")" && curl -sfL "$RAW/$1" -o "$2" || exit 2; }
edit() { sed -i.bak "$1" cmod.toml && rm cmod.toml.bak; }
no_simd_defines() { edit '/^extra_flags = \[/,/^\]/d'; }  # drop BLAKE3_NO_*
in_build() {    # add the line $1 to [build]
  awk -v l="$1" '{print} /^include_dirs = \["include"\]$/ {print l}' \
    cmod.toml > cmod.toml.new && mv cmod.toml.new cmod.toml
}
b3sum() {       # ADR 0003's fixture as a binary that hashes two inputs
  cp -R "$FIX" "$1" && cd "$1" || exit 2
  edit 's/^type = "static-lib"/type = "binary"/'
  cat > src/b3sum.c <<'C'
#include <stdio.h>
#include "llvm-c/blake3.h"
static void hash(const void *in, size_t len) {
  llvm_blake3_hasher h;
  uint8_t out[LLVM_BLAKE3_OUT_LEN];
  llvm_blake3_hasher_init(&h);
  llvm_blake3_hasher_update(&h, in, len);
  llvm_blake3_hasher_finalize(&h, out, LLVM_BLAKE3_OUT_LEN);
  for (int i = 0; i < 8; i++) printf("%02x", out[i]);
  printf(" (%zu bytes)\n", len);
}
int main(void) {
  static unsigned char big[65536];      /* 64 chunks: reaches hash_many */
  for (size_t i = 0; i < sizeof big; i++) big[i] = (unsigned char)(i % 251);
  hash("abc", 3);
  hash(big, sizeof big);
  return 0;
}
C
}
by_hand() {     # by_hand <profile flags> <gen dir> <file>...: clang, one call per file
  opts=$1 gen=$2; shift 2; rm -rf hand; mkdir hand
  for f in "$@"; do
    # shellcheck disable=SC2086
    clang --target="$X86" $opts -std=c17 -Iinclude -I"$gen" -c "src/$f" -o "hand/$f.o" || exit 1
  done
  clang --target="$X86" hand/*.o -o hand/b3sum && $RUN_X86 ./hand/b3sum
}
UNIX_S="blake3_sse2_x86-64_unix.S blake3_sse41_x86-64_unix.S
        blake3_avx2_x86-64_unix.S blake3_avx512_x86-64_unix.S"

echo "== 1. assembly sources are not built"
b3sum blake3-asm
for f in $UNIX_S; do fetch "lib/Support/BLAKE3/$f" "src/$f"; done
echo "-- 1a. host (arm64), the fixture's no-assembler configuration"
cmod build -j 1; echo "exit=$?"
./build/debug/llvm-blake3
echo "-- 1b. x86-64, LLVM's assembler configuration (no BLAKE3_NO_* defines)"
no_simd_defines
cmod --target "$X86" build -j 1; echo "exit=$?"
echo "-- 1c. the same sources by hand, .S files through the clang driver"
# shellcheck disable=SC2086
by_hand "-g -O0" build/debug/gen/include b3sum.c blake3.c blake3_dispatch.c \
  blake3_portable.c blake3_neon.c $UNIX_S
echo "exit=$?"
echo "-- 1d. compile_commands.json for a .c unit"
cmod --target "$X86" compile-commands -q
python3 -c 'import json; print(" ".join(next(e["arguments"] for e in json.load(open("compile_commands.json")) if e["file"].endswith("/blake3.c"))))'
echo "-- 1e. an assembly list today: dropped in [build], rejected in a target block"
in_build 'assembly = ["blake3_*_x86-64_unix.S"]'
cmod --target "$X86" build -j 1 2>&1 | grep -E '^error'
edit '/^assembly = /d'
printf '\n[target."cfg(unix)".build]\nassembly = ["blake3_*_x86-64_unix.S"]\n' >> cmod.toml
cmod --target "$X86" build -j 1; echo "exit=$?"
cd ..

echo "== 2. assembler-level includes: not in the depfile, not in the text"
mkdir inc && cd inc || exit 2
printf '.globl _incsym\n_incsym: ret\n' > inc.s
printf '.include "inc.s"\n' > hdr.h
printf '#include "hdr.h"\n' > nested.S
printf '.INCLUDE "inc.s"\n' > upper.s
printf '.macro pull what, file\n.\\what "\\file"\n.endm\npull include, inc.s\n' > macro.s
printf '.irp d, include\n.\\d "inc.s"\n.endr\n' > irp.s
for u in nested.S upper.s macro.s irp.s; do
  clang --target="$X86" -c "$u" -MD -MF "$u.d" -o "$u.o" || exit 1
  deps=$(sed -e 's/^[^:]*://' -e 's/\\$//' "$u.d" 2>/dev/null | tr -s ' \n' ' ' |
         tr ' ' '\n' | grep -v '^$' | grep -v SDKSettings | tr '\n' ' ')
  # shellcheck disable=SC2086
  hits=$(cat ${deps:-$u} | grep -ciE '\.(include|incbin)')
  printf '%-9s depfile: %-17s _incsym: %-9s case-insensitive .include/.incbin lines: %s\n' \
    "$u" "${deps:-(none)}" "$(llvm-nm "$u.o" | grep -q ' T _incsym' && echo defined || echo missing)" "$hits"
done
cd ..

echo "== 3. a .s unit with the flags every unit gets (release profile, -Werror)"
printf '.text\n.globl _f\n_f: ret\n' > f.s
for t in x86_64-unknown-linux-gnu x86_64-apple-darwin; do
  for w in "" -Wno-unused-command-line-argument; do
    echo "-- $t ${w:-(no -Wno-unused-command-line-argument)}"
    # shellcheck disable=SC2086
    clang --target="$t" -O2 -DNDEBUG -DCMOD_FEATURE_X=1 -Werror $w -c f.s -o f.o; echo "exit=$?"
  done
done
echo "-- what the driver runs for a .s, per target"
for t in x86_64-unknown-linux-gnu x86_64-apple-darwin; do
  printf '%-25s %s\n' "$t" "$(clang -### --target="$t" -c f.s -o f.o 2>&1 |
    grep -oE '"-cc1(as)?"|"assembler-with-cpp"' | tr '\n' ' ')"
done

echo "== 4. the flavour clang can assemble, and what cmod's cfg says, per triple"
mkdir flavour && cd flavour || exit 2
fetch lib/Support/BLAKE3/llvm_blake3_prefix.h llvm_blake3_prefix.h
for fl in unix windows_gnu; do
  fetch "lib/Support/BLAKE3/blake3_avx512_x86-64_$fl.S" "avx512_$fl.S"
done
mkdir -p cfgpkg/src && printf 'int f(void) { return 0; }\n' > cfgpkg/src/f.c
cat > cfgpkg/cmod.toml <<'TOML'
[package]
name = "cfgpkg"
version = "0.1.0"
[toolchain]
compiler = "clang"
[build]
type = "static-lib"
[target.'cfg(unix)'.build]
extra_flags = ["-DBLOCK_unix"]
[target.'cfg(windows)'.build]
extra_flags = ["-DBLOCK_windows"]
[target.'cfg(target_env = "gnu")'.build]
extra_flags = ["-DBLOCK_env_gnu"]
[target.'cfg(target_env = "msvc")'.build]
extra_flags = ["-DBLOCK_env_msvc"]
TOML
for t in x86_64-unknown-linux-gnu x86_64-w64-mingw32 x86_64-pc-cygwin x86_64-pc-windows-msvc; do
  ok=
  for fl in unix windows_gnu; do
    clang --target="$t" -I. -c "avx512_$fl.S" -o "$t.$fl.o" 2>/dev/null &&
      llvm-nm "$t.$fl.o" | grep -q ' T llvm_blake3_hash_many_avx512' && ok="$ok $fl.S"
  done
  blocks=$(cd cfgpkg && cmod --target "$t" compile-commands -q 2>&1 &&
           grep -o 'BLOCK_[a-z_]*' compile_commands.json | sort -u | sed 's/BLOCK_//' | tr '\n' ' ')
  printf '%-25s assembles:%-15s cfg blocks: %s\n' "$t" "$ok" "${blocks:-none}"
done
cd ..

echo "== 5. emit-cmake with .c sources (the fixture as it is)"
cp -R "$FIX" emit && cd emit || exit 2
cmod emit-cmake -q 2>/dev/null
grep -E '^project' CMakeLists.txt
cmake -S . -B cmake-build -G Ninja -DCMAKE_CXX_COMPILER="$(command -v clang++)" 2>&1 \
  | grep -E 'Error|error'
cd ..

echo "== 6. (per-file flags, not decided here) the intrinsics files' flags package-wide"
b3sum blake3-intrin
no_simd_defines
edit '/^exclude = /d'
in_build 'extra_flags = ["-msse4.1", "-mavx2", "-mavx512f", "-mavx512vl"]'
cmod --target "$X86" build --release -j 1 2>&1 | grep -E 'Summary|^error'
for o in build/release/obj/*.o; do
  printf '%5d zmm %5d ymm  %s\n' "$(llvm-objdump -d "$o" | grep -c '%zmm')" \
    "$(llvm-objdump -d "$o" | grep -c '%ymm')" "${o##*_src_}"
done
$RUN_X86 ./build/release/llvm-blake3; echo "exit=$?"
```

On main at 84b6092, macOS arm64, Homebrew clang 23.1.0, CMake 4.4.3, with cmod
built from that commit (`cargo build --release`), `HOME` pointed at an empty
directory, and Homebrew LLVM's `bin` first on `PATH`. The x86-64 binaries run
under Rosetta 2. Paths are shortened to `./`, and object names lose the
scratch-directory prefix cmod puts in them.

```
== 1. assembly sources are not built
-- 1a. host (arm64), the fixture's no-assembler configuration
    Building llvm-blake3 (debug)
   Resolving dependencies...
   Generated llvm/Config/llvm-config.h (llvm-blake3: output missing)
    Compiled ./blake3-asm/src/b3sum.c
    Compiled ./blake3-asm/src/blake3.c
    Compiled ./blake3-asm/src/blake3_dispatch.c
    Compiled ./blake3-asm/src/blake3_neon.c
    Compiled ./blake3-asm/src/blake3_portable.c
      Linked ./blake3-asm/build/debug/llvm-blake3
     Summary 5 modules (5 compiled), 1.2s
    Finished ./blake3-asm/build/debug/llvm-blake3
exit=0
6437b3ac38465133 (3 bytes)
68d647e619a930e7 (65536 bytes)
-- 1b. x86-64, LLVM's assembler configuration (no BLAKE3_NO_* defines)
    Building llvm-blake3 (debug)
   Generated llvm/Config/llvm-config.h (llvm-blake3: configure values changed: LLVM_DEFAULT_TARGET_TRIPLE, LLVM_HOST_TRIPLE, LLVM_NATIVE_ARCH, LLVM_NATIVE_ASMPARSER, LLVM_NATIVE_ASMPRINTER, LLVM_NATIVE_DISASSEMBLER, LLVM_NATIVE_TARGET, LLVM_NATIVE_TARGETINFO, LLVM_NATIVE_TARGETMC, LLVM_NATIVE_TARGETMCA)
    Compiled ./blake3-asm/src/b3sum.c
    Compiled ./blake3-asm/src/blake3.c
    Compiled ./blake3-asm/src/blake3_dispatch.c
    Compiled ./blake3-asm/src/blake3_neon.c
    Compiled ./blake3-asm/src/blake3_portable.c
Undefined symbols for architecture x86_64:
  "_llvm_blake3_compress_in_place_avx512", referenced from:
      _llvm_blake3_compress_in_place in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_compress_in_place_sse2", referenced from:
      _llvm_blake3_compress_in_place in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_compress_in_place_sse41", referenced from:
      _llvm_blake3_compress_in_place in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_compress_xof_avx512", referenced from:
      _llvm_blake3_compress_xof in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_compress_xof_sse2", referenced from:
      _llvm_blake3_compress_xof in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_compress_xof_sse41", referenced from:
      _llvm_blake3_compress_xof in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_hash_many_avx2", referenced from:
      _llvm_blake3_hash_many in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_hash_many_avx512", referenced from:
      _llvm_blake3_hash_many in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_hash_many_sse2", referenced from:
      _llvm_blake3_hash_many in blake3-asm_src_blake3_dispatch_c.o
  "_llvm_blake3_hash_many_sse41", referenced from:
      _llvm_blake3_hash_many in blake3-asm_src_blake3_dispatch_c.o
ld: symbol(s) not found for architecture x86_64
clang++: error: linker command failed with exit code 1 (use -v to see invocation)
error: build failed: linking failed
exit=1
-- 1c. the same sources by hand, .S files through the clang driver
6437b3ac38465133 (3 bytes)
68d647e619a930e7 (65536 bytes)
exit=0
-- 1d. compile_commands.json for a .c unit
/opt/homebrew/opt/llvm/bin/clang++ -std=c++17 --target=x86_64-apple-darwin -g -O0 -I./blake3-asm/build/debug/gen/include -I./blake3-asm/include -c -o ./blake3-asm/build/debug/obj/blake3-asm_src_blake3_c.o ./blake3-asm/src/blake3.c
-- 1e. an assembly list today: dropped in [build], rejected in a target block
error: build failed: linking failed
error: invalid manifest: ./blake3-asm/cmod.toml: [target.'cfg(unix)'.build]: `assembly` cannot be set in a target build block; it may only add to `sources`, `exclude`, `include_dirs`, `extra_flags` (set `assembly` in [build])
exit=1
== 2. assembler-level includes: not in the depfile, not in the text
nested.S  depfile: nested.S hdr.h    _incsym: defined   case-insensitive .include/.incbin lines: 1
upper.s   depfile: upper.s           _incsym: defined   case-insensitive .include/.incbin lines: 1
macro.s   depfile: macro.s           _incsym: defined   case-insensitive .include/.incbin lines: 0
irp.s     depfile: irp.s             _incsym: defined   case-insensitive .include/.incbin lines: 0
== 3. a .s unit with the flags every unit gets (release profile, -Werror)
-- x86_64-unknown-linux-gnu (no -Wno-unused-command-line-argument)
clang: error: argument unused during compilation: '-O2' [-Werror,-Wunused-command-line-argument]
clang: error: argument unused during compilation: '-D NDEBUG' [-Werror,-Wunused-command-line-argument]
clang: error: argument unused during compilation: '-D CMOD_FEATURE_X=1' [-Werror,-Wunused-command-line-argument]
exit=1
-- x86_64-unknown-linux-gnu -Wno-unused-command-line-argument
exit=0
-- x86_64-apple-darwin (no -Wno-unused-command-line-argument)
exit=0
-- x86_64-apple-darwin -Wno-unused-command-line-argument
exit=0
-- what the driver runs for a .s, per target
x86_64-unknown-linux-gnu  "-cc1as" 
x86_64-apple-darwin       "-cc1" "assembler-with-cpp" "-cc1as" 
== 4. the flavour clang can assemble, and what cmod's cfg says, per triple
x86_64-unknown-linux-gnu  assembles: unix.S windows_gnu.S cfg blocks: env_gnu unix 
x86_64-w64-mingw32        assembles: windows_gnu.S  cfg blocks: windows 
x86_64-pc-cygwin          assembles: windows_gnu.S  cfg blocks: none
x86_64-pc-windows-msvc    assembles: windows_gnu.S  cfg blocks: env_msvc windows 
== 5. emit-cmake with .c sources (the fixture as it is)
project(llvm-blake3 VERSION 19.1.7 LANGUAGES CXX)
CMake Error: CMake can not determine linker language for target: llvm-blake3
== 6. (per-file flags, not decided here) the intrinsics files' flags package-wide
     Summary 9 modules (9 compiled), 2.0s
   14 zmm    31 ymm  b3sum_c.o
    0 zmm   959 ymm  blake3_avx2_c.o
 1002 zmm  1026 ymm  blake3_avx512_c.o
   89 zmm   136 ymm  blake3_c.o
    0 zmm     0 ymm  blake3_dispatch_c.o
    0 zmm     0 ymm  blake3_neon_c.o
    8 zmm    13 ymm  blake3_portable_c.o
    0 zmm     6 ymm  blake3_sse2_c.o
    0 zmm    12 ymm  blake3_sse41_c.o
repro.sh: line 166: 93804 Illegal instruction: 4  $RUN_X86 ./build/release/llvm-blake3
exit=132
```

### What the output shows

1. **Assembly files are not built, and nothing says so.** In 1a, four `.S`
   files are in `src/` and the summary counts five units. That build is right
   only by luck: the fixture defines `BLAKE3_NO_*`, and the bodies of the
   `.S` files are inside `#if defined(__x86_64__)`. In 1b, with LLVM's x86-64
   configuration, `blake3_dispatch.c` calls ten functions that only the `.S`
   files define, and the link fails. The fixture's real type is
   `static-lib`. `ar` does not resolve symbols, so that build would pass, and
   the same error would appear in whatever links the library. 1c builds the
   same files by hand, passing each `.S` to the clang driver with no extra
   flags (no `-mavx512vl`). It prints the same hashes as the arm64 NEON build
   in 1a.
   - 1d: `compile_commands.json` lists `clang++ -std=c++17` and no `-x c` for
     a C unit the build compiles with `-std=c17 -x c`.
   - 1e: today's cmod drops an `assembly` key in `[build]` without a word
     (the link fails as in 1b), and rejects it in a target block.
2. **No text check can find assembler-level includes.** All four units
   define `_incsym`, which only `inc.s` defines. In `nested.S` the
   `.include` is in a `#include`d header: the depfile lists `hdr.h` but not
   `inc.s`. In `upper.s` the directive is upper case. A case-insensitive
   search over the unit and every file in its depfile finds these two. It
   finds nothing in `macro.s` and `irp.s`, where a GNU assembler macro and an
   `.irp` loop build the directive name from an argument. `.incbin` works the
   same way. So no search over source text gives a complete input list.
3. **A `.s` unit fails under `-Werror` with the flags every unit gets.** For
   a Linux target, the driver hands a `.s` straight to the assembler
   (`-cc1as`) and reports the profile's `-O2`, `-DNDEBUG` and each feature
   define as unused. Every cmod build passes an `-O` level (compiler.rs:307-333).
   For Darwin targets the driver preprocesses `.s` itself
   (`-cc1 -E -x assembler-with-cpp`), so it does not warn there.
   `-Wno-unused-command-line-argument` silences it in both cases.
4. **The flavour depends on the compiler, and cfg's ABI keys do not find
   it.** Clang assembles the avx512 `windows_gnu.S` for every Windows-like
   triple, including `x86_64-pc-windows-msvc`, and cannot assemble
   `unix.S` there (the first error is `.hidden`, an ELF and Mach-O
   directive). For Linux it assembles both flavours, so listing both would
   give duplicate symbols. MinGW's default triple matches `windows` but not
   `target_env = "gnu"`, and Cygwin matches neither `unix` nor `windows`.
5. **emit-cmake cannot export C sources today.** CMake stops at `can not
   determine linker language`.
6. **(For the open per-file-flags question.)** With the intrinsics files'
   flags for the whole package, `blake3.c` gets 89 instructions that use
   AVX-512 `zmm` registers, `blake3_portable.c` gets 8 and the driver 14.
   Those files run on every CPU. Rosetta 2 offers no AVX, and the binary dies
   with SIGILL (exit 132). On an x86-64 machine with AVX-512 the same binary
   passes, which is what makes the bug easy to ship. LLVM does not compile
   these files, so this ADR does not need to solve it.

## Decision

### 1. Assembly is listed, not discovered

A package names its assembly files in a new `[build]` key:

```toml
[build]
assembly = ["blake3_*_x86-64_unix.S"]
```

- `assembly` is a list of patterns with `exclude`'s syntax and anchoring: each
  is matched against the path relative to each source directory, and against
  the file name (runner.rs:1910-1920). `exclude` then removes files from the
  result, as it does for C and C++.
- `assembly` joins `TARGET_BUILD_KEYS` (manifest.rs:283). A target block adds
  to the base list, like `exclude`, so the flavour is chosen with blocks
  (see Acceptance).
- **Errors.** Each names the package, the file or pattern, and the manifest:
  - a pattern that matches no file. It is checked on every build against the
    source directories of every context (the directories
    `discover_all_sources` walks), whether or not its block applies, so a
    typo in the MSVC pattern also fails on Linux;
  - a matched file whose extension is not `.S`, `.s` or `.asm`;
  - a `.asm` file under Clang or GCC, or a `.S` or `.s` file under MSVC. The
    hint names `cfg(compiler = "msvc")` and `cfg(not(compiler = "msvc"))`,
    the predicates that match LLVM's own choice.
- **Discovery does not change.** `discover_sources`, `discover_sources_multi`,
  `discover_build_sources` and `discover_all_sources` keep returning C and
  C++ only. A new `discover_assembly(root, build)` returns the listed files.
  Only the build (root, dependencies, workspace members), `cmod plan`,
  `compile-commands`, `emit-cmake` and `explain` call it. `fmt`, `lint`,
  `tidy`, `status`, `graph`, `migrate`, the LSP and test discovery never see
  assembly. `cmod check` only looks for unlisted files (below).
- **`tests/`** is not covered: the patterns match under source directories
  only. Test binaries still get the package's assembly, because
  `collect_obj_files` links every object in the object directory.
- **Unlisted assembly is still ignored**, as today. `cmod build --verbose`
  and `cmod check` name, as a note, `.S`, `.s` and `.asm` files under source
  directories that no pattern in `[build]` or in any target block matches.
  A file listed only for another platform, like BLAKE3's other flavours, is
  not named.
- **Dependencies** are built from their own manifests, as today. A consumer
  cannot change a dependency's `assembly`, as it cannot change any other
  build setting. Because nothing is discovered, a dependency that vendors all
  three BLAKE3 flavours, or keeps stray `.S` files, builds what it lists and
  nothing else.

| Extension | Language | Clang, GCC | MSVC |
|---|---|---|---|
| `.S` | assembly, preprocessed | the driver | error |
| `.s` | assembly (the Darwin driver preprocesses it too) | the driver | error |
| `.asm` | MASM | error | `ml64.exe` |

### 2. How assembly is built

**Clang and GCC.** Assembly goes through the backend's driver (`clang_path`,
`gxx_path`), with no `-x`. The driver picks the language from the extension,
as CMake's commands do, so Darwin keeps its preprocessing of `.s`. `clang++`
assembles a `.S` as `assembler-with-cpp` (checked).

- It gets the flags a C unit gets: the backend's common flags without
  `-std=*`, `-stdlib=*`, `-fmodule*` and `-fmodules-ts`. That covers the
  package's include directories, its generated include directory (ADR 0003),
  dependencies' include directories, feature defines and `extra_flags`. The
  `#include`s and `#if`s of a `.S` need them, and CMake passes them too.
  `--target` and `--sysroot` reach the driver, so a cross build assembles for
  its target. 1c is that command.
- The filter removes `-Xclang`, `-Xassembler` and `-Xpreprocessor` together
  with the token after them when that token is removed. The C branch gets the
  same fix (Context).
- Under Clang, a `.s` unit also gets `-Wno-unused-command-line-argument`,
  after the package's flags (3 above). Splitting the defines out of the flags
  (below) would not remove the need, because a user's own flags trip the
  same warning. GCC is not checked (no GCC 14 here).
- Then `-c -o <obj> <src>`. There is no `-MD`: the depfile would not be used
  (section 3).

**MSVC.** A `.asm` file is assembled by `ml64.exe`.

- **Finding it.** ml64 must be next to `cl.exe`. It gets its own lookup, not
  `sibling_tool`: if it is not there, the build fails and names the
  directory. There is no fallback to `PATH`. An x86 toolchain (`ml.exe`) and
  ARM64 (`armasm64`, another syntax) are errors (Not done).
- **The command** is
  `ml64 /nologo /c [/Zi in debug] /I<dir>... /D<def>... /Fo<obj> /Ta<src>`.
  cmod's `/Fo` and the source come last, as in cl's command.
- **Include directories and defines.** `BackendConfig::extra_flags` becomes a
  list of tagged entries: include directory, define, or opaque flag. It is
  filled in the same order as today. Clang, GCC and cl render every entry as
  the same string as today, so their commands and `fingerprint()` do not
  change. ml64 gets the include directories as `/I` and the defines as `/D`.
  That covers cmod's own entries (generated, `include_dirs`, `include/`,
  dependencies, `CMOD_FEATURE_*`) and the user's `extra_flags` entries of the
  forms `-D<x>`, `/D<x>`, `-I<x>` and `/I<x>`, so target-block defines reach
  MASM as they reach `.S` files. Every other user entry is a cl option and is
  not passed. `cmod build --verbose` names the entries left out.

### 3. Assembly is never cached and is assembled on every build

ADR 0004 asks the compiler for the files a unit read. For assembly, no tool
cmod drives gives a complete list. The preprocessor's depfile misses
assembler-level includes (2 above), and no search of the text can make up
for it. Clang's integrated assembler writes no list of its own (`-cc1as`
has no dependency option). ml64 has no
`/sourceDependencies`. So, by ADR 0004's rule for a unit without a header
list:

- An assembly unit is never stored in or restored from the local or remote
  cache, and it is assembled on every build.
- **Cost.** With clang 23, each BLAKE3 `unix.S` file takes about 0.11 s,
  driver start included (checked). LLVM's `Support` has four.
- **Links stay up to date.** `link_key` hashes the objects' bytes (Context),
  so reassembling to the same bytes does not relink. Two assemblies of each
  of the four `unix.S` files with `-g -O0` gave identical objects (checked).
  A static library is not re-archived. A consumer links a dependency's
  objects and hashes them by content (`extra_obj_paths` in `link_key`), so it
  does not relink either.
- **Dry runs.** These units get a new reason, shown as "assembly is
  reassembled on every build". The dry run leaves them out when it decides
  the link, and uses `link_key` as `link_phase` does. Their objects are not
  added to the dry run's set of rewritten outputs (runner.rs:153-156), which
  a consumer's dry run reads through `dependency_rebuilds` (runner.rs:500-501).
  So neither the package's own link nor a consumer's is reported because of
  them.
- **Status lines.** The per-unit "Assembled" line is printed at `--verbose`,
  so a build with nothing to do stays quiet. The summary counts the units.
- **Distributed builds** never send assembly. `RemoteTask` carries no
  command (distributed.rs:751).

### 4. Graph, plan and keys

- Assembly units are not `ModuleGraph` nodes. They are never classified,
  read for module declarations, or scanned. The plan adds each as an object
  node (`NodeKind::Object`) after the graph is built, with no imports. Their
  file stems never enter `module_names()`, so a `foo.S` cannot make
  `import foo;` look local. The same collision for non-module C and C++
  units (Context) is older and is left as it is.
- `cmod plan` JSON gains a `language` field on assembly nodes (`"asm"` or
  `"masm"`). It is omitted for C and C++.
- **Keys.** C and C++ units keep their cache keys, flags hash and scan keys,
  since their commands and the fingerprint are unchanged. Assembly units have
  no cache key. The link key covers their objects, as for every object.

### 5. `compile_commands.json` and emit-cmake

- **One argument builder per unit.** `CompilerBackend` gains a method that
  returns the full command for a unit: language, flags, BMIs and outputs. The
  build runs it, and `compile_commands.json` writes its argv. The database
  then matches the build: `.c` units show `-std=c17 -x c` (fixing 1d), `.S`
  and `.s` units their driver line, and `.asm` units the ml64 line.
- **emit-cmake.**
  - `LANGUAGES` gets `C` when any package has a C unit (fixing 5), `ASM` for
    `.S` and `.s`, and `ASM_MASM` for `.asm`.
  - With C units, it also writes `set(CMAKE_C_STANDARD 17)`,
    `set(CMAKE_C_STANDARD_REQUIRED ON)` and `set(CMAKE_C_EXTENSIONS OFF)`.
    Without them CMake compiles C as `gnu17`, while cmod uses `-std=c17`,
    which defines `__STRICT_ANSI__` (checked with `clang -dM -E`). glibc then
    hides POSIX declarations, so a file can build under one and not the other.
  - `add_compile_options(-fno-modules-reduced-bmi)` becomes
    `$<$<COMPILE_LANGUAGE:CXX>:...>`.
  - With `.s` units, it writes
    `add_compile_options($<$<COMPILE_LANG_AND_ID:ASM,Clang,AppleClang>:-Wno-unused-command-line-argument>)`
    before the targets. CMake passes `-O3 -DNDEBUG` to ASM in Release, so it
    hits 3 above.
  - With `.asm` units, `target_compile_options` is wrapped in
    `$<$<COMPILE_LANGUAGE:C,CXX>:...>`, so cl options do not reach ml64.
  - The assembly list is the one for the export's context, under the warning
    emit-cmake already prints for target blocks (emit_cmake.rs:186-193).
  - Checked by hand with CMake 4.4.3 and Ninja: `blake3-asm`'s emitted file,
    edited to `LANGUAGES C CXX ASM`, the C standard lines, the
    `COMPILE_LANGUAGE:CXX` wrapper, the four `unix.S` and
    `target_compile_options(... -Werror)`, built for x86-64
    (`CMAKE_OSX_ARCHITECTURES=x86_64`). The `.S` files got `-Werror` and the
    include directories, and the binary printed 1a's hashes under Rosetta 2.
    A one-line `.s` built for a Linux target with `-Werror` failed on `-O3`
    without the `-Wno-unused-command-line-argument` line and built with it.
  - CMake's default `CMAKE_CXX_EXTENSIONS` is `ON`, so exported C++ builds as
    `gnu++NN` while cmod passes `-std=c++NN`. That is older than this ADR and
    is left as it is.

### 6. Security

- **No new flag surface.** Assembly units get the package's existing flags.
  cmod-security does not check flags today (Context), and this ADR does not
  change that.
- **`.include` and `.incbin`** can read any file the build user can read,
  by absolute path, into a dependency's object, and so into the consumer's
  output. That is not new: C's `#embed` does the same, and clang 23 accepts
  it under `-std=c17` with a warning (checked). Assembly objects never enter
  the local or remote cache (section 3), so a dependency cannot use one to
  put such content in a shared cache.
- **Nothing runs unless listed.** A dependency's unlisted assembly files are
  never passed to an assembler.

### 7. What other tools do

- **CMake** compiles the assembly files a target lists, after
  `enable_language(ASM)` or `ASM_MASM`. LLVM and BLAKE3 both list their files
  per flavour, as above.
- **Cargo with the `cc` crate**: a `build.rs` lists the files. `cc` assembles
  `.S` through the C compiler and `.asm` with ml64.
- **Bazel** takes `.S` and `.s` files listed in a `cc_library`'s `srcs`.

All three list assembly files explicitly, and none discovers them. That is
the model section 1 follows.

### Per-file compile flags: not decided here

Upstream BLAKE3's no-assembler build gives each intrinsics file its own ISA
flags (BLAKE3 1.4.0 `c/CMakeLists.txt` lines 120-123). Putting them on the
whole package is wrong (6 above). LLVM's port needs neither those files nor
per-file flags (Context), so this ADR leaves the question to a later one. The
earlier draft of this ADR proposed a `[[build.file]]` table. Review found
problems that the later ADR has to answer:

- **The option that exists today.** One package per flag set, as a
  workspace member or path dependency with its own `extra_flags`. That is
  what the `cc` crate (one `cc::Build` per flag set) and Bazel (one
  `cc_library` per `copts`) do. I have not tested it for BLAKE3. A later ADR
  should start from a fixture that shows where it falls short.
- **ISA flags on C++ units.** Inline functions and templates from headers
  and BMIs are emitted as `linkonce_odr` copies, and the linker keeps one.
  Checked with clang 23: `fast.cpp` (`-O2 -mavx2`) and `slow.cpp` (`-O2`)
  both call a non-inlined `inline void add(...)` from one header. The linked
  `add` has 12 `ymm` instructions, and `portable()` calls it. That is 6's
  SIGILL again. BLAKE3 avoids it only because its helpers are C
  `static inline`.
- **BMI compatibility.** With a BMI built without extra flags, an importer
  compiled with `-fno-exceptions` or `-fno-rtti` fails to load it
  (`exception handling was enabled in precompiled file 'm.pcm' but is
  currently disabled`). `-mavx2`, `-O3` and `-D` load. The earlier draft
  only banned flags on interfaces.
- **Flags that name files** (`@rsp`, `-fprofile-use=`,
  `-fsanitize-ignorelist=`, `-B`) enter the cache key as strings, not by
  content. **Flags that run code** (`-fplugin=`, `-fpass-plugin=`,
  `-Xclang -load`, `-B`, GCC's `-wrapper` and `-specs=`) pass unchecked. Both
  are true of `extra_flags` today.
- **Matching and order.** File patterns should be anchored as `exclude` is.
  Per-file `-I` placed after the package's cannot override a header, since
  the first match wins.

### Not done

- Per-file compile flags (above).
- NASM and yasm sources, x86 MASM (`ml.exe`, which also needs `/safeseh`),
  ARM64 MASM (`armasm64`), and Intel-syntax `.asm` under GCC. A `.S` file can
  use `.intel_syntax`, as BLAKE3's `windows_gnu.S` files do.
- Exact dependency lists for assembly, which would let assembly be cached.
  GNU as has `--MD`, which its manual says lists `.include` files (not
  checked here). That could serve GCC builds on Linux. Clang's integrated
  assembler has no such option (`clang -cc1as -help` lists none).
- A language override (a `.c` compiled as C++, a `.s` preprocessed on Linux)
  and a C standard setting. `-std=c17` stays fixed.
- GCC compiling `.c` as C++ (compiler.rs:824-845) is left as it is here. (#174 later made GCC compile `.c` as C, as Clang does.)
- Running generators such as `llvm-tblgen`, which gets its own ADR.

## Consequences

- **Packages without an `assembly` key do not change.** Unlisted `.S`
  files stay ignored. Their units
  keep their cache keys, build state and scan keys, and their commands are
  the same strings.
- **New errors**, each in the package that lists the file: a pattern that
  matches nothing, a listed file that is not assembly, a `.asm` under Clang
  or GCC, and a `.S` or `.s` under MSVC. A dependency that lists a file for
  the wrong compiler fails its consumers' builds. The error names the
  dependency, and the fix belongs in its manifest, as with any compile error
  in a dependency.
- **Older cmod drops `assembly` in `[build]` without a word** (1e). A binary
  then fails to link. A static library builds, and the link error appears in
  whatever links it. In a target block, cmod with ADR 0003 rejects the key
  (1e). 0.1.0-alpha.9 and earlier ignore every `[target.*.build]` block
  (CHANGELOG), so they drop it too. As in ADR 0003, I have no fix short of a
  minimum-cmod-version field, which older cmod would also ignore.
- **Assembly is assembled on every build.** About 0.1 s per file with clang.
  The link reruns only when an object's bytes change. On MSVC that depends on
  ml64's output (open question 1).
- **MSVC needs ml64 next to cl.** I have not checked that it ships in every
  VS 2022 layout cmod supports.
- **`compile_commands.json` changes for every unit.** It now shows what
  the build runs: `-std=c17 -x c` for C units, and for C++ units the BMI
  flags and depfile options the build passes and the database leaves out
  today. **emit-cmake output changes** for packages with C: `LANGUAGES
  C CXX`, the C standard lines and a generator expression around
  `add_compile_options`.
- **`cmod plan` JSON** gains assembly nodes with a `language` field.

## Open questions

1. **Is ml64's output byte-stable?** A COFF object has a `TimeDateStamp`
   field, and ml64 has no `/Brepro` that I know of. If ml64 writes the time
   there, every MSVC build with `.asm` units re-archives `Support` and
   relinks everything that uses it, though nothing changed. That is a cost,
   not a wrong result. A fallback is for `link_key` to hash `.obj` files with
   those four header bytes zeroed. Acceptance 4 measures it.
2. **GCC and `.s`.** I could not check whether GCC 14 warns about `-O` and
   `-D` on a `.s` unit, or whether GNU as needs `-mavx512vl` for
   `blake3_avx512_x86-64_unix.S`. Acceptance 2 checks the second.

Alternatives considered and not taken:

- *Search for `.include`/`.incbin` case-insensitively over the unit and its
  depfile.* 2 above shows two units that the search misses. Section 3 drops
  the search instead.
- *Give `.s` units only the target, sysroot, `-g` and `-I`.* A user's own
  flags also trip the warning, and dropping them would lose `-Wa,...`. The
  warning flag covers both.
- *Assemble `.s` as `assembler-with-cpp` everywhere.* It changes how `.s`
  files are read on every target except Darwin.
- *Make it a warning and skip the file for non-root packages.* An explicit
  list (section 1) stops a dependency's stray files from reaching its
  consumers, without a skip that would bring 1b back.

## Acceptance for the implementation

Once this is accepted, the implementation is done when the following pass.
The fixture is `llvm-blake3-asm`: ADR 0003's `llvm-blake3` plus the twelve
assembly files of LLVM's `BLAKE3/` at the same commit (four `_unix.S`, four
`_windows_gnu.S`, four `_windows_msvc.asm`). Its `[build]` and `[configure]`
are `llvm-blake3`'s, without the unconditional `BLAKE3_NO_*` defines. Then:

```toml
[target.'cfg(not(target_arch = "x86_64"))'.build]
extra_flags = ["-DBLAKE3_NO_AVX512", "-DBLAKE3_NO_AVX2",
               "-DBLAKE3_NO_SSE41", "-DBLAKE3_NO_SSE2"]

# LLVM's `if (MSVC)`.
[target.'cfg(all(target_arch = "x86_64", compiler = "msvc"))'.build]
assembly = ["blake3_*_x86-64_windows_msvc.asm"]

# LLVM's `elseif(WIN32 OR CYGWIN)`: MinGW, Cygwin, and Clang for windows-msvc.
[target.'cfg(all(target_arch = "x86_64", not(compiler = "msvc"), any(windows, target_os = "cygwin")))'.build]
assembly = ["blake3_*_x86-64_windows_gnu.S"]

[target.'cfg(all(target_arch = "x86_64", not(any(compiler = "msvc", windows, target_os = "cygwin"))))'.build]
assembly = ["blake3_*_x86-64_unix.S"]
```

The driver hashes 0, 1, 3, 1024, 1025 and 65536 bytes. It also calls each
`llvm_blake3_hash_many_<isa>` and `llvm_blake3_compress_in_place_<isa>`
(`sse2`, `sse41`, `avx2`, `avx512`) directly, when `__builtin_cpu_supports`
(or `__cpuid` under MSVC) says the CPU has the ISA. It compares each result
with the `_portable` function's, and prints which ISAs ran.

1. **ubuntu-24.04 x86-64, LLVM 17.** The four `_unix.S` are assembled. `nm`
   on the archive shows `llvm_blake3_hash_many_{sse2,sse41,avx2,avx512}` and
   the `compress_*` functions as defined (`T`). The hashes equal those of the
   same driver built with all four `BLAKE3_NO_*` defined. Together, a native
   run and a run under Intel SDE (`sde64 -spr --`, which emulates AVX-512)
   must report all four ISAs as run and matching.
2. **GCC 14 job.** Item 1 with `compiler = "gcc"`, and no `-mavx512vl`.
3. **macOS arm64.** No assembly is listed, the build passes, and the hashes
   match item 1. `cmod --target x86_64-apple-darwin build` assembles the
   `_unix.S` files, and where the runner has Rosetta 2 the driver prints the
   same hashes under it.
4. **MSVC job (windows-latest).** The four `.asm` files are assembled with
   ml64, and the hashes match. A second build with no changes reports whether
   it re-archived or relinked (open question 1). If the job cannot run the
   driver, unit tests check the ml64 command line instead.
5. **Flavour selection.** A cfg unit test evaluates the four blocks above
   for `x86_64-unknown-linux-gnu`, `x86_64-apple-darwin`, `x86_64-w64-mingw32`,
   `x86_64-pc-cygwin`, `x86_64-pc-windows-msvc` with `compiler = "clang"` and
   with `compiler = "msvc"`, `aarch64-apple-darwin` and
   `aarch64-unknown-linux-gnu`. Exactly one block matches each.
6. **Always reassembled, never cached.** On a second build with no changes,
   the `.S` units are assembled again, nothing is linked, and the binary's
   bytes are unchanged. After `cmod clean`, the C units come back from the
   cache and the assembly units are assembled. No cache entry holds an
   assembly object. `--dry-run` lists the assembly units with "assembly is
   reassembled on every build" and does not list the link.
7. **Unchanged keys.** A unit test pins the base cache key, the fingerprint,
   the flags hash and the scan key of a C unit and a C++ unit, in a package
   with feature defines, include directories and user `extra_flags`, to the
   values main computes, as fixed hex strings.
8. **`.s` and `-Werror`.** A package with `extra_flags = ["-Werror"]` and a
   `.s` unit builds in debug and release for `x86_64-unknown-linux-gnu`.
9. **Errors.** Each of these is an error naming the package and the pattern
   or file: a pattern matching no file (including one in a block that does
   not apply), a listed `.c` file, a `.asm` under Clang, a `.S` under MSVC,
   and ml64 missing next to cl.
10. **Discovery.** A `.S` file under `src/` that no pattern lists is not
    built and is named by `cmod check`. `cmod fmt`, `lint`, `tidy` and
    `migrate cmake` never see a listed `.S` file. A test binary links the
    package's assembly objects.
11. **Names.** A package with `src/foo.S` (listed) that imports a
    dependency's module `foo` builds, and the import counts as external.
12. **`compile_commands.json`.** Each entry's `arguments` equal the argv the
    build ran for that unit, captured from the backend in a test, including
    a `.c` unit, a `.S` unit, a `.s` unit and, under MSVC, a `.asm` unit.
13. **emit-cmake.** The exported `CMakeLists.txt` configures and builds with
    CMake 3.28+ and Ninja on ubuntu-24.04, for `llvm-blake3` (5 fails today)
    and for `llvm-blake3-asm`, and the second one's driver prints item 1's
    hashes.
