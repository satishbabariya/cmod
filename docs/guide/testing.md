# Testing Guide

Complete guide to discovering, building, running, and reporting tests with cmod.

## Overview

cmod treats testing as a first-class workflow. The `cmod test` command discovers test source files via glob patterns, compiles each into a standalone executable, runs them, and reports results. Tests can import the project module just like any other consumer.

**Execution model:**

1. Resolve dependencies, `[dev-dependencies]` included (see [Dev-Dependencies](#dev-dependencies)).
2. Build the project module and its dependencies, then its `[dev-dependencies]`, for the tests only.
3. Discover test sources under `tests/` matching `[test].test_patterns` (minus `[test].exclude_patterns`).
4. Compile each test source into a separate binary, linking against the project module (in parallel when `--jobs` > 1). A test whose inputs are unchanged since its binary was built is not compiled again (see [Incremental Test Builds](#incremental-test-builds)).
5. Execute test binaries (in parallel when `--jobs` > 1).
6. Collect exit codes: `0` = pass, non-zero = fail.
7. Print summary and exit with `0` if all tests passed, `1` otherwise.

## Project Structure

By convention, test sources live in a `tests/` directory at the project root:

```text
my-project/
  cmod.toml
  src/
    lib.cppm
    main.cpp
  tests/
    test_basic.cpp
    test_math.cpp
    test_edge_cases.cpp
```

Each source file under `tests/` (`.cpp`, `.cc`, `.cxx`, `.cppm`, `.ixx`, `.mpp` or `.c`) is compiled into its own test binary, `build/<profile>/test_<name>`. There is no requirement for a shared `main()` harness -- each file is self-contained. Tests whose file names clash across directories (`tests/a/check.cpp`, `tests/b/check.cpp`) are reported by their relative path (`tests/a/check`) and get distinct binaries. Files that differ only in their extension (`tests/check.cpp`, `tests/check.c`) have the same relative path, so they share one test name and one binary: give them different names.

## Configuration

The `[test]` table in `cmod.toml` controls test discovery and execution:

```toml
[test]
framework = "catch2"                         # Test framework hint: "catch2", "gtest", "custom"
test_patterns = ["tests/**/*.cpp"]           # Patterns selecting test sources
exclude_patterns = ["tests/bench_*.cpp"]     # Patterns to exclude
runner = "valgrind"                          # Program that runs each test binary (unset = run it directly)
extra_flags = ["-fsanitize=address"]         # Extra compiler flags applied only to test builds
timeout = 300                                # Per-test timeout in seconds (0 = no timeout)
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `framework` | string | none | Framework hint: `"catch2"`, `"gtest"`, `"custom"`. See [Test Frameworks](#test-frameworks). |
| `test_patterns` | list of strings | `[]` | Patterns selecting test sources under `tests/`. Empty selects every source there. |
| `exclude_patterns` | list of strings | `[]` | Patterns removing test sources. |
| `runner` | string or list | none | A program cmod runs, with its arguments, followed by the test binary's path, instead of running the binary: `"valgrind --leak-check=full"` or `["valgrind", "--leak-check=full"]`. A string is split into words at whitespace, without a shell; quote a word that holds spaces in `'` or `"`. A string that names a file or a program on `PATH` as a whole (`"/opt/my tools/run"`) is one program. `""` or `[]` runs the binary directly. |
| `extra_flags` | list of strings | `[]` | Additional compiler flags applied only when compiling test sources. Useful for sanitizers, coverage instrumentation, or relaxed warning levels. |
| `timeout` | integer | `0` | Per-test timeout in seconds. If a test binary does not exit within this duration, it is killed and marked as timed out. `0` means no timeout. cmod kills the test with every process it started, so with a `runner` the test goes too, whether or not the runner `exec`s it. |

A pattern with `*`, `?` or `[` is a glob, matched against a test file's name, its path relative to the package root and its absolute path; any other pattern matches as a substring of one of them.

## CLI Reference

```text
cmod test [TESTNAME] [OPTIONS]
```

### Arguments

| Argument | Description |
|----------|-------------|
| `[TESTNAME]` | Optional positional argument. Run only tests whose name contains this string. |

### Options

| Option | Short | Description |
|--------|-------|-------------|
| `--release` | | Build tests in release mode. |
| `--filter <GLOB>` | `-f` | Filter test files by glob pattern (e.g., `"test_math*"`). |
| `--jobs <N>` | `-j` | Number of test binaries to compile and run in parallel (0 = auto, default: 0). |
| `--no-fail-fast` | | Continue running remaining tests after a failure (default: stop on first failure). |
| `--timeout <SECS>` | | Per-test timeout in seconds, overriding `[test].timeout`. Default `0`: use `[test].timeout`, else no timeout. |
| `--package <NAME>` | `-p` | In a workspace, run tests for a specific member only. |
| `--coverage` | | Instrument the tests and the package for code coverage and generate a report. |
| `--sanitize <LIST>` | | Enable sanitizers (comma-separated): `address`, `undefined`, `thread`, `memory`. |
| `--format <FMT>` | | Output format: `human` (default), `json`, `junit`, `tap`. |

### Examples

```bash
# Run all tests in debug mode
cmod test

# Run all tests in release mode
cmod test --release

# Run only tests with "math" in the name
cmod test math

# Run tests matching a glob filter
cmod test --filter "test_edge*"

# Run tests in parallel with 4 workers
cmod test -j 4

# Continue after failures
cmod test --no-fail-fast

# Set a 60-second timeout per test
cmod test --timeout 60

# Run tests for a specific workspace member
cmod test -p my-lib

# Generate code coverage
cmod test --coverage

# Enable address and undefined behavior sanitizers
cmod test --sanitize address,undefined

# Output results as JUnit XML
cmod test --format junit > results.xml

# Combine flags
cmod test --release --no-fail-fast -j 8 --format json
```

## Test Frameworks

### No framework (standalone tests)

The simplest approach. Each test file has its own `main()` and uses `assert()` or manual checks. Return `0` for pass, non-zero for fail.

```cpp
import local.my_math;
#include <cassert>

int main() {
    assert(add(2, 3) == 5);
    assert(multiply(4, 5) == 20);
    return 0;
}
```

No special configuration is needed. This is the default when `framework` is omitted or set to `"custom"`.

### Catch2

Set `framework = "catch2"` and add Catch2 as a dev-dependency with `cmod add --dev github.com/cmod-ecosystem/Catch2 --branch cmod-support`:

```toml
[test]
framework = "catch2"

[dev-dependencies]
"github.com/cmod-ecosystem/Catch2" = { branch = "cmod-support" }
```

Test builds get a dev-dependency's include directories and libraries, so the port's headers and its library reach every test, and never the package's own build. With `framework = "catch2"`, cmod adds the include directory of a checkout in `build/deps/` whose name contains `catch2` (its `src/` for Catch2 v3, `single_include/` for v2) to test compiles. It links nothing itself: a test either defines its own `main()` or links a library that provides one, such as the cmod-ecosystem Catch2 port. Test files use Catch2 macros:

```cpp
#include <catch2/catch_test_macros.hpp>
import local.my_math;

TEST_CASE("addition works", "[math]") {
    REQUIRE(add(2, 3) == 5);
}
```

### GoogleTest

Add GoogleTest as a dev-dependency with `cmod add --dev github.com/cmod-ecosystem/googletest --branch cmod-support`:

```toml
[dev-dependencies]
"github.com/cmod-ecosystem/googletest" = { branch = "cmod-support" }
```

The port's headers and library reach test builds as any dev-dependency's do, and `framework` adds nothing for it. With `framework = "gtest"` and a checkout in `build/deps/` whose name contains `googletest` that is not a dependency, cmod adds its `googletest/include`, and `-lgtest -lgtest_main -lpthread`, to test builds: the `-l` flags need a GoogleTest the linker finds on its own search path, such as a system install. The port has no `gtest_main`, so each test defines its own `main()`. Test files use GoogleTest macros:

```cpp
#include <gtest/gtest.h>
import local.my_math;

TEST(MathTest, Addition) {
    EXPECT_EQ(add(2, 3), 5);
}

int main(int argc, char** argv) {
    ::testing::InitGoogleTest(&argc, argv);
    return RUN_ALL_TESTS();
}
```

### Custom

Set `framework = "custom"` (or omit the field) for any other framework or hand-written test harness. cmod makes no assumptions about linking or entry points.

## Dev-Dependencies

`[dev-dependencies]` lists packages only the tests use, such as a test framework or a helper library. `cmod add --dev` adds one and `cmod remove --dev` removes it:

```toml
[dev-dependencies]
"github.com/cmod-ecosystem/googletest" = { branch = "cmod-support" }
```

- `cmod resolve` locks them in `cmod.lock` with the rest of the graph, and `cmod --locked` checks they are there.
- `cmod build` and `cmod run` never build or link them, and the package's own sources never see their headers or defines.
- `cmod test` builds them after the package, and gives each test their modules, include directories, `public_defines` and `public_flags` (ADR 0008), and links their libraries and the system libraries they name (ADR 0007).
- A package that depends on yours does not resolve your dev-dependencies, and `cmod sbom` marks them `excluded`, as it does tools.
- A package listed in both `[dependencies]` and `[dev-dependencies]` is one package, built as `[dependencies]` declares it: features only the `[dev-dependencies]` entry asks for are not used, and a warning says so.

In a workspace, each member's dev-dependencies are locked in the workspace's `cmod.lock` (a path is relative to the member, as in `[dependencies]`), and reach that member's tests only.

A project that already declares dev-dependencies and has a `cmod.lock` from cmod 0.1.0-alpha.20 or earlier must run `cmod resolve` once: `--locked` reports that lockfile as outdated.

## Filtering and Selection

There are two ways to select which tests to run:

### Positional name filter

Pass a substring as a positional argument. Only test binaries whose file name (without extension) contains the string will run:

```bash
cmod test math          # Runs test_math, math_ops, etc.
cmod test edge          # Runs test_edge_cases
```

### Glob filter

The `--filter` flag accepts a glob pattern matched against test file names:

```bash
cmod test --filter "test_math*"
cmod test --filter "*edge*"
```

Both filters can be combined. A test must match both to be selected.

## Incremental Test Builds

cmod records what built each test binary in `build/<profile>/.cmod-test-state.json` (`build/<profile>-coverage/` with `--coverage`). On the next `cmod test`, a test is compiled again only when one of these changed:

- the test source, or a header it includes (reported by the compiler's dependency file, as in `cmod build`);
- the module interfaces (BMIs) and objects it links, so a change to the package rebuilds every test;
- the compile command: flags, `[test]` settings, sanitizers, coverage, the compiler or its version.

`cmod -v test` prints `Fresh test: <name>` for each test it skipped compiling. A test that failed to compile is always compiled again. Tests are still run every time.

## Parallel Execution

By default (`--jobs 0`), cmod auto-detects the number of CPU cores and compiles, then runs, that many test binaries concurrently. Override with an explicit count:

```bash
cmod test -j 1          # Sequential execution
cmod test -j 4          # 4 tests in parallel
cmod test -j 0          # Auto-detect (default)
```

When running in parallel, output from each test binary is captured and printed after completion to avoid interleaving. The summary is printed once all tests finish.

## Workspace Testing

In a workspace, `cmod test` iterates over members in dependency (build) order:

1. Build the workspace.
2. For each member with a `tests/` directory, discover and run its tests. They are built against what the workspace build made, under `build/<profile>/<member>/`: the member's modules and those of the members it depends on, and the workspace's git dependencies.
3. Print a summary per member and a total at the end.

Use `--package` to restrict testing to a single member:

```bash
cmod test                   # Test all workspace members
cmod test -p core           # Test only the "core" member
cmod test -p utils          # Test only the "utils" member
```

The summary at the end has a line per member and a total:

```text
     Summary workspace test results:
               core: 5 passed, 0 failed (0.42s) [ok]
               utils: 3 passed, 1 failed (0.31s) [FAILED]
       Total 8 passed, 1 failed, 0 skipped; finished in 0.73s [FAILED]
```

## Coverage

The `--coverage` flag instruments the tests and the package's own code with source-based code coverage (LLVM profile instrumentation). After tests complete, cmod runs `llvm-profdata` and `llvm-cov` to produce a report.

```bash
cmod test --coverage
cmod test --coverage --release
```

Workflow under the hood:

1. Build the package, its path dependencies and, in a workspace, its members with `-fprofile-instr-generate -fcoverage-mapping`, into `build/<profile>-coverage/` instead of `build/<profile>/`, then the tests with the same flags. The plain build is left as it was, and the next coverage run rebuilds only what changed. Instrumented objects are not stored in the build cache.
2. Empty `build/<profile>/coverage/profiles/`, then run the test binaries, each with `LLVM_PROFILE_FILE` set to `build/<profile>/coverage/profiles/<test binary name, less .exe>-%p.profraw` (`%p` is the process ID), so no test overwrites another's profile and no earlier run's is merged. An `LLVM_PROFILE_FILE` you set yourself is replaced.
3. Merge the profiles: `llvm-profdata merge -sparse -o build/<profile>/coverage/merged.profdata build/<profile>/coverage/profiles/*.profraw`.
4. Report over every test binary: `llvm-cov report <first test binary> -object <each other test binary> -instr-profile=build/<profile>/coverage/merged.profdata`.

The coverage summary is printed to stdout. When the tests write no profile, cmod warns that there is no report. In a workspace, each member gets its own report, under `build/<profile>/<member>/coverage/`. A function defined the same way in several test binaries, such as each test's `main`, is counted once with the runs of all of them added up, so the report can show it run in a binary that never ran it.

What the report counts:

- The package's own sources, module interfaces included, whether or not a test uses them. A source that defines `main` is left out, since tests do not link it.
- The sources of path dependencies and of the workspace members it uses. A source file of a static library among these that no test needs is not linked, so it is missing from the report instead of shown at 0%.
- The tests themselves.
- Not the sources of git dependencies, which are built without instrumentation. Their inline code compiled into yours is counted.

**Requirements:** `compiler = "clang"` (cmod refuses `--coverage` with GCC and MSVC) with its profile runtime (`libclang-rt-18-dev` for Clang 18 on Debian and Ubuntu), and `llvm-profdata` and `llvm-cov` of the same LLVM release: cmod uses those next to the compiler (named like it, `llvm-profdata-18` beside `clang++-18`, or next to the binary the compiler links to) when they are there, and those on `PATH` otherwise.

## Sanitizers

The `--sanitize` flag enables sanitizers by adding `-fsanitize=<name>` for each name to test compiles and links, and sets `ASAN_OPTIONS`, `UBSAN_OPTIONS`, `TSAN_OPTIONS` or `MSAN_OPTIONS` (stack traces on) when running the tests.

```bash
cmod test --sanitize address              # AddressSanitizer (ASan)
cmod test --sanitize undefined            # UndefinedBehaviorSanitizer (UBSan)
cmod test --sanitize thread               # ThreadSanitizer (TSan)
cmod test --sanitize memory               # MemorySanitizer (MSan)
cmod test --sanitize address,undefined    # ASan + UBSan combined
```

Supported sanitizers:

| Value | Sanitizer | Detects |
|-------|-----------|---------|
| `address` | AddressSanitizer | Buffer overflows, use-after-free, leaks |
| `undefined` | UBSan | Undefined behavior (signed overflow, null deref, etc.) |
| `thread` | ThreadSanitizer | Data races |
| `memory` | MemorySanitizer | Uninitialized memory reads |

**Note:** the compiler decides which combinations work: Clang rejects `thread` with `address`, and supports `memory` only on some platforms, such as Linux.

## Structured Output

The `--format` flag controls how test results are reported.

### `human` (default)

Human-readable colored terminal output. A test is named after its file, without the extension. Tests whose files share a name are named by their path from the package root instead (`tests/a/foo`, `tests/b/foo`), and with the extension when only that differs (`tests/check.cpp`, `tests/check.cc`):

```text
     Testing running tests...
      Passed test: main (0.32s)
      FAILED test: test_fail (exit code 1) (0.40s)
error:   boom
      Result test result: FAILED. 1 passed, 1 failed, 0 skipped; finished in 0.40s
error: 1 test(s) failed
```

A failed test's standard error is shown under it.

### `json`

Machine-readable JSON. Each test is an object in the `tests` array; per-test
`status` is one of `passed`, `failed`, `timed_out`, `compile_failed`, or
`skipped`. Failed tests carry `exit_code`, compile failures carry `reason`,
and non-empty `stdout`/`stderr` are included verbatim.

In the `summary`, `failed` counts assertion and compile failures; timeouts
are reported only in `timed_out`, so the counts sum to `total` without
double-counting. `success` is the same condition that drives the exit code.

```json
{
  "tests": [
    {"name": "test_basic", "status": "passed", "duration_ms": 20, "file": "tests/test_basic.cpp"},
    {"name": "test_math", "status": "passed", "duration_ms": 10, "file": "tests/test_math.cpp"},
    {"name": "test_edge_cases", "status": "failed", "duration_ms": 30, "file": "tests/test_edge_cases.cpp", "exit_code": 1, "stderr": "assertion failed..."}
  ],
  "summary": {
    "total": 3,
    "passed": 2,
    "failed": 1,
    "timed_out": 0,
    "skipped": 0,
    "success": false,
    "duration_ms": 60
  }
}
```

### `junit`

JUnit XML format, compatible with most CI systems (Jenkins, GitLab, and
similar parsers read the per-suite `failures`/`errors`/`skipped`/`time`
attributes). Assertion failures map to `<failure>`; abnormal terminations
(timeouts, compile failures) map to `<error>`.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<testsuites tests="3" failures="1" errors="0" skipped="0" time="0.060">
  <testsuite name="cmod" tests="3" failures="1" errors="0" skipped="0" time="0.060">
    <testcase classname="cmod" name="test_basic" time="0.020"/>
    <testcase classname="cmod" name="test_math" time="0.010"/>
    <testcase classname="cmod" name="test_edge_cases" time="0.030">
      <failure message="exit code 1">assertion failed: factorial(0) == 1</failure>
    </testcase>
  </testsuite>
</testsuites>
```

### `tap`

Test Anything Protocol (TAP) format:

```tap
TAP version 14
1..3
ok 1 - test_basic (0.02s)
ok 2 - test_math (0.01s)
not ok 3 - test_edge_cases (0.03s)
```

A test that timed out is `not ok <n> - <name> (timed out)`, a skipped one `ok <n> - <name> # SKIP`.

## Custom Test Runners

Set `[test].runner` to delegate test execution to another program. cmod runs it, with its arguments, followed by the compiled test binary's path:

```toml
[test]
runner = "valgrind"
```

With this configuration, cmod runs:

```bash
valgrind build/debug/test_test_basic
```

(A test binary is named `test_<file stem>`, so `tests/test_basic.cpp` builds `build/debug/test_test_basic`.)

The runner's exit code determines pass/fail. Options follow the program, in a string or a list: `runner = "valgrind --leak-check=full"` and `runner = ["valgrind", "--leak-check=full"]` are the same. A string is split into words at whitespace, without a shell: no variables, globs or pipes, and a word with spaces goes in `'` or `"` quotes. Before 0.1.0-beta.2 a string was one program, never split; a string that names a file or a program on `PATH` as a whole still is.

## Hooks

The `[hooks]` table supports `pre-test` and `post-test` commands:

```toml
[hooks]
pre-test = "./scripts/setup-test-fixtures.sh"
post-test = "./scripts/cleanup-test-fixtures.sh"
```

- `pre-test` runs before any test compilation or execution. A non-zero exit code aborts the test run.
- `post-test` runs after the tests ran, whether they passed or not (not when no test compiled).
- Both run with `sh -c` in the package root, like the other [hooks](configuration.md#hooks).

## CI/CD Integration

### Basic CI configuration

```bash
cmod test --locked --release --format junit > test-results.xml
```

The `--locked` flag ensures the lockfile is up to date (fails otherwise). The `--format junit` flag produces output that most CI systems can ingest natively.

### Coverage in CI

```bash
cmod test --coverage --format json > test-results.json
```

`--format json` captures test pass/fail results. The merged coverage profile is written to `build/<profile>/coverage/merged.profdata`.

### Sanitizer sweep

Run each sanitizer in a separate job to isolate failures:

```bash
# Job 1
cmod test --sanitize address,undefined

# Job 2
cmod test --sanitize thread
```

### Fail-fast vs. full run

- Default behavior (`cmod test`) stops on the first failure. This is useful for local development.
- Use `--no-fail-fast` in CI to see all failures in one run:

```bash
cmod test --no-fail-fast --format junit > results.xml
```

### Workspace CI

Test all workspace members and produce a combined report:

```bash
cmod test --no-fail-fast --format junit > results.xml
```

Or test members individually for clearer CI job separation:

```bash
cmod test -p core --format junit > core-results.xml
cmod test -p utils --format junit > utils-results.xml
```
