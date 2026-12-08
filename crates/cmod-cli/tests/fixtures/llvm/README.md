# LLVM fixtures

Two slices of LLVM's `llvm/lib/Support`, the acceptance fixtures of ADR 0003
(conditional build settings and generated headers). Each builds only with a
header cmod generates from LLVM's own CMake template.

| Fixture | Generates | Selected by | Tests |
|---|---|---|---|
| `llvm-abibreak` | `llvm/Config/abi-breaking.h` | profile (`cfg(profile = "debug")`) | acceptance 1 |
| `llvm-blake3` | `llvm/Config/llvm-config.h` | target (`cfg(target_arch = ...)`, `cfg(unix)`) | acceptance 2 |

The end-to-end tests (`tests/e2e_validation.rs`, group 32) copy a fixture to
a temporary directory and build it there, so nothing is built inside the
repository. `tests/cli_integration.rs` renders each fixture's header for
several targets and profiles without building.

## Origin

Every file except `cmod.toml` and this README is an unmodified copy from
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
| `LICENSE.TXT` | `llvm/LICENSE.TXT` |

The two templates are also in `crates/cmod-core/tests/fixtures/configure/`,
where the template engine is golden-tested against CMake.

## License

The LLVM files are licensed under the Apache License v2.0 with LLVM
Exceptions (`Apache-2.0 WITH LLVM-exception`); see `LICENSE.TXT` and
<https://llvm.org/LICENSE.txt>.

The BLAKE3 sources under `llvm-blake3/src/` come from the BLAKE3 project by
way of LLVM. They are released into the public domain with CC0 1.0, or
alternatively licensed under the Apache License 2.0 (`CC0-1.0 OR
Apache-2.0`); see `llvm-blake3/LICENSE-BLAKE3`.

## The manifests

`llvm-abibreak` sets `LLVM_ENABLE_ABI_BREAKING_CHECKS = false` in
`[configure]` and turns it on in a `cfg(profile = "debug")` block, as LLVM
ties it to `LLVM_ENABLE_ASSERTIONS`. The debug archive defines
`llvm::EnableABIBreakingChecks`, the release archive
`llvm::DisableABIBreakingChecks`.

`llvm-blake3` uses LLVM's no-assembler configuration on every target, since
cmod does not build assembly sources: the four x86 intrinsics files are
excluded and the four `BLAKE3_NO_*` macros defined, unconditionally, in
`[build]`. What differs per target is `llvm-config.h`: `LLVM_ON_UNIX` and
`HAVE_SYSEXITS_H` from `cfg(unix)`, the `LLVM_NATIVE_*` names from
`cfg(target_arch = "aarch64")` and `cfg(target_arch = "x86_64")`, and the
host and default triples from blocks for macOS and Linux on each. Every other
variable the template uses is in `[configure]`. There is no default for the
native target: on any other architecture, the build stops and names the
variables it lacks.
