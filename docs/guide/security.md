# Security & Trust

cmod includes supply-chain security features to verify dependency integrity and authenticity. This guide covers the trust model, verification, signing, and auditing.

## Trust Model: TOFU

cmod uses a **Trust On First Use** (TOFU) model:

1. The first time you fetch a dependency, cmod records its Git origin and content hash in a local trust database
2. On subsequent fetches, cmod verifies that the source matches the trusted record
3. If the source has changed unexpectedly, cmod raises a security warning

### Trust database

The trust database is `cmod/trust.toml` in the user's configuration directory: `~/.config/cmod/trust.toml` on Linux, `~/Library/Application Support/cmod/trust.toml` on macOS, `%APPDATA%\cmod\trust.toml` on Windows. It tracks:
- Git URLs of trusted dependencies
- Content hashes of previously fetched sources
- Signature verification status

### Bypassing trust checks

For development or when intentionally adding untrusted dependencies:

```bash
cmod resolve --untrusted
cmod build --untrusted
```

The `--untrusted` flag skips TOFU verification. Use with caution.

## Integrity Verification

### Verify dependencies

Check the integrity of all resolved dependencies:

```bash
cmod verify
```

This verifies:
- Content hashes match what's recorded in the lockfile
- Source files haven't been tampered with
- The lockfile integrity hash is valid

### Verify with signatures

```bash
cmod verify --signatures
```

Also checks the Git commit signatures (GPG or SSH) of the dependency checkouts at their locked commits. An invalid signature is an error; `--verbose` names each signer and each unsigned commit.

### Build-time verification

Verify lockfile integrity before building:

```bash
cmod build --verify
```

### Strict mode for CI

Combine `--locked` and `--verify` for maximum assurance in CI:

```bash
cmod build --locked --verify
```

This fails if:
- The lockfile is missing or outdated
- The integrity hash doesn't match
- Any dependency source has changed

## Signing Configuration

### Setting up signing

Configure signing in `cmod.toml`:

```toml
[security]
signing_key = "ABCD1234"          # Your signing key ID
signing_backend = "pgp"           # "pgp", "ssh", or "sigstore"
signature_policy = "warn"         # "none", "warn", or "require"
```

### Signing backends

| Backend | Key Type | Description |
|---------|----------|-------------|
| `pgp` | GPG key ID | Traditional PGP/GPG signing |
| `ssh` | SSH key path | Git SSH commit signing |
| `sigstore` | OIDC identity | Keyless signing via Sigstore/Fulcio |

### Sigstore configuration

For keyless signing with Sigstore:

```toml
[security]
signing_backend = "sigstore"
oidc_issuer = "https://accounts.google.com"
certificate_identity = "user@example.com"
```

### Signature policy

`signature_policy` sets how strictly `cmod build` and `cmod verify` treat dependencies they cannot verify:

| Policy | Behavior |
|--------|----------|
| `none` | No check (default) |
| `warn` | `cmod build` warns about git packages in `cmod.lock` without a content hash. `cmod verify` also checks the commit signature of each dependency checked out in `build/deps/`, and warns when it is unsigned or signed by an untrusted key |
| `require` | `cmod build` fails when a git package in `cmod.lock` has no content hash (exit code 3). `cmod verify` reports an error for each dependency checked out in `build/deps/` whose commit is unsigned or signed by an untrusted key |

Any other value stops the manifest from loading. `cmod emit-cmake` applies the same policy as `cmod build`.

`cmod build` checks content hashes only, never signatures: a hashed but unsigned dependency builds under `require`. An invalid signature is an error under both policies in `cmod verify`.

## Trusted Sources

Specify patterns for trusted Git sources:

```toml
[security]
trusted_sources = [
    "github.com/*",
    "gitlab.com/myorg/*",
]
verify_checksums = true
```

- `verify_checksums = true` — verify content hashes on every dependency fetch
- `trusted_sources` — wildcard patterns for sources that bypass extra scrutiny. URLs and patterns are compared as the resolver compares repositories (no scheme or user, `git@host:path` as `host/path`, the host's case ignored, no trailing `/` or `.git`), and matched by host and path segment: `github.com/*` matches the repositories on `github.com` (not `github.com.evil.com`), `org/*` the repositories under `org/` only, and `*` alone every URL that parses and every path dependency (only `*` matches a path dependency). A `*` anywhere else (`github.com*`, `org*`) matches nothing, and no pattern, not even `*`, matches a URL refused as ambiguous

## Build-time code

A package with `[[generate]]` tool steps runs programs during the build
(ADR 0006): the tool, built for your machine from its
`[build-dependencies]` entry, and everything that tool is built from (its
host closure). For your own packages that is like a hook. For a fetched
package (a git or vendored dependency, a path package inside one, or
anything those reach) it is a third party's program on your machine, so
it runs only when the root manifest names its repository:

```toml
[security]
build_tools = [
    "github.com/acme/calc",    # runs mkinc to generate calc/ops.inc
    "github.com/acme/mkinc",   # the tool
]
```

- Each entry is one repository, matched exactly against the URL the
  package was resolved from (after the same normalisation as
  `trusted_sources`: scheme, user, the host's case and a trailing `/` or
  `.git` do not matter). No patterns or prefixes: `github.com/acme`
  consents to nothing in `github.com/acme/calc`, and another repository
  whose package has the same name is not covered. A path sub-package is
  covered by its repository's entry. The checkout on disk must have been
  cloned from that repository, and be the locked commit: a checkout at
  another commit (moved by hand, say) runs nothing, and a vendored copy
  must match the checksums `cmod vendor` recorded.
- Only the root manifest's `[security]` counts; a dependency's is
  ignored. `--untrusted` does not bypass it.
- Without consent, every command that may run a step fails (exit code 3)
  before any tool is built or step runs, listing each package's URL,
  locked commit, steps (tool and arguments), the tool's whole host
  closure, and the exact line to add. A dry run fails the same way and
  runs nothing. `cmod compile-commands` warns and skips those steps. The
  LSP server never runs a step.
- **Changes need new consent.** The line consents to the commits locked
  when you add it. A later `cmod resolve`, `cmod update` or `cmod add`
  that moves one of these packages to another commit, or adds a package
  to the host closure of a tool already locked, fails and lists each
  change with its old and new commit; review them, then run it again
  with `--allow-build-tools`. A refused change leaves `cmod.lock` as it
  was and puts the checkouts in `build/deps/` back at its commits. A
  newly listed repository is consented to as it is locked.
- `cmod audit` lists every fetched package that runs at build time, with
  its role, URL, commit, steps and host closure, says whether
  `build_tools` lists it, and flags entries that match nothing.

**Consent is a review record, not a sandbox.** It makes the supported
way of running code at build time visible and opt-in; it does not stop a
hostile dependency. A consented tool runs with your permissions: it can
read and write anything you can, use the network, change other checkouts
under `build/deps/`, other host tools and the local artifact cache (which
other projects read and `cmod cache push` uploads), and read secrets in
files such as `~/.ssh`, `~/.git-credentials`, and on CI the token
`actions/checkout` leaves in `.git/config` unless `persist-credentials:
false`. A CI job that runs a consented tool runs it with the job's
credentials. The environment a step gets is cleared for determinism, not
for secrecy. A git dependency can also run programs through compiler
flags (`-B`, `-fplugin=`, `-fuse-ld=`, ...) with no entry anywhere; that
path stays open. Review what you list, and the lock diffs that move it.

## Publishing with Signatures

Sign release tags when publishing:

```bash
cmod publish --sign --push
```

Skip signing (overrides `[security]` config):

```bash
cmod publish --no-sign
```

## Dependency Auditing

Audit dependencies for security and quality issues:

```bash
cmod audit
```

It reads `cmod.toml` and `cmod.lock` and reports:

| Finding | Level |
|---|---|
| A declared dependency (any target's, or a build-dependency) missing from `cmod.lock` | error |
| A locked package without a pinned commit | warning |
| A dependency that follows a `branch` with no `rev` or `tag` | warning |
| A locked package the manifest does not declare (transitive, or left over) | info |
| More than 50 declared dependencies | info |
| Fetched packages that run code at build time, and whether `[security] build_tools` lists each (see [Build-time code](#build-time-code)) | warning |

It does not consult a vulnerability database.

## Software Bill of Materials (SBOM)

Generate an SBOM listing all dependencies and their versions:

```bash
cmod sbom                      # Print to stdout
cmod sbom -o sbom.json         # Write to file
```

The SBOM is a CycloneDX 1.5 JSON document. It includes:
- The package itself, and every package in `cmod.lock`, every target's included
- Each package's locked version, a package URL (`pkg:cmod/<name>@<version>?vcs_url=...`) and its repository as a `vcs` reference
- The SHA-256 content hash recorded in the lockfile
- The dependency relationships (`dependencies`)
- `"scope": "excluded"` for a package only build-dependencies reach

## Security Best Practices

1. **Always commit `cmod.lock`** — ensures reproducible builds with pinned versions
2. **Use `--locked` in CI** — prevents silent dependency updates
3. **Use `--verify` in CI** — catches lockfile tampering
4. **Enable `verify_checksums`** — verifies content on every fetch
5. **Set `signature_policy = "warn"` or `"require"`** — track unsigned dependencies
6. **Run `cmod audit` regularly** — catch unlocked, branch-tracking and build-time dependencies
7. **Generate SBOMs for releases** — `cmod sbom -o sbom.json`
8. **Review `cmod.lock` diffs in PRs** — catch unexpected dependency changes
9. **List build-time repositories one by one** — `[security] build_tools` is consent to run their code; use `--allow-build-tools` only after reviewing the changes it lists
