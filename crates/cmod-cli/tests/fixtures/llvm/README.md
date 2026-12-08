# LLVM fixtures

Slices of LLVM's `llvm/lib/Support`: the acceptance fixtures of ADR 0003
(conditional build settings and generated headers) and ADR 0005 (assembly
sources). Each builds only with a header cmod generates from LLVM's own
CMake template.

| Fixture | Generates | Selected by | Tests |
|---|---|---|---|
| `llvm-abibreak` | `llvm/Config/abi-breaking.h` | profile (`cfg(profile = "debug")`) | ADR 0003, acceptance 1 |
| `llvm-blake3` | `llvm/Config/llvm-config.h` | target (`cfg(target_arch = ...)`, `cfg(unix)`) | ADR 0003, acceptance 2 |
| `llvm-blake3-asm` | `llvm/Config/llvm-config.h` | target and compiler (`assembly` in `[target.*.build]`) | ADR 0005 |

The end-to-end tests (`tests/e2e_validation.rs`, groups 32 and 33) copy a
fixture to a temporary directory and build it there, so nothing is built
inside the repository. `tests/cli_integration.rs` renders each fixture's
header for several targets and profiles without building.

## Origin

Every file except the `cmod.toml` files, this README and
`llvm-blake3-asm/driver/` is an unmodified copy from
<https://github.com/llvm/llvm-project> at LLVM 19.1.7, commit
`cd708029e0b2869e80abe31ddb175f7c35361f90` (tag `llvmorg-19.1.7`):

| Here | In llvm-project |
|---|---|
| `llvm-abibreak/src/ABIBreak.cpp` | `llvm/lib/Support/ABIBreak.cpp` |
| `llvm-abibreak/include/llvm/Config/abi-breaking.h.cmake` | `llvm/include/llvm/Config/abi-breaking.h.cmake` |
| `llvm-blake3/src/*.c`, `llvm-blake3/src/*.h` | `llvm/lib/Support/BLAKE3/` |
| `llvm-blake3/LICENSE-BLAKE3` | `llvm/lib/Support/BLAKE3/LICENSE` |
| `llvm-blake3/include/llvm-c/blake3.h` | `llvm/include/llvm-c/blake3.h` |
| `llvm-blake3/include/llvm/Support/Compiler.h` | `llvm/include/llvm/Support/Compiler.h` |
| `llvm-blake3/include/llvm/Config/llvm-config.h.cmake` | `llvm/include/llvm/Config/llvm-config.h.cmake` |
| `llvm-blake3-asm/src/*.c`, `*.h`, `*.S`, `*.asm` | `llvm/lib/Support/BLAKE3/` |
| `llvm-blake3-asm/LICENSE-BLAKE3` | `llvm/lib/Support/BLAKE3/LICENSE` |
| `llvm-blake3-asm/include/` | as for `llvm-blake3/include/` |
| `LICENSE.TXT` | `llvm/LICENSE.TXT` |

`llvm-blake3-asm` holds the same C sources and headers as `llvm-blake3`, plus
the twelve assembly files of `BLAKE3/`: `blake3_{sse2,sse41,avx2,avx512}`
each as `_x86-64_unix.S`, `_x86-64_windows_gnu.S` and
`_x86-64_windows_msvc.asm`. Its `driver/` (`b3sum.c`, its `cmod.toml` and
`expected-hashes.txt`) was written for these tests.

The two templates are also in `crates/cmod-core/tests/fixtures/configure/`,
where the template engine is golden-tested against CMake.

## License

The LLVM files are licensed under the Apache License v2.0 with LLVM
Exceptions (`Apache-2.0 WITH LLVM-exception`); see `LICENSE.TXT` and
<https://llvm.org/LICENSE.txt>.

The BLAKE3 sources under `llvm-blake3/src/` and `llvm-blake3-asm/src/`
come from the BLAKE3 project by way of LLVM. They are released into the
public domain with CC0 1.0, or alternatively licensed under the Apache
License 2.0 (`CC0-1.0 OR Apache-2.0`); see `LICENSE-BLAKE3` in each.

## The manifests

`llvm-abibreak` sets `LLVM_ENABLE_ABI_BREAKING_CHECKS = false` in
`[configure]` and turns it on in a `cfg(profile = "debug")` block, as LLVM
ties it to `LLVM_ENABLE_ASSERTIONS`. The debug archive defines
`llvm::EnableABIBreakingChecks`, the release archive
`llvm::DisableABIBreakingChecks`.

`llvm-blake3` uses LLVM's no-assembler configuration on every target, as
ADR 0003 left it: the four x86 intrinsics files are excluded and the four
`BLAKE3_NO_*` macros defined, unconditionally, in `[build]`. What differs
per target is `llvm-config.h`: `LLVM_ON_UNIX` and
`HAVE_SYSEXITS_H` from `cfg(unix)`, the `LLVM_NATIVE_*` names from
`cfg(target_arch = "aarch64")` and `cfg(target_arch = "x86_64")`, and the
host and default triples from blocks for macOS and Linux on each. Every other
variable the template uses is in `[configure]`. There is no default for the
native target: on any other architecture, the build stops and names the
variables it lacks.

`llvm-blake3-asm` is `llvm-blake3` with LLVM's assembler configuration
(ADR 0005). Its `[build]` drops the `BLAKE3_NO_*` defines, and four
`[target.*.build]` blocks choose as `BLAKE3/CMakeLists.txt` does, by
compiler rather than platform ABI: the `BLAKE3_NO_*` defines off x86-64;
the `_windows_msvc.asm` files under `compiler = "msvc"` (LLVM's
`if (MSVC)`); the `_windows_gnu.S` files for any other compiler on Windows
or Cygwin, Clang for `x86_64-pc-windows-msvc` included; and the
`_unix.S` files everywhere else. It adds one configure block,
for Windows on x86-64, so the MSVC job can generate `llvm-config.h`.

`llvm-blake3-asm/driver` is a binary package that depends on it by path.
`b3sum.c` hashes BLAKE3's test input (byte `i` is `i % 251`) at 0, 1, 3,
1024, 1025 and 65536 bytes and prints the `hash` lines in
`expected-hashes.txt`, which a build without assembly produced. On x86-64
it also calls each `hash_many` and `compress_in_place` assembly function
the CPU supports (`__builtin_cpu_supports`, or `__cpuid` under MSVC) and
compares the result with the portable function's, printing an `isa` line
for each instruction set; it exits 1 on a mismatch.
