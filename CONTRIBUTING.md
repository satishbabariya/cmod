# Contributing to cmod

Thank you for your interest in contributing to cmod! This guide will help you get started.

## Prerequisites

- **Rust 1.80+** — install via [rustup](https://rustup.rs/)
- **LLVM/Clang 17+** — required for C++ module compilation; cmod resolves the compiler via `CXX` → `clang++` on `PATH` (see [compiler detection](docs/guide/toolchains.md#compiler-detection))
- **Git** — for dependency resolution and version control

## Getting Started

```bash
git clone https://github.com/satishbabariya/cmod.git
cd cmod
cargo build
cargo test
git config core.hooksPath .githooks   # enable the fmt/clippy git hooks (recommended)
```

The hooks mirror CI's gates: `pre-commit` runs `cargo fmt --all --check`
(fast), `pre-push` runs `cargo clippy --all-targets -- -D warnings`. Bypass a
single run with `--no-verify` if you must; CI still enforces both.

## Development Commands

```bash
cargo check              # Type-check all crates
cargo build              # Compile all crates
cargo test               # Run all tests
cargo clippy --all-targets -- -D warnings  # Lint
cargo fmt --all --check  # Check formatting
cargo build --release    # Release build
cargo run -- <subcommand>  # Run the CLI
```

## Project Structure

cmod is organized as a Cargo workspace with focused crates:

| Crate | Responsibility |
|---|---|
| `cmod-core` | Core types, config parsing, error model |
| `cmod-cli` | CLI frontend and subcommand dispatch |
| `cmod-resolver` | Git-based dependency resolution |
| `cmod-build` | Module DAG and build orchestration |
| `cmod-cache` | Content-addressed artifact caching |
| `cmod-workspace` | Monorepo and workspace management |
| `cmod-security` | Supply-chain integrity and verification |
| `cmod-lsp` | LSP server for editor integration |

Dependencies flow downward: `cli -> {resolver, build, cache, workspace, security, lsp} -> core`.

## Code Conventions

- Follow standard Rust idioms (`snake_case`, standard module layout)
- Keep each crate focused on its responsibility
- Prefer extending existing modules over creating new files
- All cross-crate dependencies must flow downward toward `cmod-core`

## Commit Conventions

- **Conventional-commit prefixes**: `fix(scope):`, `feat(scope):`, `docs:`,
  `chore:` — match the existing `git log` style.
- **One logical change per commit.** Bug-fix series get one commit per bug
  (see the `v0.1.0-alpha.2` audit series for the pattern); an unrelated
  drive-by fix goes in its own commit, not folded into the feature.
- **Link the issue**: `Fixes #N` / `Closes #N` in the commit or PR body so
  merges close issues automatically.
- PRs are **squash-merged**; the PR title becomes the commit subject on
  `main`, so write it like a commit subject.

## Pull Request Checklist

Before submitting a PR, please ensure:

- [ ] `cargo test --all` passes
- [ ] `cargo clippy --all-targets -- -D warnings` reports no warnings
- [ ] `cargo fmt --all --check` passes
- [ ] New functionality includes tests (written before the fix/feature when
      practical — regression tests should fail on the unfixed code)
- [ ] The PR is attached to the current milestone if it implements a
      tracked issue

## CI

Every PR runs the `CI` and `Examples` workflows:

| Job | What it checks |
|---|---|
| Format | `cargo fmt --all --check` |
| Clippy | `cargo clippy --all-targets -- -D warnings` (latest stable) |
| MSRV (1.80) | `cargo check --all` on the minimum supported Rust |
| Test | `cargo test --all` on ubuntu/macos/windows × stable/nightly |
| E2E Tests | end-to-end CLI validation on ubuntu/macos |
| Examples | builds the `examples/` projects on ubuntu/macos |
| CodeQL | static security analysis |

All jobs must be green before merge; the git hooks above catch the Format
and Clippy failures locally first.

## Releases

Releases follow a branch + changelog pattern (maintainers only):

1. Branch `release/vX.Y.Z`, bump the workspace `version` in `Cargo.toml`
   (regenerating `Cargo.lock`), and document the release in `CHANGELOG.md`.
   Set `cmod.binaryVersion` in `editors/vscode/package.json` to the same
   version: the VS Code extension downloads that cmod when it finds none at
   least as new, and a test fails while they differ.
   That section is the GitHub release's body (`scripts/release-notes.sh`,
   which the Release workflow runs): behaviour changes, `### Changed`, come
   first, and a tag without a section is not released.
2. Write the release post, `blog/vX-Y-Z.md` (dots as dashes, e.g.
   `v0-1-0-alpha-19.md`): what changed, behaviour changes and upgrade
   steps, fixes, how it was tested, links. The site lists it at `/blog`
   (`website/README.md` gives the frontmatter).
3. Before tagging, use a release build of the merged commit as a user would,
   and do not tag if any check fails:
   - `scripts/release-smoke.sh target/release/cmod X.Y.Z`: init, build, run,
     a git dependency, a lockfile and a manifest table from a newer cmod
     (refused, ADR 0010), a project made by the previous release and by each
     beta (built unchanged, ADR 0010 and 0011), a workspace, tests, code generators with and
     without consent, and the CMake export, from empty directories with a
     fresh HOME.
   - `scripts/ecosystem-check.sh target/release/cmod`: every
     [cmod-ecosystem](https://github.com/cmod-ecosystem) port added to a new
     project, with a program that must print what `ecosystem/*/expected.txt`
     says (see `ecosystem/README.md`). Run the `Ecosystem` workflow on the
     release branch too: it runs the same check on Linux (x86-64 and
     arm64), macOS and Windows (MSVC), with cmod built from the branch.
   - `scripts/import-std-smoke.sh target/release/cmod clang` (ADR 0009): a
     library module and programs that import `std`, built once and linked.
     On Linux it needs Clang 18 or later with libc++ (Ubuntu:
     `clang-18 libc++-18-dev libc++abi-18-dev`), or GCC 15 (`gcc` and the
     `gcc:15` image); CI runs it with MSVC too.
   - `scripts/generator-smoke.sh target/release/cmod clang`: templates, a tool
     step and their rebuilds (ADR 0006). CI runs it on debug builds only.
   - Windows, and the other platforms again: run the `check` workflow of
     [cmod-ecosystem/llvm-tblgen](https://github.com/cmod-ecosystem/llvm-tblgen)
     with `cmod_ref` set to the commit to be tagged. It builds cmod from that
     commit on Windows (MSVC), Linux (Clang, GCC) and macOS, builds
     llvm-tblgen with it and compares the outputs with CMake's. It builds
     llvm-dis, FileCheck, llvm-as, verify-uselistorder and opt (56 library
     packages, with the AArch64 backend, whose tables the port's own
     llvm-tblgen generates) and compares what llvm-dis, llvm-as and
     `opt -O2` write for upstream's test inputs with what CMake's tools
     write. It runs about 2,500 of upstream's tests with them. It then
     builds two new projects that use llvm-tblgen as a host build
     dependency, one by path and one by git from a user-depth directory.
4. Tag `vX.Y.Z` on `main` — the tag triggers the `Release` workflow, which
   builds and publishes multi-platform binaries. Then install the published
   binary with `install.sh` and run the scripts in step 3 again, with
   `~/.cmod/bin/cmod` in place of `target/release/cmod`. Run the
   `Ecosystem` workflow and the llvm-tblgen `check` workflow again with
   `cmod_version` set to the tag: on Windows both install cmod with the
   README's PowerShell steps.
5. Add the release's upgrade fixture (ADR 0010, B2): with the published
   binary, in an empty directory, run the commands in
   `crates/cmod-core/tests/fixtures/upgrade/0.1.0-alpha.18/README.md` and
   commit the `cmod.toml` and `cmod.lock` they write, unedited, under
   `tests/fixtures/upgrade/X.Y.Z/`, in a pull request. `release-smoke.sh`
   checks the upgrade itself: it installs the previous release (or
   `CMOD_PREVIOUS`) and every beta, and builds a project made by each.

## RFCs

Design decisions are documented as RFCs under `docs/rfc/`. If your change involves architectural decisions or new features, consider referencing or proposing an RFC. See the RFC tiers in `CLAUDE.md` for priority ordering.

## License

By contributing to cmod, you agree that your contributions will be licensed under the [Apache License 2.0](LICENSE).
