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
`ECOSYSTEM_COMPILER=gcc` switches the programs to GCC.

Abseil and protobuf link on macOS only with cmod 0.1.0-alpha.12 or later:
Abseil names CoreFoundation with `[build] frameworks` (ADR 0007), which
earlier versions ignore.
