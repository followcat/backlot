//! Studio push policy and recorded remote URLs (push-perms spec §2).
//!
//! `studio.created.push` freezes the studio's protected branches, tag/default-branch
//! protection flags, and the remote push URLs recorded from the bound repository
//! (or workspace member repositories) at creation time.

use serde::{Deserialize, Serialize};

/// One remote push URL recorded from a bound repository at `studio.created`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedRemote {
    /// Bound member repository path for workspace studios; `None` for single-repo studios.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub name: String,
    pub url: String,
}

/// Studio-level outward push policy recorded on `studio.created` and configurable
/// via `[push]` in `cast.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushPolicy {
    #[serde(default = "default_protected_branches")]
    pub protected_branches: Vec<String>,
    #[serde(default = "default_true")]
    pub protect_tags: bool,
    #[serde(default = "default_true")]
    pub protect_default_branch: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<RecordedRemote>,
}

/// Default protected branch patterns for new and legacy studios.
pub fn default_protected_branches() -> Vec<String> {
    vec![
        "main".into(),
        "master".into(),
        "develop".into(),
        "release*".into(),
    ]
}

fn default_true() -> bool {
    true
}

impl Default for PushPolicy {
    fn default() -> Self {
        PushPolicy {
            protected_branches: default_protected_branches(),
            protect_tags: true,
            protect_default_branch: true,
            remotes: Vec::new(),
        }
    }
}

impl PushPolicy {
    /// True when all fields equal `PushPolicy::default()` (used for `skip_serializing_if`).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Return the first pattern in `protected_branches` that matches `branch`
    /// (after stripping an optional `refs/heads/` prefix), if any.
    pub fn matched_protected_branch(&self, branch: &str) -> Option<&str> {
        let bare = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        self.protected_branches
            .iter()
            .find(|pat| glob_match(pat, bare))
            .map(String::as_str)
    }

    /// Whether `url` matches one of `remotes` for the caller's repo: the
    /// same text, or the same repository by [`remote_repo_key`] (a remote
    /// switched between `https://` and `git@host:` still names it).
    pub fn has_recorded_url<F>(&self, url: &str, mut repo_matches: F) -> bool
    where
        F: FnMut(&str) -> bool,
    {
        let key = remote_repo_key(url);
        self.remotes.iter().any(|r| {
            (r.url == url || (key.is_some() && remote_repo_key(&r.url) == key))
                && r.repo.as_deref().is_none_or(&mut repo_matches)
        })
    }

    /// Whether `(host, path)` names the repository of one of `remotes`.
    pub fn records_repo(&self, host: &str, path: &str) -> bool {
        let Some(key) = repo_key(host, path) else {
            return false;
        };
        self.remotes
            .iter()
            .any(|r| remote_repo_key(&r.url).as_ref() == Some(&key))
    }
}

/// The repository a network git remote URL names, as `(host, path)`, so
/// one repository reads the same over `https://`, `ssh://` and scp-like
/// `user@host:path`: see [`repo_key`]. `None` for a local path or any
/// other scheme.
pub fn remote_repo_key(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (authority, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if !matches!(
                scheme.as_str(),
                "https" | "http" | "ssh" | "git" | "git+ssh" | "ssh+git"
            ) {
                return None;
            }
            rest.split_once('/')?
        }
        None => {
            let (authority, path) = url.split_once(':')?;
            if authority.contains('/') || authority.contains('[') {
                return None;
            }
            (authority, path)
        }
    };
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().unwrap_or_default();
    repo_key(host, path)
}

/// `(host, path)` normalized: the host lowercased, the path without a
/// leading `/` or `~/`, a trailing `/`, or a `.git` suffix. `None` when
/// either is empty.
pub fn repo_key(host: &str, path: &str) -> Option<(String, String)> {
    let host = host.trim().to_ascii_lowercase();
    let path = path.trim().trim_start_matches('/');
    let path = path
        .strip_prefix("~/")
        .unwrap_or(path)
        .trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| (host, path.to_string()))
}

/// Match `text` against a simple glob pattern supporting `*` (0+ chars) and `?` (1 char).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_and_glob_matching() {
        let p = PushPolicy::default();
        assert_eq!(p.matched_protected_branch("main"), Some("main"));
        assert_eq!(
            p.matched_protected_branch("refs/heads/release/v2"),
            Some("release*")
        );
        assert_eq!(p.matched_protected_branch("feat/login"), None);
        assert!(p.protect_tags);
        assert!(p.protect_default_branch);
        assert!(p.remotes.is_empty());
    }

    #[test]
    fn one_repository_reads_the_same_over_every_remote_form() {
        let want = Some(("github.com".to_string(), "acme/acme-shop".to_string()));
        for url in [
            "https://github.com/acme/acme-shop.git",
            "https://alice@GitHub.com/acme/acme-shop",
            "http://github.com:80/acme/acme-shop/",
            "ssh://git@github.com/acme/acme-shop.git",
            "ssh://git@github.com:22/~/acme/acme-shop.git",
            "git@github.com:acme/acme-shop.git",
            "github.com:acme/acme-shop",
        ] {
            assert_eq!(remote_repo_key(url), want, "{url}");
        }
        for url in [
            "/home/user/acme-shop",
            "../acme-shop",
            "file:///home/user/acme-shop.git",
            "https://github.com/",
            "",
        ] {
            assert_eq!(remote_repo_key(url), None, "{url}");
        }
        assert_ne!(
            remote_repo_key("git@github.com:acme/blog.git"),
            remote_repo_key("git@github.com:acme/acme-shop.git")
        );
    }

    #[test]
    fn a_recorded_remote_matches_across_https_and_ssh() {
        let p = PushPolicy {
            remotes: vec![RecordedRemote {
                repo: None,
                name: "origin".into(),
                url: "https://github.com/acme/acme-shop.git".into(),
            }],
            ..PushPolicy::default()
        };
        assert!(p.has_recorded_url("https://github.com/acme/acme-shop.git", |_| true));
        assert!(p.has_recorded_url("git@github.com:acme/acme-shop.git", |_| true));
        assert!(!p.has_recorded_url("git@github.com:acme/blog.git", |_| true));
        assert!(!p.has_recorded_url("git@gitlab.com:acme/acme-shop.git", |_| true));
        assert!(!p.has_recorded_url("/home/user/acme-shop", |_| true));
        assert!(p.records_repo("GitHub.com", "acme/acme-shop.git"));
        assert!(p.records_repo("github.com", "/acme/acme-shop"));
        assert!(!p.records_repo("github.com", "acme/blog.git"));
    }

    #[test]
    fn legacy_json_without_push_deserializes_to_default_with_empty_remotes() {
        let p: PushPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(p, PushPolicy::default());
        assert!(p.remotes.is_empty());
    }
}
