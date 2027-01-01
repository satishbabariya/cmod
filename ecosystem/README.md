# Ecosystem check

One small program per [cmod-ecosystem](https://github.com/cmod-ecosystem)
port, used by `scripts/ecosystem-check.sh` and the `Ecosystem` workflow.

Each directory holds:

| File | What it is |
|---|---|
| `port` | The port's repository name under `github.com/cmod-ecosystem` |
| `main.cpp` | The program. It calls code compiled into the library, not only code in its headers, so a port that builds nothing useful fails |
| `expected.txt` | Lines the program's output must contain, each exactly |

For each program, the script:

1. creates a project with `cmod init`, as a new user would;
2. adds the port with `cmod add github.com/cmod-ecosystem/<port> --branch cmod-support`;
3. builds and runs the program, and compares its output;
4. checks that a second `--locked` build compiles and links nothing.

```sh
# Every program, with the ports from GitHub
scripts/ecosystem-check.sh target/debug/cmod

# Some of them
scripts/ecosystem-check.sh target/debug/cmod abseil protobuf

# A port change before it is merged: a branch of the ports...
ECOSYSTEM_BRANCH=my-fix scripts/ecosystem-check.sh target/debug/cmod abseil

# ...or local clones, as path dependencies (<dir>/<port>)
ECOSYSTEM_PORTS_DIR=~/src/ports scripts/ecosystem-check.sh target/debug/cmod abseil
```

It needs git, network access to github.com, and a Clang that builds C++20
modules (`CXX`, and `SCAN_DEPS` for `clang-scan-deps`).
`ECOSYSTEM_COMPILER=gcc` switches the programs to GCC, and
`ECOSYSTEM_COMPILER=msvc` to MSVC: run it from Git Bash inside a Visual
Studio developer environment, where `cl`, `link` and `lib` are on `PATH`.
The `Ecosystem` workflow runs every program on Linux x86-64 and arm64 (Clang 18), macOS
(LLVM Clang) and Windows (MSVC).

Abseil and protobuf link on macOS only with cmod 0.1.0-alpha.12 or later:
Abseil names CoreFoundation with `[build] frameworks` (ADR 0007), which
earlier versions ignore.

The spdlog program needs cmod 0.1.0-alpha.15 or later on every platform: it
fails unless spdlog's definitions reach it, so that it calls the compiled
library. With MSVC, all the programs need 0.1.0-alpha.15 or later, and the
maths program 0.1.0-alpha.16 or later (an import followed by a comment). fmt and spdlog
pass `/utf-8` and spdlog's definitions to their users with `public_flags`
and `public_defines` (ADR 0008), Abseil's archive is made through a
response file, and Catch2's `main()` comes from a library, which links as
a console program.
