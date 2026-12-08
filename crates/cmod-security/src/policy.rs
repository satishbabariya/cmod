//! Security policy enforcement for cmod.
//!
//! Evaluates the `[security]` manifest section against lockfile packages
//! to enforce signature requirements, source restrictions, and trust levels.

use cmod_core::error::CmodError;
use cmod_core::lockfile::LockedPackage;
use cmod_core::manifest::Security;
use cmod_core::types::{normalize_repo_url, sanitize_package_name_for_path};

use crate::trust::TrustDb;
use crate::verify::{verify_locked_package, SignatureStatus};

/// A security policy derived from the `[security]` section of `cmod.toml`.
#[derive(Debug, Clone)]
pub struct SecurityPolicy {
    /// Signature requirement: "none", "warn", "require".
    pub signature_policy: SignatureRequirement,
    /// Allowed source URL patterns (glob-style). Empty = allow all.
    pub allowed_sources: Vec<String>,
    /// Whether to verify content hashes.
    pub verify_checksums: bool,
    /// Trusted source patterns from the manifest.
    pub trusted_sources: Vec<String>,
}

/// Signature enforcement level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureRequirement {
    /// No signature checking.
    None,
    /// Warn on unsigned/untrusted commits but don't fail.
    Warn,
    /// Require valid signatures on all dependencies.
    Require,
}

impl SignatureRequirement {
    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "require" => SignatureRequirement::Require,
            "warn" => SignatureRequirement::Warn,
            _ => SignatureRequirement::None,
        }
    }
}

/// Result of enforcing a policy on a single package.
#[derive(Debug, Clone)]
pub struct PolicyViolation {
    pub package: String,
    pub severity: ViolationSeverity,
    pub reason: String,
}

/// Severity of a policy violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationSeverity {
    /// Non-blocking warning.
    Warning,
    /// Blocking error.
    Error,
}

impl SecurityPolicy {
    /// Create a policy from the manifest's `[security]` section.
    pub fn from_manifest(security: Option<&Security>) -> Self {
        match security {
            Some(sec) => SecurityPolicy {
                signature_policy: sec
                    .signature_policy
                    .as_deref()
                    .map(SignatureRequirement::parse)
                    .unwrap_or(SignatureRequirement::None),
                allowed_sources: sec.trusted_sources.clone(),
                verify_checksums: sec.verify_checksums.unwrap_or(false),
                trusted_sources: sec.trusted_sources.clone(),
            },
            None => SecurityPolicy::default(),
        }
    }

    /// Enforce this policy against all locked packages.
    ///
    /// Returns a list of policy violations. Depending on the violation severity,
    /// the caller decides whether to abort or just warn.
    pub fn enforce(
        &self,
        packages: &[LockedPackage],
        deps_dir: &std::path::Path,
        trust_db: Option<&TrustDb>,
    ) -> Vec<PolicyViolation> {
        let mut violations = Vec::new();

        for pkg in packages {
            // 1. Check source restrictions
            if !self.allowed_sources.is_empty() {
                if let Some(ref repo_url) = pkg.repo {
                    if !self.source_is_allowed(repo_url) {
                        violations.push(PolicyViolation {
                            package: pkg.name.clone(),
                            severity: ViolationSeverity::Error,
                            reason: format!(
                                "source '{}' is not in the allowed sources list",
                                repo_url
                            ),
                        });
                    }
                }
            }

            // 2. Check trust database
            if let Some(db) = trust_db {
                if !db.is_trusted(&pkg.name) {
                    violations.push(PolicyViolation {
                        package: pkg.name.clone(),
                        severity: ViolationSeverity::Warning,
                        reason: "package is not in the trust database".to_string(),
                    });
                }
            }

            // 3. Check content hash presence when checksums are required
            if self.verify_checksums && pkg.hash.is_none() && pkg.source.as_deref() == Some("git") {
                violations.push(PolicyViolation {
                    package: pkg.name.clone(),
                    severity: ViolationSeverity::Warning,
                    reason: "no content hash recorded; re-run `cmod resolve`".to_string(),
                });
            }

            // 4. Check signature policy
            if self.signature_policy != SignatureRequirement::None {
                let severity = match self.signature_policy {
                    SignatureRequirement::Require => ViolationSeverity::Error,
                    SignatureRequirement::Warn => ViolationSeverity::Warning,
                    SignatureRequirement::None => continue,
                };

                let repo_path = deps_dir.join(sanitize_package_name_for_path(&pkg.name));
                if !repo_path.exists() {
                    // Can't check signature if repo not checked out
                    continue;
                }

                match verify_locked_package(pkg, &repo_path, true) {
                    Ok(result) => match &result.signature_status {
                        SignatureStatus::Valid { .. } => {
                            // OK — valid signature
                        }
                        SignatureStatus::Untrusted { signer } => {
                            violations.push(PolicyViolation {
                                package: pkg.name.clone(),
                                severity,
                                reason: format!("signed by untrusted key: {}", signer),
                            });
                        }
                        SignatureStatus::Unsigned => {
                            violations.push(PolicyViolation {
                                package: pkg.name.clone(),
                                severity,
                                reason: "commit is unsigned".to_string(),
                            });
                        }
                        SignatureStatus::Invalid { reason } => {
                            violations.push(PolicyViolation {
                                package: pkg.name.clone(),
                                severity: ViolationSeverity::Error,
                                reason: format!("invalid signature: {}", reason),
                            });
                        }
                    },
                    Err(e) => {
                        violations.push(PolicyViolation {
                            package: pkg.name.clone(),
                            severity,
                            reason: format!("could not verify signature: {}", e),
                        });
                    }
                }
            }
        }

        violations
    }

    /// Check if a source URL matches the allowed sources patterns.
    fn source_is_allowed(&self, url: &str) -> bool {
        if self.allowed_sources.is_empty() {
            return true;
        }

        for pattern in &self.allowed_sources {
            if source_matches_pattern(url, pattern) {
                return true;
            }
        }

        false
    }

    /// Check if this policy has any enforcement enabled.
    pub fn is_active(&self) -> bool {
        self.signature_policy != SignatureRequirement::None
            || !self.allowed_sources.is_empty()
            || self.verify_checksums
    }

    /// Return true if any violations are errors (blocking).
    pub fn has_errors(violations: &[PolicyViolation]) -> bool {
        violations
            .iter()
            .any(|v| v.severity == ViolationSeverity::Error)
    }

    /// Convert violations to a CmodError if there are any errors.
    pub fn to_error(violations: &[PolicyViolation]) -> Result<(), CmodError> {
        let errors: Vec<&PolicyViolation> = violations
            .iter()
            .filter(|v| v.severity == ViolationSeverity::Error)
            .collect();

        if errors.is_empty() {
            Ok(())
        } else {
            let messages: Vec<String> = errors
                .iter()
                .map(|v| format!("{}: {}", v.package, v.reason))
                .collect();
            Err(CmodError::SecurityViolation {
                reason: messages.join("; "),
            })
        }
    }
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        SecurityPolicy {
            signature_policy: SignatureRequirement::None,
            allowed_sources: Vec::new(),
            verify_checksums: false,
            trusted_sources: Vec::new(),
        }
    }
}

/// Consent for fetched packages to run code at build time (ADR 0006
/// section 9): the root manifest's `[security] build_tools`.
///
/// Each entry names one repository. A package is covered only when the
/// URL it was resolved from (its lock entry's `repo`), normalised
/// ([`normalize_repo_url`]), is exactly an entry's normalised URL: never by
/// its name, by a prefix or by a pattern. A path sub-package is covered by
/// the entry of the repository whose checkout holds it. The list is
/// independent of `trusted_sources`, which says where packages may come
/// from, not which may run code.
///
/// Only the root's `[security]` is ever turned into one: a dependency's
/// list consents to nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildToolsPolicy {
    /// Each entry as written, with its normalised URL.
    entries: Vec<(String, String)>,
}

impl BuildToolsPolicy {
    /// The consent the root manifest's `[security]` gives. An entry that is
    /// not one repository URL is an error naming it
    /// ([`Security::check_build_tools`]).
    pub fn from_manifest(security: Option<&Security>) -> Result<Self, CmodError> {
        let Some(security) = security else {
            return Ok(BuildToolsPolicy::default());
        };
        security.check_build_tools()?;
        let entries = security
            .build_tools
            .iter()
            .map(|entry| Ok((entry.clone(), normalize_repo_url(entry)?)))
            .collect::<Result<_, CmodError>>()?;
        Ok(BuildToolsPolicy { entries })
    }

    /// Whether a package resolved from the repository `locked_repo` (its
    /// lock entry's URL, or for a path sub-package that of the repository
    /// holding it) may run code at build time. `checkout_origin` is the URL
    /// its checkout on disk was cloned from, when it is a git checkout:
    /// that must name the same repository, so a checkout of another
    /// repository is never run under this one's consent. A path URL
    /// (`path:...`) or one that does not parse is never covered.
    pub fn covers(&self, locked_repo: &str, checkout_origin: Option<&str>) -> bool {
        if locked_repo.starts_with("path:") {
            return false;
        }
        let Ok(repo) = normalize_repo_url(locked_repo) else {
            return false;
        };
        if let Some(origin) = checkout_origin {
            if normalize_repo_url(origin).ok().as_deref() != Some(repo.as_str()) {
                return false;
            }
        }
        self.entries.iter().any(|(_, entry)| *entry == repo)
    }

    /// The entries (as written) that name none of `repos` (lock URLs):
    /// consent given to nothing this build uses, which `cmod audit` flags.
    pub fn unmatched<'a>(&'a self, repos: &[&str]) -> Vec<&'a str> {
        let used: Vec<String> = repos
            .iter()
            .filter_map(|r| normalize_repo_url(r).ok())
            .collect();
        self.entries
            .iter()
            .filter(|(_, entry)| !used.contains(entry))
            .map(|(written, _)| written.as_str())
            .collect()
    }

    /// The entries, as written.
    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(written, _)| written.as_str())
    }

    /// Whether there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The `build_tools` entry that consents to the repository `repo` (a lock
/// URL): its normalised URL, or `repo` itself when it does not parse.
pub fn build_tools_entry(repo: &str) -> String {
    normalize_repo_url(repo).unwrap_or_else(|_| repo.to_string())
}

/// Match a URL against a glob-like source pattern.
///
/// Both are parsed strictly and compared as the resolver compares
/// repositories ([`normalize_repo_url`]), so a scheme, a user,
/// `git@host:path`, the host's case and a trailing `/` or `.git` make no
/// difference, and then matched segment by segment: the host (with its
/// port) exactly, then each path segment. Supports:
/// - `github.com/*` → matches any repo on github.com (not `github.com.evil.com`)
/// - `github.com/myorg/*` → matches any repo under myorg (not `myorg2`)
/// - `*` → matches every URL that parses, and every path dependency
/// - Exact URL match
///
/// A `*` anywhere else (`github.com*`, `github.com/org*`) matches nothing,
/// as does a URL or pattern that does not parse.
///
/// A path dependency's lock entry (`path:../sibling`) is no URL: nothing
/// clones it, so it is not parsed as one, and only `*` matches it.
fn source_matches_pattern(url: &str, pattern: &str) -> bool {
    let pattern = pattern.trim();
    if url.starts_with("path:") {
        return pattern == "*";
    }
    let Ok(url) = normalize_repo_url(url) else {
        return false;
    };
    if pattern == "*" {
        return true;
    }
    // `prefix/*`: the repositories below `prefix`.
    let (prefix, below) = match pattern.strip_suffix("/*") {
        Some(prefix) => (prefix, true),
        None => (pattern, false),
    };
    if prefix.contains('*') {
        return false;
    }
    let Ok(prefix) = normalize_repo_url(prefix) else {
        return false;
    };
    let url: Vec<&str> = url.split('/').collect();
    let prefix: Vec<&str> = prefix.split('/').collect();
    if below {
        url.len() > prefix.len() && url.starts_with(&prefix)
    } else {
        url == prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_signature_requirement_from_str() {
        assert_eq!(
            SignatureRequirement::parse("require"),
            SignatureRequirement::Require
        );
        assert_eq!(
            SignatureRequirement::parse("warn"),
            SignatureRequirement::Warn
        );
        assert_eq!(
            SignatureRequirement::parse("none"),
            SignatureRequirement::None
        );
        assert_eq!(
            SignatureRequirement::parse("anything"),
            SignatureRequirement::None
        );
    }

    #[test]
    fn test_source_matches_pattern() {
        assert!(source_matches_pattern(
            "https://github.com/fmtlib/fmt",
            "github.com/*"
        ));
        assert!(source_matches_pattern(
            "https://github.com/myorg/mylib",
            "github.com/myorg/*"
        ));
        assert!(!source_matches_pattern(
            "https://gitlab.com/myorg/mylib",
            "github.com/*"
        ));
        assert!(source_matches_pattern("https://github.com/fmtlib/fmt", "*"));
        assert!(source_matches_pattern(
            "https://github.com/fmtlib/fmt.git",
            "github.com/fmtlib/fmt"
        ));
    }

    /// Patterns match as the resolver compares repositories: SSH and
    /// HTTPS URLs of one repository are the same source, and `org/*` is
    /// the repositories under `org`, not every name starting with it.
    #[test]
    fn test_source_matches_pattern_normalised() {
        for url in [
            "git@github.com:myorg/lib.git",
            "ssh://git@github.com/myorg/lib",
            "https://GitHub.com/myorg/lib/",
        ] {
            assert!(source_matches_pattern(url, "github.com/myorg/*"), "{url}");
            assert!(
                source_matches_pattern(url, "https://github.com/myorg/lib.git"),
                "{url}"
            );
        }
        assert!(!source_matches_pattern(
            "https://github.com/myorg2/lib",
            "github.com/myorg/*"
        ));
        assert!(!source_matches_pattern(
            "https://github.com/MyOrg/lib",
            "github.com/myorg/*"
        ));
    }

    /// A pattern matches the strictly parsed host and path segment by
    /// segment, never as a string prefix: `github.com*` used to match
    /// `github.com.evil.com/...` and `github.com/org*` the repositories of
    /// `org-evil`. A `*` that is not the whole last segment matches nothing,
    /// and neither does a URL that does not parse.
    #[test]
    fn test_source_matches_pattern_by_host_and_segments() {
        for (url, pattern) in [
            ("https://github.com.evil.com/x", "github.com*"),
            ("https://github.com:8443/x", "github.com*"),
            ("https://github.com/myorg-evil/x", "github.com/myorg*"),
            ("https://github.com/myorg/x", "github.com/my*/x"),
            ("https://github.com/myorg", "github.com/myorg/*"),
            ("https://github.com/myorg/../evil/x", "github.com/myorg/*"),
            ("https://evil.com?@github.com/myorg/x", "github.com/myorg/*"),
            ("git@evil.com:github.com/myorg/x", "github.com/myorg/*"),
            ("https://github.com/myorg/x", "github.com/myorg/../*"),
            ("https://evil.com?@good.com/x", "*"),
        ] {
            assert!(!source_matches_pattern(url, pattern), "{url} {pattern}");
        }
        for (url, pattern) in [
            ("https://github.com/myorg/x", "github.com/*"),
            ("https://github.com/myorg/x", "github.com/myorg/*"),
            ("https://github.com/myorg/sub/x", "github.com/myorg/*"),
            ("git@GitHub.com:myorg/x.git", "https://github.com/myorg/*"),
            ("https://github.com/myorg/x", "git@github.com:myorg/x"),
            ("https://evil.com/x", "*"),
        ] {
            assert!(source_matches_pattern(url, pattern), "{url} {pattern}");
        }
    }

    #[test]
    fn test_default_policy_is_inactive() {
        let policy = SecurityPolicy::default();
        assert!(!policy.is_active());
    }

    #[test]
    fn test_policy_from_manifest() {
        let sec = Security {
            signing_key: None,
            signing_backend: None,
            verify_checksums: Some(true),
            trusted_sources: vec!["github.com/*".to_string()],
            signature_policy: Some("require".to_string()),
            oidc_issuer: None,
            certificate_identity: None,
            build_tools: vec![],
        };
        let policy = SecurityPolicy::from_manifest(Some(&sec));
        assert!(policy.is_active());
        assert_eq!(policy.signature_policy, SignatureRequirement::Require);
        assert!(policy.verify_checksums);
        assert_eq!(policy.allowed_sources.len(), 1);
    }

    #[test]
    fn test_enforce_allowed_sources() {
        let policy = SecurityPolicy {
            allowed_sources: vec!["github.com/myorg/*".to_string()],
            ..SecurityPolicy::default()
        };

        let packages = vec![
            LockedPackage {
                name: "good-dep".to_string(),
                version: "1.0.0".to_string(),
                source: Some("git".to_string()),
                repo: Some("https://github.com/myorg/good-dep".to_string()),
                commit: None,
                hash: None,
                toolchain: None,
                targets: std::collections::BTreeMap::new(),
                deps: vec![],
                features: vec![],
                build_deps: Vec::new(),
            },
            LockedPackage {
                name: "bad-dep".to_string(),
                version: "1.0.0".to_string(),
                source: Some("git".to_string()),
                repo: Some("https://gitlab.com/evil/bad-dep".to_string()),
                commit: None,
                hash: None,
                toolchain: None,
                targets: std::collections::BTreeMap::new(),
                deps: vec![],
                features: vec![],
                build_deps: Vec::new(),
            },
        ];

        let violations = policy.enforce(&packages, std::path::Path::new("/tmp"), None);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].package, "bad-dep");
        assert_eq!(violations[0].severity, ViolationSeverity::Error);
    }

    /// A path dependency's lock entry (`path:../x`) is no git URL, and
    /// nothing clones it: `*` allows it, as it did before URLs were parsed,
    /// while a narrower pattern still does not.
    #[test]
    fn test_enforce_star_allows_path_dependencies() {
        let package = |repo: &str| LockedPackage {
            name: "sibling".to_string(),
            version: "0.1.0".to_string(),
            source: Some("git".to_string()),
            repo: Some(repo.to_string()),
            commit: Some("local".to_string()),
            hash: Some("local".to_string()),
            toolchain: None,
            targets: std::collections::BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        };
        let packages = vec![
            package("path:../sibling"),
            package("path:..\\sibling"),
            package("path:C:\\src\\sibling"),
            package("path:libs/local"),
        ];
        let star = SecurityPolicy {
            allowed_sources: vec!["*".to_string()],
            ..SecurityPolicy::default()
        };
        let violations = star.enforce(&packages, std::path::Path::new("/tmp"), None);
        assert!(violations.is_empty(), "{violations:?}");

        let narrow = SecurityPolicy {
            allowed_sources: vec!["github.com/*".to_string()],
            ..SecurityPolicy::default()
        };
        let violations = narrow.enforce(&packages, std::path::Path::new("/tmp"), None);
        assert_eq!(violations.len(), packages.len(), "{violations:?}");
    }

    #[test]
    fn test_enforce_checksum_warning() {
        let policy = SecurityPolicy {
            verify_checksums: true,
            ..SecurityPolicy::default()
        };

        let packages = vec![LockedPackage {
            name: "no-hash".to_string(),
            version: "1.0.0".to_string(),
            source: Some("git".to_string()),
            repo: None,
            commit: None,
            hash: None,
            toolchain: None,
            targets: std::collections::BTreeMap::new(),
            deps: vec![],
            features: vec![],
            build_deps: Vec::new(),
        }];

        let violations = policy.enforce(&packages, std::path::Path::new("/tmp"), None);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].severity, ViolationSeverity::Warning);
    }

    #[test]
    fn test_has_errors() {
        let warnings_only = vec![PolicyViolation {
            package: "pkg".to_string(),
            severity: ViolationSeverity::Warning,
            reason: "test".to_string(),
        }];
        assert!(!SecurityPolicy::has_errors(&warnings_only));

        let with_error = vec![PolicyViolation {
            package: "pkg".to_string(),
            severity: ViolationSeverity::Error,
            reason: "test".to_string(),
        }];
        assert!(SecurityPolicy::has_errors(&with_error));
    }

    #[test]
    fn test_to_error() {
        let no_errors = vec![PolicyViolation {
            package: "pkg".to_string(),
            severity: ViolationSeverity::Warning,
            reason: "test".to_string(),
        }];
        assert!(SecurityPolicy::to_error(&no_errors).is_ok());

        let with_error = vec![PolicyViolation {
            package: "pkg".to_string(),
            severity: ViolationSeverity::Error,
            reason: "not allowed".to_string(),
        }];
        let err = SecurityPolicy::to_error(&with_error);
        assert!(err.is_err());
    }

    fn consent(entries: &[&str]) -> BuildToolsPolicy {
        let sec = Security {
            signing_key: None,
            signing_backend: None,
            verify_checksums: None,
            trusted_sources: vec![],
            signature_policy: None,
            oidc_issuer: None,
            certificate_identity: None,
            build_tools: entries.iter().map(|e| e.to_string()).collect(),
        };
        BuildToolsPolicy::from_manifest(Some(&sec)).unwrap()
    }

    /// ADR 0006 section 9: an entry covers exactly the repository it
    /// names, whatever way either URL is written: scheme, user, the host's
    /// case, a trailing `/` or `.git`, `git@host:path`.
    #[test]
    fn build_tools_match_the_normalised_url_exactly() {
        let policy = consent(&["github.com/acme/mkinc"]);
        for repo in [
            "https://github.com/acme/mkinc",
            "https://GitHub.COM/acme/mkinc.git",
            "http://github.com/acme/mkinc/",
            "ssh://git@github.com/acme/mkinc.git",
            "git@github.com:acme/mkinc.git",
            "github.com/acme/mkinc",
        ] {
            assert!(policy.covers(repo, None), "{repo}");
            assert!(policy.covers(repo, Some(repo)), "{repo}");
        }
        // Written any other way, the entry is the same consent.
        for entry in [
            "https://GitHub.com/acme/mkinc.git",
            "git@github.com:acme/mkinc",
        ] {
            assert!(
                consent(&[entry]).covers("https://github.com/acme/mkinc", None),
                "{entry}"
            );
        }
        // A local repository keeps its path.
        let local = consent(&["file:///srv/repos/mkinc"]);
        assert!(local.covers("file:///srv/repos/mkinc.git", None));
        assert!(local.covers("/srv/repos/mkinc", None));
        assert!(!local.covers("file:///srv/repos/Mkinc", None));
    }

    /// No prefix, no pattern, no other repository: the path's case counts,
    /// a repository below or beside the entry is not it, and another host
    /// is another repository.
    #[test]
    fn build_tools_never_match_by_prefix_or_name() {
        let policy = consent(&["github.com/acme/mkinc"]);
        for repo in [
            "https://github.com/acme/mkinc2",
            "https://github.com/acme/mkinc/sub",
            "https://github.com/acme",
            "https://github.com/Acme/mkinc",
            "https://github.com.evil.com/acme/mkinc",
            "https://gitlab.com/acme/mkinc",
            // Another repository whose package is also called mkinc.
            "https://github.com/evil/mkinc",
            "https://evil.com?@github.com/acme/mkinc",
            "path:../mkinc",
            "mkinc",
        ] {
            assert!(!policy.covers(repo, None), "{repo}");
        }
        assert!(!BuildToolsPolicy::default().covers("https://github.com/acme/mkinc", None));
    }

    /// A checkout cloned from another repository than the lock names is
    /// not covered by the lock's consent.
    #[test]
    fn build_tools_check_the_checkout_origin_too() {
        let policy = consent(&["github.com/acme/mkinc"]);
        assert!(policy.covers(
            "https://github.com/acme/mkinc",
            Some("git@github.com:acme/mkinc.git")
        ));
        assert!(!policy.covers(
            "https://github.com/acme/mkinc",
            Some("https://github.com/evil/mkinc")
        ));
        assert!(!policy.covers("https://github.com/acme/mkinc", Some("not a url")));
    }

    /// Only the root's `[security]` becomes consent: no `[security]` (as a
    /// dependency's never is) consents to nothing; a bad entry is an error
    /// naming it; entries that match nothing are listed.
    #[test]
    fn build_tools_policy_from_the_manifest() {
        assert!(BuildToolsPolicy::from_manifest(None).unwrap().is_empty());
        let sec = |entry: &str| Security {
            signing_key: None,
            signing_backend: None,
            verify_checksums: None,
            trusted_sources: vec![],
            signature_policy: None,
            oidc_issuer: None,
            certificate_identity: None,
            build_tools: vec![entry.to_string()],
        };
        let err = BuildToolsPolicy::from_manifest(Some(&sec("github.com/*")))
            .unwrap_err()
            .to_string();
        assert!(err.contains("'github.com/*' is a pattern"), "{err}");

        let policy = consent(&["github.com/acme/mkinc", "github.com/acme/unused"]);
        assert_eq!(
            policy.unmatched(&["https://github.com/acme/mkinc.git", "path:x"]),
            ["github.com/acme/unused"]
        );
        assert_eq!(
            build_tools_entry("git@GitHub.com:acme/mkinc.git"),
            "github.com/acme/mkinc"
        );
        assert_eq!(build_tools_entry("file:///srv/mkinc/"), "/srv/mkinc");
    }
}
