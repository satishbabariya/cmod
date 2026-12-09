use std::path::Path;

use git2::{Oid, Repository};
use semver::Version;

use cmod_core::error::CmodError;
use cmod_core::types::normalize_repo_url;

/// Allowed Git URL schemes for security.
const ALLOWED_SCHEMES: &[&str] = &["https://", "ssh://git@", "git@"];

/// Environment variable to allow file:// URLs (for testing only).
const ALLOW_LOCAL_GIT_URLS_ENV: &str = "CMOD_ALLOW_LOCAL_GIT_URLS";

/// Validate that a Git URL uses a secure protocol.
///
/// Only allows https://, ssh://git@, and git@ (SSH shorthand) schemes.
/// Rejects file://, git://, http://, and local paths which could be
/// used for unauthorized access or data exfiltration.
///
/// For testing purposes, set `CMOD_ALLOW_LOCAL_GIT_URLS=1` to allow file:// URLs.
///
/// A URL that could name two hosts, or two repositories on one host, is
/// refused first, whatever its scheme ([`normalize_repo_url`]).
fn validate_git_url(url: &str) -> Result<(), CmodError> {
    validate_git_url_with(url, local_git_urls_allowed())
}

/// Whether `CMOD_ALLOW_LOCAL_GIT_URLS` allows local Git URLs.
pub(crate) fn local_git_urls_allowed() -> bool {
    std::env::var(ALLOW_LOCAL_GIT_URLS_ENV).is_ok_and(|v| v == "1" || v == "true")
}

/// [`validate_git_url`], with local URLs allowed or not by `allow_local`
/// instead of the environment.
pub(crate) fn validate_git_url_with(url: &str, allow_local: bool) -> Result<(), CmodError> {
    // A URL that could name two hosts, or two repositories on one, is never
    // fetched: what is fetched must be what the resolver compared.
    normalize_repo_url(url)?;

    // Check for allowed schemes
    let has_allowed_scheme = ALLOWED_SCHEMES.iter().any(|scheme| url.starts_with(scheme));

    if has_allowed_scheme {
        return Ok(());
    }

    // Allow file:// URLs if explicitly enabled (for testing)
    if (url.starts_with("file://") || url.starts_with('/') || url.starts_with('.')) && allow_local {
        return Ok(());
    }

    // Provide specific error message for common insecure protocols
    if url.starts_with("http://") {
        return Err(CmodError::SecurityViolation {
            reason: format!(
                "insecure Git protocol: '{}' uses unencrypted HTTP. Use HTTPS instead.",
                url
            ),
        });
    }
    if url.starts_with("git://") {
        return Err(CmodError::SecurityViolation {
            reason: format!(
                "insecure Git protocol: '{}' uses unencrypted git://. Use HTTPS or SSH instead.",
                url
            ),
        });
    }
    if url.starts_with("file://") || url.starts_with('/') || url.starts_with('.') {
        return Err(CmodError::SecurityViolation {
            reason: format!(
                "local file paths not allowed as Git URLs: '{}'. Use a remote repository URL.",
                url
            ),
        });
    }

    Err(CmodError::SecurityViolation {
        reason: format!(
            "unsupported Git URL scheme: '{}'. Only HTTPS and SSH URLs are allowed.",
            url
        ),
    })
}

/// Fetch or open a Git repository.
///
/// If `dest` exists and is already a Git repo, fetches updates.
/// Otherwise, clones from `url`.
///
/// A repository in `dest` of another origin than `url` is an error, and is
/// left as it is: fetching its own origin would resolve `url`'s tags in the
/// other repository, and nothing here knows whether `dest` may be deleted
/// ([`fetch_checkout`] does).
///
/// Only allows secure protocols (HTTPS, SSH). Rejects file://, git://,
/// http://, and local paths for security.
pub fn fetch_repo(url: &str, dest: &Path) -> Result<Repository, CmodError> {
    // Validate URL before any network operations
    validate_git_url(url)?;

    if dest.exists() {
        let repo = if dest.join(".git").exists() {
            Repository::open(dest).map_err(|e| CmodError::GitError {
                reason: format!("failed to open repo at {}: {}", dest.display(), e),
            })?
        } else {
            // Bare repo or non-git directory — try opening as bare
            Repository::open_bare(dest).map_err(|e| CmodError::GitError {
                reason: format!("failed to open bare repo at {}: {}", dest.display(), e),
            })?
        };
        if let Some(origin) = other_origin(&repo, url) {
            return Err(CmodError::GitError {
                reason: format!(
                    "{} is a checkout of {}, not {}: remove it to fetch {} there",
                    dest.display(),
                    origin,
                    url,
                    url
                ),
            });
        }
        fetch_remote(&repo, "origin")?;
        Ok(repo)
    } else {
        clone_repo(url, dest)
    }
}

/// Fetch `url` into `dest`, the checkout of one package in `deps_dir`
/// (`build/deps/<name>`), as [`fetch_repo`] does, except that a checkout
/// of another repository that cmod cloned there (the same name, declared
/// with another URL before) is deleted and cloned again from `url`.
///
/// Nothing else is ever deleted: `dest` must be a directory directly in
/// `deps_dir`, not a link, holding a repository cmod cloned
/// ([`mark_cloned_by_cmod`]). Any other repository of another origin is an
/// error, as in [`fetch_repo`].
pub fn fetch_checkout(url: &str, deps_dir: &Path, dest: &Path) -> Result<Repository, CmodError> {
    validate_git_url(url)?;
    let replace =
        cmod_checkout(deps_dir, dest).is_some_and(|repo| other_origin(&repo, url).is_some());
    if replace {
        std::fs::remove_dir_all(dest)?;
    }
    fetch_repo(url, dest)
}

/// The repository in `dest` when it is a checkout cmod cloned there
/// itself, the only kind cmod ever replaces, moves or deletes: a directory
/// directly in `deps_dir`, not a link, whose own work tree it is, marked
/// by [`mark_cloned_by_cmod`]. `None` for anything else.
pub fn cmod_checkout(deps_dir: &Path, dest: &Path) -> Option<Repository> {
    let in_deps_dir = dest
        .file_name()
        .is_some_and(|name| deps_dir.join(name).as_os_str() == dest.as_os_str());
    let is_dir = std::fs::symlink_metadata(dest).is_ok_and(|meta| meta.is_dir());
    if !(in_deps_dir && is_dir && dest.join(".git").is_dir()) {
        return None;
    }
    Repository::open(dest)
        .ok()
        .filter(|repo| repo.workdir().is_some_and(|dir| same_dir(dir, dest)))
        .filter(cloned_by_cmod)
}

/// Whether `a` and `b` are one directory.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The git config key cmod sets in every repository it clones, so that
/// [`fetch_checkout`] replaces only those.
const CLONED_BY_CMOD: &str = "cmod.cloned";

/// Mark `repo` as a checkout cmod cloned (see [`CLONED_BY_CMOD`]).
fn mark_cloned_by_cmod(repo: &Repository) -> Result<(), git2::Error> {
    repo.config()?
        .open_level(git2::ConfigLevel::Local)?
        .set_bool(CLONED_BY_CMOD, true)
}

/// Whether cmod cloned `repo` ([`mark_cloned_by_cmod`]).
fn cloned_by_cmod(repo: &Repository) -> bool {
    repo.config()
        .and_then(|config| config.open_level(git2::ConfigLevel::Local))
        .and_then(|local| local.get_bool(CLONED_BY_CMOD))
        .unwrap_or(false)
}

/// The origin of `repo`, if it is another repository than `url`.
fn other_origin(repo: &Repository, url: &str) -> Option<String> {
    checkout_origin(repo).filter(|origin| !same_repository(origin, url))
}

/// The URL `repo` was cloned from, exactly as given then: its own
/// `remote.origin.url`, which [`clone_repo`] sets, as written (before any
/// `insteadOf` rewriting).
pub fn checkout_origin(repo: &Repository) -> Option<String> {
    repo.config()
        .and_then(|config| config.open_level(git2::ConfigLevel::Local))
        .and_then(|local| local.get_string("remote.origin.url"))
        .ok()
}

/// Whether `repo` is a checkout of the repository `url` names: it has an
/// origin, and that URL names the same repository ([`same_repository`]).
/// A checkout is reused for `url` only then.
pub fn is_checkout_of(repo: &Repository, url: &str) -> bool {
    checkout_origin(repo).is_some_and(|origin| same_repository(&origin, url))
}

/// Whether the URLs `a` and `b` name one repository ([`normalize_repo_url`]):
/// a URL that does not parse names none.
pub fn same_repository(a: &str, b: &str) -> bool {
    match (normalize_repo_url(a), normalize_repo_url(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Clone a repository, marked as cmod's ([`mark_cloned_by_cmod`]).
///
/// Validates URL security before cloning. Only HTTPS and SSH are allowed.
fn clone_repo(url: &str, dest: &Path) -> Result<Repository, CmodError> {
    // Validate URL (double-check even if called from fetch_repo)
    validate_git_url(url)?;

    std::fs::create_dir_all(dest)?;
    let repo = Repository::clone(url, dest).map_err(|e| CmodError::GitRepoNotFound {
        url: format!("{}: {}", url, e),
    })?;
    mark_cloned_by_cmod(&repo).map_err(|e| CmodError::GitError {
        reason: format!("failed to configure {}: {}", dest.display(), e),
    })?;
    Ok(repo)
}

/// Fetch updates from a remote.
fn fetch_remote(repo: &Repository, remote_name: &str) -> Result<(), CmodError> {
    let mut remote = repo
        .find_remote(remote_name)
        .map_err(|e| CmodError::GitError {
            reason: format!("remote '{}' not found: {}", remote_name, e),
        })?;

    remote
        .fetch(&[] as &[&str], None, None)
        .map_err(|e| CmodError::GitError {
            reason: format!("fetch failed: {}", e),
        })?;

    Ok(())
}

/// List all tags in a repository that look like semver versions.
pub fn list_version_tags(repo: &Repository) -> Result<Vec<(Version, Oid)>, CmodError> {
    let mut versions = Vec::new();

    let tags = repo.tag_names(None).map_err(|e| CmodError::GitError {
        reason: format!("failed to list tags: {}", e),
    })?;

    for tag_name in tags.iter().flatten() {
        // Strip 'v' prefix and try to parse as semver
        let version_str = tag_name.strip_prefix('v').unwrap_or(tag_name);
        if let Ok(version) = Version::parse(version_str) {
            // Resolve the tag to a commit OID via revparse
            if let Ok(obj) = repo.revparse_single(&format!("refs/tags/{}", tag_name)) {
                let commit_oid = obj
                    .peel_to_commit()
                    .map(|c| c.id())
                    .unwrap_or_else(|_| obj.id());
                versions.push((version, commit_oid));
            }
        }
    }

    versions.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(versions)
}

/// Resolve a branch name to a commit OID.
pub fn resolve_branch(repo: &Repository, branch: &str) -> Result<Oid, CmodError> {
    // Try remote branch first
    let refname = format!("refs/remotes/origin/{}", branch);
    if let Ok(reference) = repo.find_reference(&refname) {
        if let Some(oid) = reference.target() {
            return Ok(oid);
        }
    }

    // Try local branch
    let refname = format!("refs/heads/{}", branch);
    if let Ok(reference) = repo.find_reference(&refname) {
        if let Some(oid) = reference.target() {
            return Ok(oid);
        }
    }

    Err(CmodError::GitRefNotFound {
        reference: branch.to_string(),
        url: "local".to_string(),
    })
}

/// Return `commit` if it is `tip` or an ancestor of `tip`.
///
/// Used to keep a locked branch commit while it is still part of the
/// branch's history. Unknown or malformed commits yield `None`.
pub fn commit_reachable_from(repo: &Repository, commit: &str, tip: Oid) -> Option<Oid> {
    let oid = Oid::from_str(commit).ok()?;
    if oid == tip || repo.graph_descendant_of(tip, oid).unwrap_or(false) {
        Some(oid)
    } else {
        None
    }
}

/// Resolve an exact commit hash (prefix match).
pub fn resolve_commit(repo: &Repository, rev: &str) -> Result<Oid, CmodError> {
    let obj = repo
        .revparse_single(rev)
        .map_err(|e| CmodError::GitRefNotFound {
            reference: rev.to_string(),
            url: format!("revparse failed: {}", e),
        })?;

    Ok(obj
        .peel_to_commit()
        .map(|c| c.id())
        .unwrap_or_else(|_| obj.id()))
}

/// Get the short hash (first 8 chars) of an OID.
///
/// Uses safe string slicing to avoid panics on malformed OIDs.
pub fn short_hash(oid: &Oid) -> String {
    let full = oid.to_string();
    full.chars().take(8).collect()
}

/// Get the date of a commit as YYYYMMDD.
///
/// Logs a warning if the commit has an invalid timestamp and falls back
/// to the current date to avoid cache key collisions.
pub fn commit_date(repo: &Repository, oid: Oid) -> Result<String, CmodError> {
    let commit = repo.find_commit(oid).map_err(|e| CmodError::GitError {
        reason: format!("commit not found: {}", e),
    })?;

    let time = commit.time();
    let secs = time.seconds();
    let dt = match chrono::DateTime::from_timestamp(secs, 0) {
        Some(dt) => dt,
        None => {
            // Log warning about invalid timestamp - use eprintln for now
            // In production, this should use a proper logging framework
            eprintln!(
                "warning: commit {} has invalid timestamp ({}), using current date",
                short_hash(&oid),
                secs
            );
            // Fall back to current time instead of UNIX_EPOCH to avoid cache collisions
            chrono::Utc::now()
        }
    };
    Ok(dt.format("%Y%m%d").to_string())
}

/// Checkout a specific commit into the working directory of a repo.
pub fn checkout_commit(repo: &Repository, oid: Oid) -> Result<(), CmodError> {
    let commit = repo.find_commit(oid).map_err(|e| CmodError::GitError {
        reason: format!("commit not found: {}", e),
    })?;

    let tree = commit.tree().map_err(|e| CmodError::GitError {
        reason: format!("failed to get tree: {}", e),
    })?;

    repo.checkout_tree(
        tree.as_object(),
        Some(git2::build::CheckoutBuilder::new().force()),
    )
    .map_err(|e| CmodError::GitError {
        reason: format!("checkout failed: {}", e),
    })?;

    repo.set_head_detached(oid)
        .map_err(|e| CmodError::GitError {
            reason: format!("failed to detach HEAD: {}", e),
        })?;

    Ok(())
}

/// Compute a SHA-256 content hash for the files in a repository at a given commit.
pub fn content_hash_at_commit(repo: &Repository, oid: Oid) -> Result<String, CmodError> {
    use sha2::{Digest, Sha256};

    let commit = repo.find_commit(oid).map_err(|e| CmodError::GitError {
        reason: format!("commit not found: {}", e),
    })?;

    let tree = commit.tree().map_err(|e| CmodError::GitError {
        reason: format!("failed to get tree: {}", e),
    })?;

    let mut hasher = Sha256::new();

    // Walk the tree and hash all blob contents
    tree.walk(git2::TreeWalkMode::PreOrder, |dir, entry| {
        if let Some(git2::ObjectType::Blob) = entry.kind() {
            if let Ok(blob) = repo.find_blob(entry.id()) {
                hasher.update(dir.as_bytes());
                if let Some(name) = entry.name() {
                    hasher.update(name.as_bytes());
                }
                hasher.update(blob.content());
            }
        }
        git2::TreeWalkResult::Ok
    })
    .map_err(|e| CmodError::GitError {
        reason: format!("tree walk failed: {}", e),
    })?;

    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository in `dir` whose origin is `origin`, with a file `KEEP`;
    /// marked as a checkout cmod cloned when `cloned_by_cmod`.
    fn checkout_of(dir: &Path, origin: &str, cloned_by_cmod: bool) {
        let repo = Repository::init(dir).unwrap();
        repo.remote("origin", origin).unwrap();
        std::fs::write(dir.join("KEEP"), "mine\n").unwrap();
        if cloned_by_cmod {
            mark_cloned_by_cmod(&repo).unwrap();
        }
    }

    /// A URL git and the comparison could read as two hosts is never
    /// cloned, though it starts with an allowed scheme.
    #[test]
    fn validate_git_url_rejects_ambiguous_urls() {
        for url in [
            "https://evil.com?@good.com/x",
            "https://evil.com#@good.com/x",
            "ssh://git@evil.com?@good.com/x",
            "git@a@good.com:x",
            "https://github.com/org/../evil/x",
        ] {
            assert!(
                matches!(
                    validate_git_url(url),
                    Err(CmodError::SecurityViolation { .. })
                ),
                "{url}"
            );
        }
        assert!(validate_git_url("https://github.com/fmtlib/fmt.git").is_ok());
        assert!(validate_git_url("git@github.com:fmtlib/fmt.git").is_ok());
    }

    /// A checkout is one of a repository only when its origin, the URL it
    /// was cloned from, parses and names that repository.
    #[test]
    fn is_checkout_of_compares_the_parsed_origin() {
        let tmp = tempfile::TempDir::new().unwrap();
        for (origin, url, expected) in [
            (
                Some("git@GitHub.com:org/x.git"),
                "https://github.com/org/x",
                true,
            ),
            (
                Some("https://github.com/org/x"),
                "https://github.com/org/y",
                false,
            ),
            (
                Some("https://evil.com?@github.com/org/x"),
                "https://github.com/org/x",
                false,
            ),
            (None, "https://github.com/org/x", false),
        ] {
            let dir = tmp.path().join(format!("{}", expected as u8));
            let _ = std::fs::remove_dir_all(&dir);
            let repo = Repository::init(&dir).unwrap();
            if let Some(origin) = origin {
                repo.remote("origin", origin).unwrap();
            }
            assert_eq!(is_checkout_of(&repo, url), expected, "{origin:?} {url}");
        }
    }

    /// `fetch_repo` never deletes: a checkout of another repository than
    /// the URL is an error, and stays as it is.
    #[test]
    fn fetch_repo_keeps_a_checkout_of_another_repository() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dest = tmp.path().join("deps/zz");
        checkout_of(&dest, "https://example.invalid/good", true);
        let err = fetch_repo("https://example.invalid/evil", &dest)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("example.invalid/good") && err.contains("example.invalid/evil"),
            "{err}"
        );
        assert!(dest.join("KEEP").is_file());
    }

    /// `fetch_checkout` replaces a checkout of another repository only
    /// when it is one cmod cloned, directly in the checkouts' directory:
    /// never the directory above it, a link out of it, or a repository
    /// someone else put there.
    #[test]
    fn fetch_checkout_replaces_only_its_own_checkouts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("proj");
        let deps = project.join("vendor");
        std::fs::create_dir_all(&deps).unwrap();
        checkout_of(&project, "https://example.invalid/other", true);
        let evil = "https://example.invalid/evil";

        assert!(fetch_checkout(evil, &deps, &deps.join("..")).is_err());
        assert!(fetch_checkout(evil, &deps, &deps.join(".")).is_err());
        assert!(project.join("KEEP").is_file());

        let theirs = deps.join("zz");
        checkout_of(&theirs, "https://example.invalid/good", false);
        assert!(fetch_checkout(evil, &deps, &theirs).is_err());
        assert!(theirs.join("KEEP").is_file());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&project, deps.join("link")).unwrap();
            assert!(fetch_checkout(evil, &deps, &deps.join("link")).is_err());
            assert!(project.join("KEEP").is_file());
        }

        // cmod's own checkout of another repository is cloned again (which
        // fails here, as the URL is not reachable).
        let own = deps.join("yy");
        checkout_of(&own, "https://example.invalid/good", true);
        let _ = fetch_checkout(evil, &deps, &own);
        assert!(!own.join("KEEP").exists());
        assert!(project.join("KEEP").is_file());
    }
}
