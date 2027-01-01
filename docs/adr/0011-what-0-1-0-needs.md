# ADR 0011: What cmod needs before 0.1.0

- Status: Proposed
- Date: 2026-12-15
- Issue: to be opened when accepted

## Context

ADR 0010 set what beta promises and left "what 0.1.0 itself needs" to a
later ADR. `v0.1.0-beta.1` shipped on 2026-12-15 with every ADR 0010
criterion met, and the same gate runs on every release:

- `release-smoke.sh`, which runs the 29 promised commands, refuses a newer
  lockfile and an unknown manifest key, and builds the previous release's
  project `--locked`;
- `import-std-smoke.sh`, `generator-smoke.sh` and `ecosystem-check.sh`;
- the Ecosystem workflow (Clang 18, GCC 14, macOS LLVM, MSVC) and the
  cmod-ecosystem/llvm-tblgen `check` workflow;
- each of these again on the published binary, after the tag.

What beta.1 left open, on 2026-12-15:

- **Bugs in promised commands**, all fixed or warned about in beta.2.
  `cmod test`: the runner is one word (#252), a timeout kills only the runner
  (#259), `check.cpp` and `check.c` share a binary (#261), `framework = "gtest"` breaks the link with the
  googletest port (#265). `cmod test --coverage` reports on one binary
  (#251) and looks for profiles where none are written (#260). `cmod build`
  accepts a hand-made vendored copy unchecked (#264). The schema RFC's
  example disagrees with the code (#250). Found since, and open:
  `cmod test --coverage` reports the package's own sources at 0% (#303).
- **Bugs in experimental features.** `publish` (#257), release signatures
  (#258), and signature checks in `build` (#263).
- **Seven experimental features** (ADR 0010, section 3): the remote cache,
  distributed builds, signing, `publish`/`search`/`registry`, `plugin`,
  `lsp` and `migrate`. None has a release gate. Run on the beta.2 binary on
  2027-01-01, `cmod lsp` warns that `import sm.vec;` is "not found in
  dependencies" in a project that builds with the maths port, and completes
  the import as `github.com/cmod-ecosystem/maths`, which is not a module.
- **Deprecated keys that only warn.** `[workspace] resolver` and
  `[compat] llvm`/`abi` warn since alpha.22 (#249). So does
  `target_os = "darwin"`, which still matches macOS. A vendored copy cmod
  cannot check warns since beta.2 (#264), which says it will be an error.
- **Four published binaries outside the promise:** Linux arm64, Linux musl,
  macOS x86-64 and Windows arm64. Linux arm64 is cross-compiled and never
  run.

## Decision

### 1. What 0.1.0 promises

Beta's promise (ADR 0010, section 1) holds for every 0.1.x release, with
two additions:

- **A patch release changes no format and removes nothing.** A `cmod.toml`
  and a `cmod.lock` that 0.1.0 accepts are accepted, with the same meaning,
  by every 0.1.x. A 0.1.x release can add a key, a command or a flag. It does
  not make a warning an error.
- **Breaking changes wait for 0.2.0.** Something deprecated in a 0.1.x
  release warns for the rest of 0.1.x and can become an error in 0.2.0 at
  the earliest. The 0.2.0 release notes name each.

### 2. What becomes promised

- **`cmod lsp`.** The VS Code extension runs it, and it reads a member's
  dependencies from the workspace's lock since beta.1 (#275). It is promised
  once it knows the modules a dependency declares, and a gate step runs it
  on the release binary.
- **Linux arm64.** The release binary for `aarch64-unknown-linux-gnu` is
  published every release, and GitHub has native arm64 Linux runners
  (`ubuntu-24.04-arm`). It is promised once the Ecosystem workflow has a
  leg there.

The other experimental features stay experimental in 0.1.0 and carry no
promise. They keep their label and warning, and promoting one later is a
0.1.x release-notes item with its gate step. So #257, #258 and #263 do not
block 0.1.0.

Linux musl, macOS x86-64 and Windows arm64 stay published as they are,
outside the promise.

### 3. Deprecations

Every warning that announces a later error becomes that error before 0.1.0.
Section 1 would otherwise keep each one until 0.2.0. They are:

| Warns today | In 0.1.0 |
|---|---|
| `[workspace] resolver`, `[compat] llvm`, `[compat] abi` (#249) | A load error that says to delete the key |
| `target_os = "darwin"` in a `cfg(...)` | A load error that names `macos`. It does not silently stop matching: that would drop settings from a macOS build without a word. |
| A vendored copy with neither a checksum file nor `.git`, and a vendored git checkout whose tracked files have changed or cannot be checked (#264). A clean checkout of the locked commit stays accepted. | An error from `cmod build` and `cmod verify` that names `cmod vendor --sync` |

They become errors in `v0.1.0-rc.1`, not in a beta: ADR 0010 promises that
every later beta accepts what a beta accepted. Each has then warned in at
least one beta.

### 4. The criteria

0.1.0 ships when every row is met. Each row names the check that shows it.

| # | Criterion | Check |
|---|---|---|
| C1 | No open bug in a promised command or manifest key. | The open issues labelled `blocks-0.1.0`. On 2027-01-01, #303. |
| C2 | `cmod lsp` runs on the release binary. | A `release-smoke.sh` step starts `cmod lsp` in a workspace member with a git dependency. It checks the reply to `initialize`, a diagnostic for an unknown manifest key, no diagnostic for a valid import of the dependency's module, and a completion that inserts that module's name. `lsp` loses its experimental label. |
| C3 | Linux arm64 runs every release. | An Ecosystem workflow leg on `ubuntu-24.04-arm` with Clang 18 runs the release binary's ecosystem check. |
| C4 | Nothing deprecated is left (section 3). | Unit tests: each row of section 3's table is an error with the message it describes. |
| C5 | Upgrading from any beta keeps a project building. | `release-smoke.sh` makes a project with each beta's published binary, not only the previous release's, and builds it `--locked` with the new one. `tests/upgrade.rs` loads every beta's fixture. A project that uses something section 3 makes an error is the one exception, and the 0.1.0 release notes say so. |
| C6 | 0.1.0 is a release candidate that passed. | 0.1.0 is cut from the last `v0.1.0-rc.N`'s commit, with only the version, CHANGELOG, README, blog and that candidate's upgrade fixture changed. That candidate passed every gate before and after its tag. |

### 5. Not criteria

- **The other experimental features.** Promoting them needs a remote cache
  server, a registry and signing keys in the gate. That is more work than
  the rest of 0.1.0 together.
- **#234 (Windows subsystem setting) and #236 (a library compiled twice for
  host tools).** A new key can come in 0.1.x, and #236 costs time, not
  correctness.
- **#52 (VS Code Marketplace).** It waits on a publisher account.
- **More of LLVM (#22).** It stays on the validation track, as in
  ADR 0010.

## Consequences

- beta.3 carries the last features and fixes: #302, #303, `cmod lsp` and the
  arm64 leg. rc.1 carries section 3's errors and nothing else that changes
  behaviour. A bug found in rc.1 is fixed in rc.2.
- The gate gains three steps: the `lsp` smoke, the arm64 Ecosystem leg and
  the upgrade build from each beta. The arm64 leg adds about the time of the Linux Clang leg.
- A project still using something in section 3's table fails, with a message
  saying what to change.
- A tracking issue keeps one box per criterion. This ADR is not edited as
  rows are met.
