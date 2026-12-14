# ADR 0010: What cmod needs before its first beta

- Status: Accepted
- Date: 2026-12-13
- Issue: #242

## Context

cmod has made 18 alpha releases. Every release since alpha.15 has passed
the same gate (CONTRIBUTING.md, Releases):

- the release smoke script;
- `import std`;
- the ecosystem check (12 programs, one per cmod-ecosystem port);
- the cmod-ecosystem/llvm-tblgen `check` workflow, which builds llvm-tblgen,
  opt and four other LLVM tools on Windows (MSVC), Linux (Clang 18, GCC 14)
  and macOS and compares their outputs with CMake's.

Each of these steps runs on the commit to be tagged. The smoke script, the
ecosystem check and both workflows run again on the published binary;
`import std` is not run on it.

Nothing says what would make a release a beta instead of the next alpha. An
alpha promises nothing between releases. A beta tells users they can start
a project with it and keep it. That promise needs three things this ADR
supplies:

- what is covered by it;
- what checks it;
- what has to be true before the first beta.

What alpha.18 does today, checked on 2026-12-13 with the published binary:

- **A lockfile from a newer cmod is read without a word.** A `cmod.lock`
  with `version = 99` and an unknown key builds with `--locked` and exits
  0. Only `cmod verify` looks at `version`, and it only warns.
- **A misspelled top-level manifest table is ignored.** `[bulid]` is
  accepted and does nothing. A misspelled key inside a `[target.*]` table
  is an error since alpha.18. Inside `[build]`, `[test]` and the other
  tables, one is still ignored (#248).
- **The release gates run only some of the commands.** The scripts run
  `init`, `add`, `build`, `run`, `test`, `deps`, `compile-commands`,
  `emit-cmake`, `verify`, `audit` and `sbom` on the release binary.
  `emit-cmake` is skipped when CMake or Ninja is missing. `resolve` runs only
  in CI, on a debug build. They do not run the remote cache, distributed builds,
  signing, `publish`, `search`, `registry`, `plugin`, `lsp` or `migrate`.
  Those have unit and integration tests, but no release gate.
- **Release notes are a list of pull requests.** The GitHub release body is
  generated from PR titles. A change like alpha.18's (an unknown
  `[target.*]` key is now an error) appears only in CHANGELOG.md.
  `RELEASE.md` still describes alpha.4.
- **The toolchains the gates run:**
  - Clang 18.1 (Ubuntu) and Homebrew LLVM Clang 23.1 (macOS);
  - GCC 14 (Linux, for the CI end-to-end tests and the llvm-tblgen leg);
  - GCC 15 (`import std` only);
  - MSVC 19.52 (Visual Studio 18, `windows-latest`).

  The Ecosystem workflow has no GCC leg. Release binaries are also
  published for Linux arm64, Linux musl, macOS x86-64 and Windows arm64,
  which no gate runs.

## Decision

### 1. What beta promises

The first beta is `v0.1.0-beta.1`. From then until 0.1.0:

- **The formats stay readable.** A `cmod.toml` and a `cmod.lock` that a
  beta accepts are accepted, with the same meaning, by every later beta.
  - A change that cannot keep this bumps the lockfile's `version`, or the
    manifest's format, and the older cmod reports that it needs a newer
    release instead of guessing.
- **Breaking changes are announced first.** A change to a promised
  command or manifest key that would break a project that builds today is
  first a warning, in at least one release, and only then an error. The
  release notes name it.
- **Experimental features carry no promise.** They are marked as
  experimental (section 3) and may change in any release.

What 0.1.0 itself needs is left to a later ADR.

### 2. The promised commands

`init`, `add`, `remove`, `resolve`, `update`, `build`, `test`, `run`,
`clean`, `deps`, `tidy`, `vendor`, `plan`, `explain`, `graph`,
`compile-commands`, `emit-cmake`, `check`, `status`, `toolchain`,
`workspace`, `fmt`, `lint`, `audit`, `sbom`, `verify` (without
`--signatures`) and the local cache (`cache status`, `cache clean`,
`cache gc`), with the global flags.

The manifest keys in `rfc_unified_cmod_schema.md` are promised too, except
those that configure an experimental feature.

### 3. Experimental

These stay experimental until a release gate runs them:

- the remote cache and BMI distribution: `cache push`, `cache pull`,
  `cache export`, `cache import`, `cache inspect`, and `[cache]`'s remote
  settings;
- distributed builds;
- signing and signature checks (`verify --signatures`, `[security]`
  signing);
- `publish`, `search` and `registry`;
- `plugin`;
- `lsp`;
- `migrate`.

`cmod --help` labels each of them "(experimental)". Running one prints a
single line to standard error saying so, and the guide marks it. Promoting
one later is a release-notes item, with the gate step that covers it.

### 4. Platforms and toolchains

Beta promises what a gate runs on every release:

| | Linux x86-64 | macOS arm64 | Windows x86-64 |
|---|---|---|---|
| Clang | 18 or later (ecosystem gate on 18) | Homebrew LLVM, as the gate installs it | — |
| GCC | 14 or later; `import std` needs 15 | — | — |
| MSVC | — | — | Visual Studio 18 (19.5x) |

The other published binaries (Linux arm64, Linux musl, macOS x86-64,
Windows arm64) are published as they are, outside the promise, until a gate
runs them.

### 5. The criteria

Beta ships when every row is met. Each row names the check that shows it.
Where no check exists yet, adding one is part of the criterion.

| # | Criterion | Check | Today |
|---|---|---|---|
| B1 | An older cmod refuses a newer format. A `cmod.lock` whose `version` is newer than this cmod knows, or that has a key it does not know, is an error that says a newer cmod wrote it and names this one's version. Commands that write the lockfile fail the same way, instead of replacing it. An unknown key in `cmod.toml`, at the top level or inside a table (#248), is an error that names the nearest known key. | Unit tests in `cmod-core`, and a `release-smoke.sh` step with each | **Not met**: both accepted by alpha.18 |
| B2 | Upgrading keeps a project building. A project resolved by the previous release builds `--locked` with the new one, and its lockfile is not rewritten. | `release-smoke.sh` installs the previous release, makes a project with a git dependency with it, and builds that project with the new cmod, `--locked` and not, in the same build directory; `cmod.lock` and `cmod.toml` must be left byte for byte. `crates/cmod-core/tests/upgrade.rs` loads the `cmod.toml` and `cmod.lock` each release adds under `tests/fixtures/upgrade/<version>/` and writes the lock back unchanged; none is removed, so every earlier release stays covered. | **Not met** |
| B3 | Every promised command (section 2) runs on the release binary. | `release-smoke.sh` runs each (`fmt` when a clang-format is found), `test` in a workspace too (#247). `test_release_smoke_runs_every_promised_command` reads this section and fails if the script stops running one, or `cmod --help` stops listing one. | **Partly met**: 11 of 29 run today |
| B4 | Experimental features say so (section 3). | `test_experimental_commands_say_so` in `cli_integration.rs`: `cmod --help` and `cmod cache --help` label each experimental command, and no promised one, "(experimental)"; running one prints one warning line on stderr, a promised command none. The `--distributed`, `--workers`, `--remote-cache` and `--signatures` options are labelled too, and a build with a remote cache warns. The guide marks each. | **Met** |
| B5 | The toolchains in section 4 run every release. | The Ecosystem and llvm-tblgen workflows, plus a GCC 14 leg in the Ecosystem workflow for the programs that do not import `std`. The GCC leg runs every consumer but maths, which g++-14 itself fails on (an internal compiler error writing its modules). | **Met** |
| B6 | Real projects build: every cmod-ecosystem port's program, and the llvm-tblgen port's tools and its comparison with CMake's outputs. | `ecosystem-check.sh`, the Ecosystem workflow, the llvm-tblgen `check` workflow | **Met** |
| B7 | No known bug where cmod's output is wrong without an error. | The open issues below | **Not met**: #231, #232, #233 |
| B8 | Release notes say what changed for users. The GitHub release body is the CHANGELOG.md section for the tag, with behaviour changes first. `RELEASE.md` is removed, or kept current. | `scripts/release-notes.sh`, which the Release workflow runs for the body: it fails when the tag has no section, or when `### Changed` is not the section's first subsection. A test in `cli_integration.rs` runs it on the newest release. `RELEASE.md` is removed. | **Met** |
| B9 | The guide documents every promised command and manifest key. | `test_guide_documents_every_command_and_manifest_key` in `cli_integration.rs`: every subcommand in `cmod --help` has a heading in `docs/guide/cli-reference.md`, and every top-level key of `cmod.toml` (`MANIFEST_KEYS`) a row in `docs/guide/configuration.md`'s table that links to one of its headings. | **Met** |

**Open issues:**

| Issue | Blocks beta | Why |
|---|---|---|
| #231 MSVC never uses `cl /scanDependencies` | Yes | MSVC builds read imports from the source text, which misses imports behind `#if`. The graph can be wrong for a promised toolchain. |
| #232 compile-commands has no std BMI through a path dependency | Yes | `compile-commands` is promised, and its entries are wrong for that project shape. |
| #233 public settings from a dependency declared for another platform | Yes | It was expected to need per-target edges in the lockfile, a format change best made before B1's promise. It did not: the build reads the package's own `cmod.toml` for the target's edges, and the format is unchanged. |
| #234 a setting for the Windows subsystem | No | It is a new key; adding one later breaks nothing. |
| #236 a library compiled twice for host tools | No | The output is correct; the cost is time. |
| #52 VS Code Marketplace | No | It waits on a publisher account, and `lsp` is experimental. |

**Not a criterion: more of LLVM.** A port of Clang's libraries at 19.1.7
would mostly repeat what the llvm-tblgen port already gates:

- table-generated headers from a host tool that is a dependency;
- several hundred library sources;
- assembly;
- MSVC.

It stays on the validation track (#22), and beta does not wait for it.

## Consequences

- The release after the last criterion is met is `v0.1.0-beta.1`, through
  the same gate as every alpha, plus the checks added for B1–B4, B8 and B9.
- B1 changes the formats, so it lands before beta (#233 turned out not to). After beta, a
  lockfile change is a `version` bump that an older cmod reports.
- Experimental commands stay in the binary. Labelling them costs one line of
  output, and the users who depend on them today keep them.
- A tracking issue keeps one box per criterion; this ADR is not edited as
  rows are met.
- Each gate step added for B2–B4 runs on every release from then on, so
  the release gate takes longer, by the build of one small project per
  step.
