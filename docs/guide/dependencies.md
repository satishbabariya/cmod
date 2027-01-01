# Dependency Management

cmod uses a Git-native dependency model. This guide covers how dependencies work, version constraints, lockfiles, and related workflows.

## How Dependencies Work

In cmod, **Git is the registry**. There is no central package server. Dependencies are identified by their Git URL path:

```toml
[dependencies]
"github.com/fmtlib/fmt" = "^10.2"
```

When you run `cmod resolve`, cmod:

1. Clones or fetches the Git repository
2. Lists available tags as version numbers
3. Selects the best version matching your constraint
4. Records the exact commit hash in `cmod.lock`

`cmod build`, `test` and `run` resolve too, when there is no `cmod.lock` or when `cmod.toml` declares a dependency the lockfile lacks (one added by hand, say), keeping what the lockfile already pins. With `--locked` they fail instead; with `--offline`, and in a dry run, they warn and build with the lockfile as it is.

### One name, one package

A dependency name is one package across the whole graph: `cmod.lock` holds one entry per name. Every declaration of a name, the root's and every dependency's, must name the same repository or path, and accept the version chosen for it; otherwise `cmod resolve` fails and names both declarations. Repositories are compared without the scheme or a user, with `git@host:path` read as `host/path`, the host's case ignored and no trailing `/` or `.git`, so `https://github.com/fmtlib/fmt.git` and `git@github.com:fmtlib/fmt` are the same repository. URLs are parsed strictly, so the host compared is the one git connects to, and a URL that could name two hosts or two repositories is refused (exit code 3) before anything is fetched: one with `?`, `#`, `\`, whitespace or a percent-escape, more than one `@` before the host, a `.` or `..` path segment, or a host that is not plain ASCII. Write git URLs as `https://host/path` or `git@host:path`.

The resolver picks a version the first time it meets a name, within the root manifest's own requirement or `rev`/`tag` pin on that name when it has one. So when two dependencies disagree on a version, constrain the name in the root to one both accept.

A name the root manifest declares is its package whatever features are on: a dependency's declaration of it, even of an optional dependency of the root that no feature enables, must name the same repository or path.

A name also names its checkout, `build/deps/<name>` with `/` and `\` replaced by `_`. So a name is ASCII, and cannot have a `.` or `..` segment, a `:` (so no drive, port or scheme: write `name = { git = "https://host:8443/org/x" }` instead) or a `~` before a digit, which NTFS reads as another name of a directory (`fmt::$INDEX_ALLOCATION`, the short name `GITHUB~1.COM`), or end in `.` or a space, and a graph cannot have two names that share a checkout: names that differ only in case, or in `/` against `_` (`a/zz` and `a_zz`), fail the resolve.

## Version Constraints

cmod uses [Semantic Versioning](https://semver.org/) (semver). Version constraints specify which versions are acceptable.

### Constraint Syntax

| Syntax | Meaning | Example |
|--------|---------|---------|
| `^1.2` | `>=1.2.0, <2.0.0` | Caret (default) — compatible updates |
| `^0.2` | `>=0.2.0, <0.3.0` | Pre-1.0: caret is more conservative |
| `~1.2` | `>=1.2.0, <1.3.0` | Tilde — patch-level updates only |
| `>=1.0,<2.0` | Explicit range | Range — exact bounds |
| `=1.4.2` | Exactly `1.4.2` | Exact — pins to one version |
| `*` | Any version | Wildcard |

A leading `v` prefix is stripped automatically (e.g., `v1.2.0` is treated as `1.2.0`).

### Choosing a Constraint

- Use **caret** (`^`) for most dependencies — allows minor and patch updates
- Use **tilde** (`~`) when you need API stability within a minor version
- Use **exact** (`=`) when you must pin to a specific release
- For pre-1.0 dependencies, caret is conservative: `^0.2` means `>=0.2.0, <0.3.0`

## Adding Dependencies

### By URL with version

```bash
cmod add "github.com/fmtlib/fmt@^10.2"
```

This adds to `cmod.toml`:

```toml
[dependencies]
"github.com/fmtlib/fmt" = "^10.2"
```

`cmod add` then resolves and writes `cmod.lock`, so the dependency is ready to build. Without a version, it is added as `"*"`.

### By branch

```bash
cmod add "github.com/acme/utils" --branch develop
```

Produces:

```toml
[dependencies]
"github.com/acme/utils" = { branch = "develop" }
```

The [cmod-ecosystem](https://github.com/cmod-ecosystem) ports of existing libraries (fmt, spdlog, nlohmann/json, Abseil, protobuf and others) are used this way:

```bash
cmod add github.com/cmod-ecosystem/fmt --branch cmod-support
```

### By exact revision

```bash
cmod add "github.com/acme/core" --rev a1b2c3d4
```

### By path (local dependency)

```bash
cmod add my-utils --path ./libs/utils
```

Produces:

```toml
[dependencies]
my-utils = { path = "./libs/utils" }
```

A path is relative to the manifest that declares it. A git dependency can use its own sub-packages by path (`sub = { path = "sub" }` in its `cmod.toml`): they are resolved and built in its checkout and locked as declared (`repo = "path:sub"`). Such a path must stay inside the dependency's repository: an absolute path, `..` that climbs out of it, or a link that leads out of it (or nowhere), even above a directory that does not exist, is a security error (exit code 3). A path dependency without a `cmod.toml` in its own directory is not built. A path dependency's own `cmod.lock` is read for its dependencies only when it is in your project's tree: one committed inside a git dependency is ignored, so a fetched package cannot pin what your build gets.

### With features

```bash
cmod add "github.com/acme/lib@^1.0" --features simd,logging
```

### For tests only

```bash
cmod add --dev github.com/cmod-ecosystem/googletest --branch cmod-support
```

`--dev` writes to `[dev-dependencies]` and works with every option above. See [Dev-Dependencies](testing.md#dev-dependencies).

## Lockfiles

### What is `cmod.lock`?

`cmod.lock` records the exact resolved state of all dependencies:

- Package name, version, and source type
- Git repository URL and exact commit hash
- Content hash of resolved sources
- Toolchain information (compiler, version, stdlib, target)
- Dependency relationships
- Activated features

### Lockfiles from another cmod

`cmod.lock` starts with its format `version` (`1`). A lockfile with a newer `version`, or with a key this cmod does not know, was written by a newer cmod: every command that reads it fails, exit code 2, and names this cmod's version, instead of reading it wrongly or resolving afresh and replacing it. Install the newer cmod to use it.

### When to commit `cmod.lock`

**Always commit `cmod.lock` to version control.** It ensures that all collaborators and CI systems build with the exact same dependencies.

### `--locked` mode

Use `--locked` to enforce that the lockfile is up-to-date:

```bash
cmod build --locked
cmod resolve --locked
```

If the lockfile is missing or outdated, the command fails with exit code 2 instead of silently updating. This is recommended for CI pipelines.

The check covers every package reachable from the root, not only the root's own dependencies: each must be locked at a version or pin every declaration of it accepts, and each package's locked `deps` must name what its manifest declares. A dependency's manifest is read from its directory or its checkout in `build/deps/` when that is at the locked commit; nothing is fetched to check, and without the manifest, the packages its lock entry lists must be locked.

### Pinned dependencies (`branch`, `rev`, `tag`)

A pinned dependency never resolves through its `version` requirement. Its locked version is a pseudo-version (`0.0.0-<YYYYMMDD>-<short-sha>`) or the tag's own version, so `version` is informational only. `cmod resolve` reuses the locked commit when it still matches the pin:

| Pin | Lock reused when | Otherwise |
|---|---|---|
| `rev = "<hex>"` | the locked commit starts with `rev` | re-resolved |
| `tag = "v1.2.0"` (semver) | the locked version equals the tag's version | re-resolved |
| `branch = "..."` | the locked commit is the branch head or an ancestor of it | re-resolved to the head |
| `rev`/`tag` that is not hex/semver | never (resolved from Git) | re-resolved |

The pin precedence is `rev`, then `tag`, then `branch`, the same as resolution. With `--offline`, a pin that only Git can check (a branch, a symbolic rev, a non-semver tag) reuses the lock as-is. `--locked` accepts those pins too and rejects a proven mismatch.

A moved branch head therefore does not reach `cmod.lock` until you run `cmod update` (or `cmod update <name>`). Switching the manifest to a branch that does not contain the locked commit, or an upstream force-push that drops it, re-resolves to the new head. `cmod.lock` does not record the branch name, so switching to a branch that *does* contain the locked commit keeps the lock; run `cmod update <name>` to move to the new branch's head.

### Lockfile integrity

The lockfile includes an optional `integrity` hash (SHA-256) that covers all package data. Use `--verify` during builds to check it:

```bash
cmod build --verify
```

## Updating Dependencies

### Update all dependencies

```bash
cmod update
```

Re-resolves all dependencies within their constraints, updating `cmod.lock` to the latest compatible versions.

### Update a specific dependency

```bash
cmod update "github.com/fmtlib/fmt"
```

### Conservative updates

```bash
cmod update --patch
```

Only allows patch-level updates (e.g., `1.2.3` to `1.2.4`), preventing minor version bumps.

## Inspecting Dependencies

### List dependencies

```bash
cmod deps
```

### Dependency tree

```bash
cmod deps --tree
```

Shows the full transitive dependency tree.

### Why is a dependency included?

```bash
cmod deps --why "github.com/fmtlib/fmt"
```

Traces the dependency chain to explain why a package is required.

### Show conflicts

```bash
cmod deps --conflicts
```

Displays transitive dependency version conflicts.

## Removing Dependencies

### Remove from manifest

```bash
cmod remove "github.com/fmtlib/fmt"
cmod remove --dev github.com/cmod-ecosystem/googletest   # from [dev-dependencies]
```

### Detect and remove unused

```bash
cmod tidy           # Dry run — show what would be removed
cmod tidy --apply   # Actually remove unused dependencies
```

## Vendoring

Vendor dependencies into your repository for offline or hermetic builds:

```bash
cmod vendor
git add vendor
cmod --offline build    # builds from vendor/, fetching nothing
```

Each git dependency is written to `vendor/<name>` (with `/` replaced by `_`, e.g. `vendor/github.com_fmtlib_fmt`) as the files of its locked commit, without the repository, so `git add vendor` commits the files themselves. Next to them, `.cmod-checksum.json` records the commit and the SHA-256 of every file. `cmod vendor` takes them from the build's checkout in `build/deps/` when it has the locked commit, and clones otherwise. It also writes `vendor/config.toml` (paths relative to `vendor/`) and a `vendor/.gitignore` for the `build/` directories vendored packages build into.

A build uses a vendored package only as the lockfile locks it: a vendored copy at another commit stops the build (run `cmod vendor --sync`), and so does a vendored file that no longer matches its checksum (a security violation, exit code 3). A vendored copy without `.cmod-checksum.json`, which `cmod vendor` never makes, cannot be checked, and stops the build too, as does a vendored git checkout (as older releases made them) whose tracked files were changed (both exit code 3). `cmod vendor --sync` vendors the package again. `cmod verify` checks the same.

With `--offline`, a git dependency that is neither vendored nor checked out at its locked commit is an error rather than a fetch.

To re-synchronize vendored deps with the lockfile (re-exporting every package and removing those no longer locked):

```bash
cmod vendor --sync
```

Without `--sync`, packages already vendored at their locked commit and unchanged are kept. `--sync` replaces every vendored package, so changes made in one are lost, and removes the copies `cmod vendor` made of packages that are no longer in `cmod.lock`. It warns about any other directory in `vendor/` and leaves it.

Path dependencies are not vendored: they are used where they are, which may be in `vendor/` itself.

## Feature Flags

Features allow optional functionality that consumers can enable:

```toml
# In your cmod.toml
[features]
default = ["logging"]
logging = []
simd = ["simd_accel"]

[dependencies]
simd_accel = { version = "^1.0", optional = true }
```

Enable features at build time:

```bash
cmod build --features simd
cmod build --no-default-features --features simd
```

Enable features on a dependency:

```toml
[dependencies]
"github.com/acme/lib" = { version = "^1.0", features = ["simd"] }
```

Disable a dependency's default features:

```toml
[dependencies]
"github.com/acme/lib" = { version = "^1.0", default_features = false, features = ["core"] }
```

A feature of your own can turn on an optional dependency with `"dep:<name>"`, or a dependency's feature with `"<name>/<feature>"`; each feature listed in `default` or passed with `--features` is defined as `CMOD_FEATURE_<NAME>=1` in your compiles, but not the features it enables. See [`[features]`](configuration.md#features).

## Dev and Build Dependencies

`[dev-dependencies]` are for `cmod test` only: locked with the rest, built and linked for the tests, and never resolved by a package that depends on yours (see [Dev-Dependencies](testing.md#dev-dependencies)). `[build-dependencies]` are tools, such as a code generator, that the package's `[[generate]]` steps run during the build (ADR 0006): they are locked with the rest of the graph, built for the machine cmod runs on, and never linked into your package. A fetched package that runs code at build time needs the root's consent in `[security] build_tools`. See [`[build-dependencies]`](configuration.md#build-dependencies) and [Code Generators](building.md#code-generators).

## Target-Specific Dependencies

Include dependencies only for certain platforms using `cfg()` expressions:

```toml
[target.'cfg(target_os = "linux")'.dependencies]
liburing = "^2.0"

[target.'cfg(windows)'.dependencies]
winapi = "^0.3"

[target.'cfg(not(windows))'.dependencies]
unix-utils = "^1.0"
```

`cmod.lock` locks every block, whatever the host or `--target`, so one
lockfile serves every platform. A build fetches, builds and links only the
blocks that match its target.

See the [Configuration Reference](configuration.md#target-specific-dependencies) for the full `cfg()` syntax.

## Workspace Dependencies

In a workspace, shared dependencies can be defined once and inherited by members:

```toml
# Root cmod.toml
[workspace.dependencies]
"github.com/fmtlib/fmt" = "^10.2"
```

```toml
# Member cmod.toml
[dependencies]
"github.com/fmtlib/fmt" = { workspace = true }
```

See the [Workspaces guide](workspaces.md) for details.

## Searching for Modules

Search for modules by name:

```bash
cmod search fmt                # Search broadly
cmod search fmt --local-only   # Search only local deps and lockfile
```
