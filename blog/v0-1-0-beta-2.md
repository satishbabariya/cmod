---
title: "cmod 0.1.0-beta.2: cmod test does what its guide says"
version: "0.1.0-beta.2"
date: 2026-12-16
summary: "The second beta fixes cmod test. A [test] runner takes arguments, a timeout ends the whole test, and --coverage reports on every test. Tests whose names differ only by extension get their own binaries, and framework = \"gtest\" links with the googletest port. A vendored copy cmod cannot check is warned about."
---

`cmod test` is one of the 29 commands the beta promises ([ADR 0010](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0010-beta-exit-criteria.md)), and several of its documented settings did not work as documented. This release fixes them. Nothing here changes a `cmod.toml` or `cmod.lock` that 0.1.0-beta.1 accepted.

## Changes in behaviour

### `[test] runner` takes arguments

`runner = "valgrind --leak-check=full"` used to be taken as the name of one program, so a runner with options failed to start ([#252](https://github.com/satishbabariya/cmod/issues/252)). It is now split into words, without a shell, and a list is accepted too:

```toml
[test]
runner = ["valgrind", "--leak-check=full", "--error-exitcode=1"]
```

A string that names an existing file or a program on `PATH` as a whole, such as `"/opt/my tools/run"`, is still one program. `runner = ""` runs each test directly. A quote that is not closed is an error.

### A vendored copy cmod cannot check is warned about

`cmod vendor` writes `.cmod-checksum.json` next to every copy it makes. A directory under `vendor/` without one was made or changed by hand, and `cmod build` used it without a word ([#264](https://github.com/satishbabariya/cmod/issues/264)). `cmod verify` passed it too. `cmod build` and `cmod verify` now warn about such a copy, and about a vendored git checkout whose tracked files were changed. The warning names `cmod vendor --sync`. As the beta promises, these are warnings for now and become errors in a later release.

## What's fixed

### A timeout ends the whole test

cmod killed only the process it had started ([#259](https://github.com/satishbabariya/cmod/issues/259)). A test run under a runner that did not `exec` it kept running after its timeout was reported. The test and every process it started are now stopped and killed together (`taskkill /T` on Windows), and what the test wrote to stderr before the timeout is shown.

Two more problems with timeouts and output are fixed:

- **A test that prints a lot no longer looks timed out.** With a `timeout`, a test that wrote more than a pipe holds (about 64 KB) waited for a reader that came only after it exited.
- **A process a test leaves running no longer keeps `cmod test` waiting.** cmod takes what was written and goes on at most five seconds after the test exits.

### `--coverage` reports on every test

Tests wrote `default.profraw` into the directory cmod was started in, each over the last, while cmod looked for profiles elsewhere ([#260](https://github.com/satishbabariya/cmod/issues/260), [#251](https://github.com/satishbabariya/cmod/issues/251)). So it found none and printed no report, saying so only with `-v`. Now:

- each test writes its own profile to `build/<profile>/coverage/profiles/`, which is emptied at the start of the run;
- the report covers every test binary, not just the first;
- `llvm-profdata` and `llvm-cov` come from the compiler's own LLVM release;
- cmod warns when no profile was written.

The package's own sources are not yet compiled with coverage, so the report counts the test code ([#303](https://github.com/satishbabariya/cmod/issues/303)).

### Test names and GoogleTest

- `tests/check.cpp` and `tests/check.cc` were built as one binary, and one overwrote the other ([#261](https://github.com/satishbabariya/cmod/issues/261)). They now get a binary each. Other test names are unchanged.
- With the [cmod-ecosystem googletest port](https://github.com/cmod-ecosystem) as a dependency, `framework = "gtest"` added `-lgtest -lgtest_main -lpthread`, which name a system GoogleTest, so the link failed unless one was installed ([#265](https://github.com/satishbabariya/cmod/issues/265)). It now adds nothing in that case, and the port links as any dependency does.

### The schema reference loads

The example in [the `cmod.toml` reference](https://github.com/satishbabariya/cmod/blob/main/docs/rfc/rfc_unified_cmod_schema.md) used keys and values cmod refuses ([#250](https://github.com/satishbabariya/cmod/issues/250)). It is fixed, and a test now loads the whole example.

## Install

```bash
curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh -s -- --version v0.1.0-beta.2
```

The full list of changes is in the [changelog](/changelog).
