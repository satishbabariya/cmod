# ADR 0005: Assembly sources and per-file compile flags

- Status: Proposed
- Date: 2026-12-08
- Issue: #22 (Tier 3)

## Context

ADR 0003 left two things out that a full port of LLVM's `Support` library
needs: assembly sources and per-file compile flags. LLVM's BLAKE3 hasher
needs the first on x86-64. BLAKE3's own build of the same sources needs the
second.

LLVM's `BLAKE3/CMakeLists.txt` (at the commit the fixtures use) builds
`blake3.c`, `blake3_dispatch.c`, `blake3_portable.c` and `blake3_neon.c`
everywhere, then adds assembly on x86-64 (lines 26-75):

| Toolchain | Files | Flags |
|---|---|---|
| MSVC | `blake3_{sse2,sse41,avx2,avx512}_x86-64_windows_msvc.asm`, `enable_language(ASM_MASM)` | none |
| MinGW, Cygwin | `blake3_*_x86-64_windows_gnu.S` | `-mavx512vl` on the avx512 file only |
| everything else | `blake3_*_x86-64_unix.S` | `-mavx512vl` on the avx512 file only |

On other architectures, or with `LLVM_DISABLE_ASSEMBLY_FILES`, it defines
`BLAKE3_NO_AVX512`, `BLAKE3_NO_AVX2`, `BLAKE3_NO_SSE41` and `BLAKE3_NO_SSE2`
(`disable_blake3_x86_simd`, lines 14-16). That is the configuration ADR 0003's
`llvm-blake3` fixture uses on every target, because cmod cannot build the
assembly.

The `-mavx512vl` flag is for "Clang before 7" (line 49). Clang 23 assembles
`blake3_avx512_x86-64_unix.S` without it (checked), so LLVM has no working
need for per-file flags on today's compilers. LLVM never compiles the four
intrinsics files (`blake3_{sse2,sse41,avx2,avx512}.c`) either. Upstream
BLAKE3 does, in its no-assembler configuration. BLAKE3 1.4.0's
`c/CMakeLists.txt` gives each intrinsics file its own flags (lines 120-123:
`-msse2`, `-msse4.1`, `-mavx2`, `-mavx512f -mavx512vl`) and gives
`blake3_dispatch.c` a define that no other file gets (line 134,
`BLAKE3_USE_NEON=1`). Its Rust `build.rs` (1.3.1, lines 169-211) compiles each
SIMD flavour as a separate `cc::Build` with its own flags. That is the case
this ADR treats as the per-file-flags fixture: the same sources LLVM ships,
built the way their authors build them without an assembler.

### What exists today

On main at 11b1b49:

- **Discovery.** `discover_sources` and `discover_sources_multi` keep files
  with the extensions `cppm ixx mpp cpp cc cxx c`
  (`crates/cmod-build/src/runner.rs:1859` and `:1905`). `.S`, `.s` and `.asm`
  are skipped without a message. `discover_build_sources` (runner.rs:1939)
  builds on `discover_sources_multi`. `cmod fmt` (`commands/fmt.rs:44`) and
  `cmod lint` (`commands/lint.rs:26`) call `discover_sources_multi` directly,
  so adding an extension to that list would also send assembly files to
  clang-format and clang-tidy.
- **Classification and scanning.** Every discovered file is read by
  `classify_source` (runner.rs:1989) and `extract_module_name`, and is scanned
  for imports (`build_module_graph` and `scan_imports`,
  `commands/build.rs:1272` and `:1481`). Clang's `scan_command`
  (`crates/cmod-build/src/compiler.rs:350-372`) has no C branch. A `.c` file
  is scanned with the C++ command line (`-std=c++NN`). A scan that fails
  falls back to reading the text (build.rs:1556-1558).
- **Compiling, per backend.** The trait methods take a source, its outputs
  and the BMIs (compiler.rs:36-50). Flags come from
  `BackendConfig::extra_flags` (compiler.rs:184), one list for the whole
  package.
  - Clang's `compile_implementation` (compiler.rs:446-500) has a C branch
    (452-472). It drops `-std=c++*` and `-fmodule*` and adds `-std=c17 -x c`.
  - GCC's `compile_implementation` (compiler.rs:824-845) has no C branch. It
    runs g++ with `-std=c++NN -fmodules-ts` and a module mapper. The GCC
    manual says g++ treats `.c` files as C++. I did not check this locally
    (no GCC 14 here).
  - MSVC's `implementation_args` (compiler.rs:1070-1088) runs
    `cl /std:c++NN /EHsc ... /c <source>`. cl picks the language from the
    extension. Not checked.
- **Fingerprint and keys.** `fingerprint()` covers the whole package
  (compiler.rs:554-570, 951, 1268). `flags_hash` is computed once per build
  (runner.rs:394-403) and stored in each `NodeState` (incremental.rs:53).
  `needs_rebuild` compares it (incremental.rs:374), so any flag change
  rebuilds every unit (section 3 below). The cache key's `flags` is
  `vec![self.backend.fingerprint()]` (runner.rs:629-638). `CacheKey::compute`
  hashes the source, the dependencies, the compiler, its version, the
  standard, the stdlib, the target and each `flags` entry, with no separators
  (`crates/cmod-cache/src/key.rs:13-34`).
- **No language in the key.** A `.c` file and a `.cpp` file with the same
  bytes have the same base key. They stay apart only because artifacts are
  stored and looked up by output file name (runner.rs:852), which the plan
  derives from the full source path, extension included (plan.rs:148-150).
  I checked: `src/a.c` and `src/a.cpp` holding the same
  `int f(void) { return sizeof('a'); }`, built with one cache, give `_f` and
  `__Z1fv`.
- **`compile_commands.json`** is not the command the build runs.
  `BuildPlan::compile_commands` (plan.rs:331-390) writes the backend's
  `common_flags` plus `-c -o`, for every backend and language. For a `.c` file
  it writes `clang++ -std=c++17 ...` while the build runs `-std=c17 -x c`
  (section 4).
- **emit-cmake** writes `project(<name> VERSION <v> LANGUAGES CXX)`
  (`commands/emit_cmake.rs:357`) and lists `.c` sources as plain sources. CMake
  then cannot pick a linker language for the `llvm-blake3` fixture
  (section 5). `add_compile_options(-fno-modules-reduced-bmi)`
  (emit_cmake.rs:376) and `target_compile_options` (emit_cmake.rs:469) reach
  every language CMake compiles.
- **Manifest.** `Build` does not deny unknown keys
  (`crates/cmod-core/src/manifest.rs:413-445`), so a `[[build.file]]` table is
  parsed and dropped. `TargetBuild` collects unknown keys, and loading
  rejects them (manifest.rs:263-283, 957-970), so the same table in a target
  block is an error (section 6).
- **Distributed builds** send the source and the expected outputs. The
  command is left empty for the worker's own backend to fill in
  (`crates/cmod-build/src/distributed.rs:747-759`).

## Fixtures

No new files in the repository. The script copies ADR 0003's acceptance
fixture, `crates/cmod-cli/tests/fixtures/llvm/llvm-blake3` (LLVM 19.1.7,
`cd708029e0b2869e80abe31ddb175f7c35361f90`), and fetches the four
`blake3_*_x86-64_unix.S` from that same commit. It also writes a driver,
`src/b3sum.c`, and makes the package a binary. The driver hashes `"abc"` and
64 KiB. The 64 KiB input is 64 chunks, so it reaches `hash_many`, not only
`compress_in_place`. It prints the first 8 bytes of each hash.

| Directory | Sources | Configuration |
|---|---|---|
| `blake3-asm` | the fixture plus the four `_unix.S` | 1a: as the fixture, 1b: LLVM's x86-64 assembler configuration |
| `blake3-intrin` | the fixture with the four intrinsics files not excluded | BLAKE3's no-assembler x86-64 configuration |
| `emit` | the fixture as it is | `cmod emit-cmake` |
| `blake3-table` | as `blake3-intrin`, plus a `[[build.file]]` table | the syntax section 3 of the Decision proposes |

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
set_flags() {   # extra_flags = $1 in [build]
  awk -v f="$1" '/^extra_flags = /{next} {print}
    /^include_dirs = \["include"\]$/ {print "extra_flags = " f}' \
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
by_hand() {     # by_hand <profile flags> <gen dir> <file:flags>...: clang, one call per file
  opts=$1 gen=$2; shift 2; rm -rf hand; mkdir hand
  for spec in "$@"; do
    f=${spec%%:*} fl=${spec#*:}
    # shellcheck disable=SC2086
    clang --target="$X86" $opts -std=c17 -Iinclude -I"$gen" $fl -c "src/$f" -o "hand/$f.o" || exit 1
  done
  clang --target="$X86" hand/*.o -o hand/b3sum && $RUN_X86 ./hand/b3sum
}
COMMON="b3sum.c: blake3.c: blake3_dispatch.c: blake3_portable.c: blake3_neon.c:"

echo "== 1. assembly sources are not built"
b3sum blake3-asm
for v in sse2 sse41 avx2 avx512; do
  fetch lib/Support/BLAKE3/blake3_${v}_x86-64_unix.S src/blake3_${v}_x86-64_unix.S
done
echo "-- 1a. host (arm64), the fixture's no-assembler configuration"
cmod build -j 1; echo "exit=$?"
./build/debug/llvm-blake3
echo "-- 1b. x86-64, LLVM's assembler configuration (no BLAKE3_NO_* defines)"
no_simd_defines
cmod --target "$X86" build -j 1; echo "exit=$?"
echo "-- 1c. the same sources by hand, .S files through the clang driver"
# shellcheck disable=SC2086
by_hand "-g -O0" build/debug/gen/include $COMMON \
  blake3_sse2_x86-64_unix.S: blake3_sse41_x86-64_unix.S: \
  blake3_avx2_x86-64_unix.S: blake3_avx512_x86-64_unix.S:-mavx512vl
echo "exit=$?"
cd ..

echo "== 2. the intrinsics files need flags of their own"
b3sum blake3-intrin
no_simd_defines
edit '/^exclude = /d'
echo "-- 2a. no flags"
cmod --target "$X86" build -j 1 2>&1 | grep -E '^error|error:' | head -2
echo "-- 2b. their flags for the whole package, release"
set_flags '["-msse4.1", "-mavx2", "-mavx512f", "-mavx512vl"]'
cmod --target "$X86" build --release -j 1 2>&1 | grep -E 'Summary|^error'
for o in build/release/obj/*.o; do
  printf '%5d zmm %5d ymm  %s\n' "$(llvm-objdump -d "$o" | grep -c '%zmm')" \
    "$(llvm-objdump -d "$o" | grep -c '%ymm')" "${o##*_src_}"
done
$RUN_X86 ./build/release/llvm-blake3; echo "exit=$?"
echo "-- 2c. the same sources by hand, each flag on its own file"
# shellcheck disable=SC2086
by_hand "-O2 -DNDEBUG" build/release/gen/include $COMMON \
  blake3_sse2.c:-msse2 blake3_sse41.c:-msse4.1 blake3_avx2.c:-mavx2 \
  "blake3_avx512.c:-mavx512f -mavx512vl"
echo "exit=$?"
echo "-- 3. a flag added for one file rebuilds every file"
set_flags '["-msse4.1", "-mavx2", "-mavx512f", "-mavx512vl", "-DONLY_FOR_SSE41"]'
cmod --target "$X86" build --release --dry-run 2>&1 | grep -E '^rebuild|would run'
echo "-- 4. compile_commands.json for a .c file"
cmod --target "$X86" compile-commands -q
python3 -c 'import json; print(" ".join(next(e["arguments"] for e in json.load(open("compile_commands.json")) if e["file"].endswith("/blake3_sse41.c"))))'
cd ..

echo "== 5. emit-cmake with .c sources (the fixture as it is)"
cp -R "$FIX" emit && cd emit || exit 2
cmod emit-cmake -q 2>/dev/null
grep -E '^project' CMakeLists.txt
cmake -S . -B cmake-build -G Ninja -DCMAKE_CXX_COMPILER="$(command -v clang++)" 2>&1 \
  | grep -E 'Error|error'
cd ..

echo "== 6. a per-file table: ignored in [build], rejected in a target block"
b3sum blake3-table
no_simd_defines
edit '/^exclude = /d'
cat >> cmod.toml <<'TOML'

[[build.file]]
glob = "src/blake3_avx2.c"
flags = ["-mavx2"]
TOML
cmod --target "$X86" build -j 1 2>&1 | grep -E '^error'
edit 's/^\[\[build.file\]\]$/[[target."cfg(unix)".build.file]]/'
cmod --target "$X86" build -j 1; echo "exit=$?"
```

On main at 11b1b49, macOS arm64, Homebrew clang 23.1.0, CMake 4.4.3, with cmod
built from that commit (`cargo build --release`) and an empty cache (`HOME`
pointed at an empty directory). The x86-64 binaries run under Rosetta 2.
Paths are shortened to `./`, and object names lose the scratch-directory
prefix cmod puts in them.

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
     Summary 5 modules (5 compiled), 1.0s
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
== 2. the intrinsics files need flags of their own
-- 2a. no flags
./blake3-intrin/src/blake3_avx2.c:20:42: error: always_inline function '_mm256_set1_epi32' requires target feature 'avx', but would be inlined into function 'set1' that is compiled without support for 'avx'
./blake3-intrin/src/blake3_avx2.c:20:42: error: AVX vector return of type '__m256i' (vector of 4 'long long' values) without 'avx' enabled changes the ABI
-- 2b. their flags for the whole package, release
     Summary 9 modules (9 compiled), 1.9s
   14 zmm    31 ymm  b3sum_c.o
    0 zmm   959 ymm  blake3_avx2_c.o
 1002 zmm  1026 ymm  blake3_avx512_c.o
   89 zmm   136 ymm  blake3_c.o
    0 zmm     0 ymm  blake3_dispatch_c.o
    0 zmm     0 ymm  blake3_neon_c.o
    8 zmm    13 ymm  blake3_portable_c.o
    0 zmm     6 ymm  blake3_sse2_c.o
    0 zmm    12 ymm  blake3_sse41_c.o
repro.sh: line 86: 52627 Illegal instruction: 4  $RUN_X86 ./build/release/llvm-blake3
exit=132
-- 2c. the same sources by hand, each flag on its own file
6437b3ac38465133 (3 bytes)
68d647e619a930e7 (65536 bytes)
exit=0
-- 3. a flag added for one file rebuilds every file
rebuild     b3sum (src/b3sum.c): compiler flags changed
rebuild     blake3 (src/blake3.c): compiler flags changed
rebuild     blake3_avx2 (src/blake3_avx2.c): compiler flags changed
rebuild     blake3_avx512 (src/blake3_avx512.c): compiler flags changed
rebuild     blake3_dispatch (src/blake3_dispatch.c): compiler flags changed
rebuild     blake3_neon (src/blake3_neon.c): compiler flags changed
rebuild     blake3_portable (src/blake3_portable.c): compiler flags changed
rebuild     blake3_sse2 (src/blake3_sse2.c): compiler flags changed
rebuild     blake3_sse41 (src/blake3_sse41.c): compiler flags changed
rebuild     link build/release/llvm-blake3: link inputs changed
10 of 10 build steps would run
-- 4. compile_commands.json for a .c file
/opt/homebrew/opt/llvm/bin/clang++ -std=c++17 --target=x86_64-apple-darwin -g -O0 -I./blake3-intrin/build/debug/gen/include -I./blake3-intrin/include -msse4.1 -mavx2 -mavx512f -mavx512vl -DONLY_FOR_SSE41 -c -o ./blake3-intrin/build/debug/obj/blake3-intrin_src_blake3_sse41_c.o ./blake3-intrin/src/blake3_sse41.c
== 5. emit-cmake with .c sources (the fixture as it is)
project(llvm-blake3 VERSION 19.1.7 LANGUAGES CXX)
CMake Error: CMake can not determine linker language for target: llvm-blake3
== 6. a per-file table: ignored in [build], rejected in a target block
error: build failed: failed to compile: ./blake3-table/src/blake3_avx2.c
error: invalid manifest: ./blake3-table/cmod.toml: [target.'cfg(unix)'.build]: `file` cannot be set in a target build block; it may only add to `sources`, `exclude`, `include_dirs`, `extra_flags` (set `file` in [build])
exit=1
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
   same files by hand, passing each `.S` to the clang driver. It prints the
   same hashes as the arm64 NEON build in 1a.
2. **Per-file flags cannot be expressed, and package-wide flags are wrong.**
   Without flags, the intrinsics files do not compile (2a). With the four
   files' flags for the whole package (2b), `blake3.c` gets 89 instructions
   that use AVX-512 `zmm` registers, `blake3_portable.c` gets 8, and the
   driver gets 14. Those files run on every CPU.
   `blake3_dispatch.c` picks an implementation at run time with `cpuid`
   (`get_cpu_features`, `blake3_dispatch.c:86`). That only works if no other
   file uses the instructions. Rosetta 2 offers no AVX (under it,
   `sysctl machdep.cpu.features` lists none), and the binary dies with
   SIGILL (exit 132). On an x86-64 CI machine that has AVX-512, the same
   binary passes. That is what makes the bug easy to ship. 2c gives each
   file its own flags, by hand, and prints the right hashes under Rosetta.
3. **The flags are keyed per package.** Adding one flag meant for one file
   marks all nine units and the link for rebuild.
4. **`compile_commands.json` does not show what the build ran.** For
   `blake3_sse41.c` it lists `clang++ -std=c++17` and no `-x c`. The build
   compiles it with `-std=c17 -x c`. A per-file flag added to the build but
   not to this database would make clangd disagree with the compiler.
5. **emit-cmake cannot export C sources today**, never mind assembly. CMake
   stops at `can not determine linker language`.
6. **A per-file table is silently dropped in `[build]`.** Here the drop is
   loud, because the dropped `-mavx2` was needed to compile. A dropped `-D` or
   `-O3` would be silent. In a target block, the same table is rejected
   (`TARGET_BUILD_KEYS`).

## Decision

### 1. Source languages are decided by extension

| Extension | Language | Clang, GCC | MSVC |
|---|---|---|---|
| `.cppm` `.ixx` `.mpp` `.cpp` `.cc` `.cxx` | C++ | as today | as today |
| `.c` | C | as today | as today |
| `.S` | assembly, preprocessed | driver, `-x assembler-with-cpp` | error |
| `.s` | assembly | driver, `-x assembler` | error |
| `.asm` | MASM | error | `ml64.exe` or `ml.exe` |

- One function in `cmod-build`, `source_language(path)`, decides this.
  Discovery, the plan, the backends, `compile_commands.json` and emit-cmake
  all call it. The extension lists at runner.rs:1859 and :1905 go away.
- `discover_build_sources` returns all five kinds, each with its language.
  `cmod fmt`, `lint`, `tidy`, `check`, `status`, `verify`, `graph` and the LSP
  read only C and C++. They classify sources or hand them to clang-format and
  clang-tidy, and assembly is neither.
- A `.asm` file under Clang or GCC, and a `.S` or `.s` file under MSVC, is an
  error that names the file. The error says to exclude it with a target block
  (`[target.'cfg(target_env = "msvc")'.build]`, `cfg(compiler = "msvc")`, or
  the inverse). It is not skipped: a silently missing object is 1b.
- Assembly units are never classified, read for module declarations, or
  scanned. Each is an object node with no imports, named after its file stem
  like a non-module unit. C units are not scanned either. C has no `import`,
  and today they are scanned with the C++ command line.

### 2. How assembly is built

**Clang and GCC.** Assembly goes through the backend's own driver
(`clang_path`, `gxx_path`). It gets the flags a C unit gets today: the
backend's common flags without `-std=*`, `-stdlib=*`, `-fmodule*` and
`-fmodules-ts`. That is the filter at compiler.rs:463-469 plus `-stdlib=`.
After those come `-x assembler-with-cpp` or `-x assembler`, the unit's
per-file flags (section 3), `-MD -MF` for `.S`, and `-c -o <obj> <src>`.

- The package's include directories, its generated include directory
  (ADR 0003) and its `extra_flags` reach `.S` files, because their `#include`s
  and `#if`s need them. CMake does the same. With CMake 4.4.3, the emitted
  `target_compile_options` and `target_include_directories` reached the `.S`
  compile.
- `--target` and `--sysroot` reach the driver, so a cross build assembles for
  its target. 1c is exactly that command.
- The driver accepts LTO flags for assembly and ignores them. The object is
  native and links into an LTO build.

**MSVC.** A `.asm` file is assembled by the MASM assembler next to `cl.exe`,
found the way `link.exe` and `lib.exe` are (`sibling_tool`,
compiler.rs:1098). That is `ml64.exe` in an x64 toolchain directory and
`ml.exe` in an x86 one. If neither is there, the build fails and names the
directory. ARM64 (`armasm64`, a different syntax) is out of scope and also an
error. The command is
`ml64 /nologo /c /Fo<obj> [/Zi in debug] /I<dir>... <per-file flags> /Ta<src>`.
The package's `extra_flags` are cl options and are not passed.

**Headers (ADR 0004).** For `.S` files, the preprocessor's depfile lists
the `#include`d files. For `blake3_avx512_x86-64_unix.S` it lists
`llvm_blake3_prefix.h`. Assembler-level includes (`.include` and `.incbin`
in GNU syntax, `INCLUDE` in MASM) are in no depfile. I checked:
`clang -c u.s -MD` with `.include "inc.s"` lists `u.s` and not `inc.s`, and
with `-x assembler` clang writes no depfile at all. ml64 has no
`/sourceDependencies`. So:

- If a unit's text contains `.include` or `.incbin` (GNU), or the word
  `include` in any case (MASM), its header list is unknown. It is never
  cached and is rebuilt on every build, by ADR 0004's rule.
- Otherwise the header list is the depfile's (`.S`), or empty (`.s`, `.asm`).
- The check is a plain substring search, comments included. It can only make
  a unit uncacheable, never wrongly cached. It does not build a header list,
  which ADR 0004 leaves to the compiler. It only decides whether the
  compiler's list is complete.
- The BLAKE3 files I checked (the `sse2` and `avx512` files of each of the
  three flavours) contain neither. The MASM files do not include
  `llvm_blake3_prefix.h`. They spell out the `llvm_` names.

### 3. Per-file flags: `[[build.file]]`

```toml
[[build.file]]
glob = "src/blake3_avx512.c"
flags = ["-mavx512f", "-mavx512vl"]

[[target.'cfg(all(target_arch = "x86_64", unix))'.build.file]]
glob = "blake3_avx512_x86-64_unix.S"
flags = ["-mavx512vl"]
```

- `glob` is one pattern with the syntax `exclude` uses. It is matched against
  the path relative to the package root, with `/` separators. A pattern
  without a `/` matches the file name in any source directory, as `exclude`
  patterns do.
- `flags` are passed verbatim, after the package's flags, so a later flag can
  override a package one (`-O3`, `-Wno-...` for one file). They are not parsed
  or deduplicated.
- The entry allows only `glob` and `flags`. Any other key is an error.
- An entry can sit in a target block, as
  `[[target.'cfg(...)'.build.file]]`. `file` joins `TARGET_BUILD_KEYS`
  (manifest.rs:283).
- **Order.** The base `[[build.file]]` entries come first, in file order.
  Then come the matching blocks' entries: blocks in key order (ADR 0003's
  order), entries in file order within each block. Every entry that matches a
  unit applies. Flags are opaque, so cmod does not look for conflicts.
  `-mavx2` followed by `-mno-avx2` is the compiler's to resolve, as in CMake.
- **An entry that matches no file is an error**, raised when the build starts
  and naming the entry. It is checked against every context's sources
  (`discover_all_sources`). A typo fails everywhere, and an entry for a file
  that only one platform builds does not fail on the others.
- **An entry that matches a module interface or partition is an error** that
  names the unit. A BMI is built once, and every importer must be compatible
  with the flags it was built with. Per-file flags on interfaces need their
  own design. Implementation units, non-module C++ units, C units and
  assembly may have per-file flags.
- Package-wide settings stay where they are: `[build] extra_flags` and
  `[target.*.build] extra_flags`. There are no per-file `include_dirs`;
  `-I` in `flags` covers that.

An array of tables, not a table keyed by glob (`[build.files."src/*.c"]`).
TOML tables are read into a sorted map, so the author could not control the
order. Order matters when two entries match one file, and the same glob may
appear in the base table and in a block.

### 4. Fingerprints, cache keys and rebuilds

A unit's **file component** exists only if the unit is assembly or has
per-file flags:

```
"\0cmod-unit-v1\0" + language + ("\0" + flag)*
```

- **Cache key.** `CacheKeyInputs::flags` stays `[fingerprint]` for a unit
  with no file component, which is byte-for-byte what main hashes. It becomes
  `[fingerprint, component]` for a unit with one. `CacheKey`,
  `CacheKeyInputs`, `compute` and the cache layout do not change.
  `compute` joins `flags` with no separator (key.rs:28-30). The leading NUL
  keeps the component from reading as fingerprint text, and the fingerprint
  has no NUL.
- **Build state.** `NodeState` gains `file_flags_hash: Option<String>`,
  omitted when `None`. `needs_rebuild` checks the package hash first
  (`FlagsChanged`, as today), then this one. A change gives the new reason
  `FileFlagsChanged`, shown as "flags for this file changed". A unit without
  per-file flags has `None` on both sides, so old state files stay valid.
- **Scans.** A C++ unit's per-file flags go on its scan command, because a
  `-D` can change which `import`s count. So they are part of the `SourceScan`
  key (build.rs:1396). A unit without per-file flags keeps its scan key.
- **Link.** Per-file flags do not enter the link key. The objects do.
- **Plan.** `BuildNode` gains `flags` (the resolved per-file flags). `cmod
  plan` JSON omits it when it is empty.

So changing one entry rebuilds the units it matches and the link, and
nothing else. A package with no `[[build.file]]` entries and no assembly
keeps its cache keys, its build state and its scan keys.

No language is added to C and C++ keys. `.c` and `.cpp` units stay apart
through their artifact names (Context). A language field in every key would
change every key in every cache. There is one trap: if GCC is ever changed to
compile `.c` as C (see Not done), its C units must get a file component at the
same time. Otherwise the C++ objects already in caches come back for the new
C compile under unchanged keys.

### 5. `compile_commands.json`, emit-cmake, dry runs

- **One argument builder per unit.** `CompilerBackend` gains a method that
  returns the full command for a unit: language, package flags, per-file
  flags, BMIs and outputs. The build runs it. `compile_commands.json` writes
  its argv, and the scan derives from it. The database then matches the
  build: `.c` units show `-x c -std=c17` (fixing section 4), assembly shows
  its driver line, and MASM shows its ml64 line.
- **emit-cmake.** `LANGUAGES` gets `C` when any package has a C unit (fixing
  section 5), `ASM` for `.S` and `.s`, and `ASM_MASM` for `.asm`.
  - Each per-file entry becomes
    `set_source_files_properties(<file> PROPERTIES COMPILE_OPTIONS "<a>;<b>")`.
    Source properties are scoped to a directory. emit-cmake writes a single
    `CMakeLists.txt`, so that scope is the whole export.
  - `add_compile_options(-fno-modules-reduced-bmi)` becomes
    `$<$<COMPILE_LANGUAGE:CXX>:...>`.
  - For a package with `.asm` units, `target_compile_options` is wrapped in
    `$<$<COMPILE_LANGUAGE:C,CXX>:...>`, so cl options do not reach ml64.
  - Entries in target blocks are written as they apply to the export's
    context, under the warning emit-cmake already prints for target blocks
    (emit_cmake.rs:186-193).
  - I checked the shape by hand. On the emitted `llvm-blake3` file,
    `LANGUAGES C CXX ASM` plus the property on
    `blake3_avx512_x86-64_unix.S` configured with CMake 4.4.3, and that file
    compiled with `-mavx512vl`.
- **Dry runs and explain.** `cmod build --dry-run` reports
  `FileFlagsChanged`. `cmod build --verbose` lists each entry and the files
  it matched. `cmod explain <unit>` prints the unit's language and per-file
  flags.
- **Distributed builds.** A unit with per-file flags or assembly is always
  compiled locally. `RemoteTask` carries no command (distributed.rs:751), so
  a worker would build it without its flags.

### 6. What other tools do

- **CMake** has source properties (`COMPILE_OPTIONS`, `COMPILE_DEFINITIONS`,
  `COMPILE_FLAGS`, all scoped to a directory). It enables `ASM`, `ASM_MASM`
  and `ASM_NASM` per project. Both LLVM and BLAKE3 use these. This ADR is the
  same model, written in the manifest. `cmod migrate cmake` could later turn
  `set_source_files_properties` into `[[build.file]]` entries. That is not
  part of this ADR.
- **Cargo with the `cc` crate** has no per-file flags in `Cargo.toml`. A
  `build.rs` makes one `cc::Build` per flag set and compiles each into its own
  archive (BLAKE3's `build.rs`). `cc` assembles `.S` through the C compiler
  and `.asm` with ml64. This means running a build script, and ADR 0003 left
  running programs to a separate ADR.
- **Bazel** sets `copts` per `cc_library`, not per file. A BLAKE3-style
  build needs one library per flag set. `--per_file_copt` exists, but it is a
  command-line option, not part of the `BUILD` file.

The group model (Cargo, Bazel) gives each flag set its own artifact. A cmod
package is one artifact. Per-file entries get the same result without new
artifacts.

### Not done

- NASM or yasm sources, MSVC on ARM64 (`armasm64`), and Intel-syntax `.asm`
  under GCC. A `.S` file can use `.intel_syntax`, as BLAKE3's
  `windows_gnu.S` files do.
- A language override (a `.c` compiled as C++, a `.s` preprocessed) and a C
  standard setting. `-std=c17` stays fixed.
- GCC compiling `.c` as C++ (compiler.rs:824-845) is left as it is; see the
  trap in section 4.
- Per-file flags on module interfaces and partitions.
- Running generators such as `llvm-tblgen`, which gets its own ADR.

## Consequences

- **Packages with assembly files start assembling them.** A `.S` or `.s`
  file under a source directory used to be ignored. Now it is built. An
  unguarded file for another architecture fails to assemble or adds
  duplicate symbols, and the remedy is an `exclude`. In cmod-ecosystem, no
  port's `cmod-support` branch has an assembly file under its source
  directories (checked 2026-12-08 through the GitHub API). folly has ten
  `.S` files under `folly/`, which its manifest does not name. Its sources
  are the default `src`, which does not exist.
- **New errors.** A `.asm` file under Clang or GCC, a `.S` or `.s` file under
  MSVC, an entry that matches nothing, and an entry on an interface all stop
  the build. A source tree like BLAKE3's, which keeps all three flavours in
  one directory, needs target-block excludes (see Acceptance).
- **Older cmod silently ignores `[[build.file]]` in `[build]`** (section 6).
  It is loud only when the dropped flag was needed to compile. A dropped `-D`
  or `-O` builds and is wrong. In a target block, cmod with ADR 0003 rejects
  the entry. 0.1.0-alpha.9 and earlier ignore every `[target.*.build]` block
  (CHANGELOG), so they drop it silently too. Older cmod also ignores assembly
  files. The failure shows at link time (1b), or not at all when nothing
  references their symbols. As in ADR 0003, I have no fix short of a
  minimum-cmod-version field, which older cmod would also ignore.
- **Assembly that uses assembler-level includes is never cached.** It is
  rebuilt on every build (section 2).
- **MSVC needs ml64 or ml next to cl.** I have not checked that both ship in
  every VS 2022 layout cmod supports.
- **Keys.** Units with no file component keep their keys: every unit of
  every package that uses neither per-file entries nor assembly, which today
  means all the cmod-ecosystem ports. Units with entries get new keys once.
  The lockfile, SBOM and signing do not change.
- **Rebuilds are per unit for per-file flags.** A package-wide flag change
  still rebuilds every unit, as today.
- **`compile_commands.json` changes for C units.** It now shows what the
  build runs. **emit-cmake output changes**: `LANGUAGES C CXX` for packages
  with C, and a generator expression around `add_compile_options`.
- **`cmod plan` JSON** gains `flags` on units that have per-file flags.
- **C units are no longer scanned.** Their scan-state entries go away on the
  first build after upgrading. Their objects do not rebuild, because the scan
  is not part of a unit's key.

## Acceptance for the implementation

Once this is accepted, the implementation is done when the following pass.
The fixture is `llvm-blake3-asm`: ADR 0003's `llvm-blake3` plus the twelve
assembly files of LLVM's `BLAKE3/` at the same commit (four `_unix.S`, four
`_windows_gnu.S`, four `_windows_msvc.asm`) and a driver like `b3sum.c` that
also hashes 0, 1024 and 1025 bytes. Its `[build]` and `[configure]` are
`llvm-blake3`'s, without the unconditional `BLAKE3_NO_*` defines. Then:

```toml
[target.'cfg(not(target_arch = "x86_64"))'.build]
exclude = ["*_x86-64_*"]
extra_flags = ["-DBLAKE3_NO_AVX512", "-DBLAKE3_NO_AVX2",
               "-DBLAKE3_NO_SSE41", "-DBLAKE3_NO_SSE2"]

[target.'cfg(all(target_arch = "x86_64", unix))'.build]
exclude = ["*_windows_gnu.S", "*_windows_msvc.asm"]

[target.'cfg(all(target_arch = "x86_64", windows, target_env = "gnu"))'.build]
exclude = ["*_unix.S", "*_windows_msvc.asm"]

[target.'cfg(all(target_arch = "x86_64", target_env = "msvc"))'.build]
exclude = ["*_unix.S", "*_windows_gnu.S"]

[[target.'cfg(all(target_arch = "x86_64", unix))'.build.file]]
glob = "blake3_avx512_x86-64_unix.S"
flags = ["-mavx512vl"]
```

1. **ubuntu-24.04 x86-64, LLVM 17.** The four `_unix.S` are assembled.
   `nm` on the archive shows `llvm_blake3_hash_many_{sse2,sse41,avx2,avx512}`
   and the `compress_*` functions as defined (`T`). The driver's hashes for
   0, 3, 1024, 1025 and 65536 bytes equal those of the same driver built
   with all four `BLAKE3_NO_*` defined. No AVX-512 hardware is needed, since
   dispatch uses `cpuid`.
2. **GCC 14 job.** Item 1 with `compiler = "gcc"`.
3. **macOS arm64.** The `.S` files are excluded, the build passes, and the
   hashes match item 1. `cmod --target x86_64-apple-darwin build` assembles
   them, and where the runner has Rosetta 2 the driver prints the same hashes
   under it.
4. **MSVC job (windows-latest).** The four `.asm` files are assembled with
   ml64, and the hashes match. If the job cannot run the driver, unit tests
   check the ml64 command line instead.
5. **Per-file flags.** A second fixture, BLAKE3's no-assembler x86-64
   configuration (the reproduction's `blake3-intrin`), builds in release
   with each intrinsics file's flags in its own `[[build.file]]` entry and none
   package-wide. `llvm-objdump -d` finds no `zmm` or `ymm` register in the
   objects of `b3sum.c`, `blake3.c`, `blake3_portable.c` and
   `blake3_dispatch.c`. The hashes match. Under Rosetta 2 it exits 0 (2b
   exits 132 today).
6. **Rebuilds.** Changing one entry's flags makes `--dry-run` list exactly
   that unit ("flags for this file changed") and the link, 2 of 10 steps. The
   build then compiles one unit.
7. **Unchanged keys.** A unit test pins the base cache key, the flags hash and
   the scan key of a unit with no file component to the values main
   computes, as fixed hex strings.
8. **Errors.** Each of these is an error naming the entry or the file: an
   entry matching no file, an entry matching an interface unit, a `.asm`
   under Clang, and a `.S` under MSVC.
9. **`compile_commands.json`.** Each entry's `arguments` equal the argv the
   build ran for that unit, captured from the backend in a test, including a
   `.c` unit, a `.S` unit and a unit with per-file flags.
10. **emit-cmake.** The exported `CMakeLists.txt` configures and builds with
    CMake 3.28+ and Ninja on ubuntu-24.04, for `llvm-blake3` (section 5 fails
    today) and for `llvm-blake3-asm`.
11. **Assembly headers.** A `.S` unit without assembler-level includes is
    "up-to-date" on the second build, and is restored from the cache after
    `cmod clean`. A `.s` unit with `.include` is rebuilt on every build and
    is never stored.
