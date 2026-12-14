# Publishing & Releasing

cmod publishes releases by creating Git tags. This guide covers the publishing workflow, signing, and SBOM generation.

## How Publishing Works

In cmod, publishing means creating a Git tag that marks a specific version of your module. Since Git is the registry, a published tag is how consumers discover and resolve your module's versions.

## Publishing a Release

### Dry run

Preview what would happen without creating or pushing the tag:

```bash
cmod publish --dry-run
```

This validates:
- The manifest is well-formed
- The version follows semver
- `package.description` and `package.license` are set
- Governance policies pass (unless `--skip-governance`): a description and a license, a semver version, a name of allowed length, and not `std`, `stdx` or a name under them
- The working tree is clean, and the tag does not exist yet

If governance validation fails, the output will show specific issues. Use `--skip-governance` to bypass these checks.

A dry run still runs the [`pre-publish` hook](#pre-publish-hooks), and anything the hook changes stays changed.

### Create the release tag

```bash
cmod publish
```

This creates the Git tag `v<version>` from `package.version` in `cmod.toml` (`v0.1.0` for `0.1.0`).

### Push to remote

```bash
cmod publish --push
```

Creates the tag and pushes it to the `origin` remote.

### Sign the release

```bash
cmod publish --sign --push
```

Signs the release using the signing backend configured in `[security]`. A release is signed whenever `[security] signing_key` is set, unless `--no-sign` is given. With `pgp`, the tag is a signed Git tag (`git tag -s`). With `ssh` or `sigstore`, the tag is an unsigned annotated tag, and the signature is written to a separate file, `v<version>.sig`, in the current directory; `--push` pushes the tag but not that file, so the pushed tag cannot be verified as a signed Git tag:

```toml
[security]
signing_key = "ABCD1234"
signing_backend = "pgp"    # "pgp", "ssh", or "sigstore"
```

### Skip signing

If signing is configured but you want to skip it for a specific release:

```bash
cmod publish --no-sign
```

`--sign` and `--no-sign` are mutually exclusive.

### Skip governance checks

```bash
cmod publish --skip-governance
```

Bypasses governance policy validation (useful for hotfixes).

## Publish Configuration

```toml
[publish]
registry = "https://github.com/cmod-registry/index"   # Registry index repository
include = ["src/**", "cmod.toml", "LICENSE"]          # Listed by cmod publish --verbose
exclude = ["tests/**", ".git", "*.tmp"]               # Listed by cmod publish --verbose
```

A release is the tag; consumers fetch your repository at it, as for any git dependency. `include` and `exclude` are only listed with `--verbose`, and `[publish] tags` is not read: these keys are **experimental** (ADR 0010, section 3), like `cmod publish` itself.

### Registry index

Without `[publish] registry`, the release is the tag alone. With it, after tagging, `cmod publish` adds the release (name, version, tag, commit, description, license) to the registry's `index.json`, kept in a Git repository. `cmod search` reads the index at `https://github.com/cmod-registry/index`. If the update fails, `cmod publish` warns, still reports the release as published and exits 0: the tag exists, but the registry does not list the release. Check the output for `failed to publish to registry`. Running `cmod publish` again stops at the existing tag, so add the entry yourself: for any failure but a refused registry URL, cmod prints the entry to add to `index.json` in a pull request against the registry. A registry URL must be `https://`, `ssh://git@host/...` or `git@host:...`; `http://`, `git://` and local paths are refused (a local one is allowed with `CMOD_ALLOW_LOCAL_GIT_URLS=1`).

`cmod registry validate <index.json> [--against <base index.json>]` checks an index against the same governance rules, and with `--against` that no listing or version row was deleted (a yank sets `"yanked": true`).

## Pre-Publish Hooks

Run validation scripts before publishing:

```toml
[hooks]
pre-publish = "./scripts/validate-release.sh"
```

The hook runs with `sh -c` in the project root before the tag is created, and also on `cmod publish --dry-run`. A non-zero exit code aborts the publish.

## SBOM Generation

Generate a Software Bill of Materials for your release:

```bash
cmod sbom                      # Print to stdout
cmod sbom -o sbom.json         # Write to file
```

Include SBOM generation in your release workflow:

```bash
cmod sbom -o sbom.json
cmod publish --sign --push
```

## Release Checklist

1. Update `package.version` in `cmod.toml`
2. Run tests: `cmod test`
3. Verify dependencies: `cmod verify --signatures`
4. Audit dependencies: `cmod audit`
5. Generate SBOM: `cmod sbom -o sbom.json`
6. Dry run: `cmod publish --dry-run`
7. Publish: `cmod publish --sign --push`
