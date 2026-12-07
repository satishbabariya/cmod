# configure fixtures

Golden tests for `cmod_core::configure` (`tests/configure_golden.rs`).
Each test renders a template with a variable set and compares the result
byte for byte with what CMake's `configure_file` wrote for the same input.

| Template | Variable sets | Expected output |
|---|---|---|
| `abi-breaking.h.cmake` | `abi-breaking.on.toml`, `abi-breaking.off.toml` | `abi-breaking.on.h`, `abi-breaking.off.h` |
| `llvm-config.h.cmake` | `llvm-config.arm64-macos.toml`, `llvm-config.x86_64-linux.toml` | `llvm-config.arm64-macos.h`, `llvm-config.x86_64-linux.h` |
| `edge-cases.h.in` | `edge-cases.toml` | `edge-cases.h` |
| `crlf.h.in` (CRLF line endings) | `crlf.toml` | `crlf.h` |

## LLVM templates

`abi-breaking.h.cmake` and `llvm-config.h.cmake` are unmodified copies of
`llvm/include/llvm/Config/` from LLVM 19.1.7, commit
`cd708029e0b2869e80abe31ddb175f7c35361f90` of
<https://github.com/llvm/llvm-project>. They and the outputs generated from
them (`abi-breaking.*.h`, `llvm-config.*.h`) are licensed under the Apache
License v2.0 with LLVM Exceptions (`Apache-2.0 WITH LLVM-exception`), see
<https://llvm.org/LICENSE.txt>.

## How the expected outputs were made

The expected outputs were written by CMake 4.4.3, not by hand. For each row,
a throwaway `cmake -P` script set every variable from the `.toml` file, then
ran:

```cmake
configure_file(<template> <output> NEWLINE_STYLE UNIX)   # CRLF for crlf.h.in
```

Variables were passed the way cmod renders them: `true` and `false` as `1`
and `0`, integers in decimal, strings as they are. The TOML files define
exactly the variables each template references; the tests check that too.

The edge-case template stays within what cmod accepts. Constructs cmod
rejects on purpose (`${}`, `$ENV{}`, nested references, a directive without
a name, undefined variables) are covered by unit tests in
`src/configure.rs` instead.

`.gitattributes` marks this directory `-text` so that Git never converts
line endings here: `crlf.h.in` and `crlf.h` must keep CRLF and every other
file LF, on every platform.
