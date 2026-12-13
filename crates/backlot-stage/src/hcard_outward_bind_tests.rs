//! C2B-03: an outward card binds to the repository it named, so a remote
//! URL, pushurl or `gh -R`/`--repo` target that moved since proposal makes
//! the card stale instead of pushing or opening a PR elsewhere.

use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::RecordedRemote;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::test_support::TestDir;

use super::{execution_drift, gh_repo_flag, gh_repo_key, push_target_url, verify_gh_repo_flag};

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Alice")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn bare(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "--bare", "-b", "main"]);
    path
}

fn repo_with_remote(root: &Path, remote: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    repo
}

fn policy(url: &str) -> PushPolicy {
    PushPolicy {
        remotes: vec![RecordedRemote {
            repo: None,
            name: "origin".into(),
            url: url.into(),
        }],
        ..PushPolicy::default()
    }
}

#[test]
fn push_cards_stale_when_the_remote_url_or_pushurl_moves() {
    let dir = TestDir::new("backlot-bind-push");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    let b_url = b.to_string_lossy().into_owned();
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["git", "push", "origin", "HEAD:main"]);

    assert_eq!(
        push_target_url(Some("origin"), &repo, &ctx),
        Some(a_url.clone()),
        "the card records the live push URL"
    );
    assert_eq!(
        execution_drift(&argv, &a_url, &repo, &ctx),
        Ok(()),
        "an unchanged remote keeps the card usable"
    );

    git(&repo, &["remote", "set-url", "origin", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
    assert!(err.contains("b.git"), "{err}");

    git(&repo, &["remote", "set-url", "origin", &a_url]);
    git(&repo, &["remote", "set-url", "--push", "origin", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
    assert!(err.contains("b.git"), "{err}");

    // An explicit URL operand is bound by its own resolved text, not by the
    // recorded remote of the checkout.
    let by_url = sv(&["git", "push", &a_url, "HEAD:main"]);
    assert_eq!(execution_drift(&by_url, &a_url, &repo, &ctx), Ok(()));
    let err = execution_drift(&by_url, &b_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
}

#[test]
fn gh_repo_flags_read_root_and_sub_command_shapes() {
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"])),
        Some("acme/shop".into())
    );
    assert_eq!(
        gh_repo_flag(&sv(&[
            "gh",
            "pr",
            "create",
            "--repo",
            "acme/shop",
            "--title",
            "x"
        ])),
        Some("acme/shop".into())
    );
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "create", "--repo=acme/shop", "-t", "x"])),
        Some("acme/shop".into())
    );
    // A body/title value that happens to read `-R` is not a repo flag.
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "create", "--title", "-R", "--body", "b"])),
        None
    );
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "view", "1"])),
        None,
        "read-only gh verbs carry no binding"
    );
}

#[test]
fn gh_repo_keys_name_github_slugs_and_reject_paths() {
    assert_eq!(
        gh_repo_key("acme/shop").unwrap(),
        ("github.com".to_string(), "acme/shop".to_string())
    );
    assert_eq!(
        gh_repo_key("GitHub.com/Acme/Shop").unwrap(),
        ("github.com".to_string(), "acme/shop".to_string())
    );
    for bad in ["../acme", "acme/shop/extra/path", "/acme/shop", "acme/"] {
        assert!(gh_repo_key(bad).is_err(), "{bad} must not parse");
    }
}

#[test]
fn gh_cards_stale_when_the_repo_flag_is_not_the_approved_repo() {
    let dir = TestDir::new("backlot-bind-gh");
    let repo = repo_with_remote(dir.path(), &bare(dir.path(), "a.git"));
    let approved = "https://github.com/acme/shop.git";
    let mut policy = policy(approved);
    policy.remotes.push(RecordedRemote {
        repo: None,
        name: "origin".into(),
        url: "https://github.com/acme/other.git".into(),
    });
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);

    assert!(verify_gh_repo_flag("acme/other", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/unverified", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/shop", approved, &policy).is_ok());

    for argv in [
        sv(&["gh", "pr", "create", "-R", "acme/other", "-t", "x"]),
        sv(&["gh", "-R", "acme/other", "pr", "create", "-t", "x"]),
    ] {
        let err = execution_drift(&argv, approved, &repo, &ctx).unwrap_err();
        assert!(err.contains("acme/other"), "{err}");
    }
    for argv in [
        sv(&["gh", "pr", "create", "-R", "acme/shop", "-t", "x"]),
        sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"]),
    ] {
        assert_eq!(execution_drift(&argv, approved, &repo, &ctx), Ok(()));
    }
}

#[test]
fn gh_pr_create_without_a_repo_flag_binds_to_the_live_remote() {
    let dir = TestDir::new("backlot-bind-gh-drift");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = repo_with_remote(dir.path(), &a);
    let approved = a.to_string_lossy().into_owned();
    let policy = policy(&approved);
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["gh", "pr", "create", "--title", "x"]);

    assert_eq!(execution_drift(&argv, &approved, &repo, &ctx), Ok(()));
    git(&repo, &["remote", "set-url", "origin", b.to_str().unwrap()]);
    let err = execution_drift(&argv, &approved, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
}
