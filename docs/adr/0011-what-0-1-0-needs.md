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

What beta.1 leaves open, on 2026-12-15:

- **Bugs in promised commands.** `cmod test`: the runner is one word
  (#252), a timeout kills only the runner (#259), `check.cpp` and `check.c`
  share a binary (#261), `framework = "gtest"` breaks the link with the
  googletest port (#265). `cmod test --coverage` reports on one binary
  (#251) and looks for profiles where none are written (#260). `cmod build`
  accepts a hand-made vendored copy unchecked (#264). The schema RFC's
  example disagrees with the code (#250).
- **Bugs in experimental features.** `publish` (#257), release signatures
  (#258), and signature checks in `build` (#263).
- **Seven experimental features** (ADR 0010, section 3): the remote cache,
  distributed builds, signing, `publish`/`search`/`registry`, `plugin`,
  `lsp` and `migrate`. None has a release gate.
- **Deprecated keys that only warn.** `[workspace] resolver` and
  `[compat] llvm`/`abi` warn since alpha.22 (#249).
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
  once a gate step runs it on the release binary.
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

The keys deprecated in beta (#249) and anything deprecated before 0.1.0
become errors in 0.1.0, after warning in at least one beta. 0.1.0 starts
with no deprecated key.

### 4. The criteria

0.1.0 ships when every row is met. Each row names the check that shows it.

| # | Criterion | Check |
|---|---|---|
| C1 | No open bug in a promised command or manifest key. | The issues labelled `blocks-0.1.0`. Today #250, #251, #252, #259, #260, #261, #264 and #265. |
| C2 | `cmod lsp` runs on the release binary. | A `release-smoke.sh` step starts `cmod lsp` in a workspace member with a git dependency. It checks the reply to `initialize`, a diagnostic for an unknown manifest key, and a completion for the dependency's module. `lsp` loses its experimental label. |
| C3 | Linux arm64 runs every release. | An Ecosystem workflow leg on `ubuntu-24.04-arm` with Clang 18 runs the release binary's ecosystem check. |
| C4 | No deprecated key is left (section 3). | A unit test in `cmod-core`: each key deprecated in beta is a load error that names the replacement, or says to delete the key. |
| C5 | Upgrading from any beta keeps a project building. | B2's fixtures: `tests/upgrade.rs` loads every beta's fixture. A fixture that uses a key made an error in C4 is the one exception, and the 0.1.0 release notes say so. |
| C6 | 0.1.0 is a beta that passed. | 0.1.0 is cut from the last beta's commit, with only the version, CHANGELOG, README and blog changed. That beta passed every gate before and after its tag. |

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

- beta.2 fixes the C1 issues. Each change that could break a project that
  builds today warns first, as beta promises: a vendored copy without a
  checksum file (#264), and `--coverage` finding no profiles (#260).
- The gate gains two steps: the `lsp` smoke and the arm64 Ecosystem leg.
  The arm64 leg adds about the time of the Linux Clang leg.
- 0.1.0 removes the keys deprecated in beta. A project still using one
  fails to load, with a message saying what to change. It has warned since
  alpha.22.
- A tracking issue keeps one box per criterion. This ADR is not edited as
  rows are met.
