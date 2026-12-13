//! C2B-03: an outward card binds to the repository it named, so a remote
//! URL, pushurl, URL rewrite, or `gh -R`/`--repo` target that moved since
//! proposal makes the card stale instead of pushing or opening a PR
//! elsewhere.

use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::RecordedRemote;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::hcard_outward_git::is_gh_pr_create;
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

fn plain_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    repo
}

fn repo_with_remote(root: &Path, remote: &Path) -> PathBuf {
    let repo = plain_repo(root);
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

fn recorded(url: &str) -> RecordedRemote {
    RecordedRemote {
        repo: None,
        name: "origin".into(),
        url: url.into(),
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
fn pushurl_only_remotes_are_configured_and_their_drift_stales() {
    let dir = TestDir::new("backlot-bind-pushurl-only");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = plain_repo(dir.path());
    let a_url = a.to_string_lossy().into_owned();
    let b_url = b.to_string_lossy().into_owned();
    // A remote with only `remote.origin.pushurl` is a real push target even
    // though it has no fetch URL.
    git(&repo, &["config", "remote.origin.pushurl", &a_url]);
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["git", "push", "origin", "HEAD:main"]);

    assert_eq!(
        push_target_url(Some("origin"), &repo, &ctx),
        Some(a_url.clone())
    );
    assert_eq!(execution_drift(&argv, &a_url, &repo, &ctx), Ok(()));
    git(&repo, &["config", "remote.origin.pushurl", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");
}

#[test]
fn a_deleted_default_remote_stales_the_push_card() {
    let dir = TestDir::new("backlot-bind-deleted");
    let a = bare(dir.path(), "a.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);
    // `git push` with no operand uses the default remote; deleting it after
    // proposal must stale the card instead of being deferred.
    let argv = sv(&["git", "push"]);
    assert_eq!(execution_drift(&argv, &a_url, &repo, &ctx), Ok(()));
    git(&repo, &["remote", "remove", "origin"]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("origin"), "{err}");
    assert!(err.contains("stale"), "{err}");

    // An argv the push parser refuses (force/unknown options) still defers
    // to classification, which fails the card as `Failed`, not stale.
    assert_eq!(
        execution_drift(
            &sv(&["git", "push", "--force", "origin", "HEAD:main"]),
            &a_url,
            &repo,
            &ctx
        ),
        Ok(())
    );
}

#[test]
fn push_instead_of_rewrites_bind_an_explicit_url_operand() {
    let dir = TestDir::new("backlot-bind-pushinsteadof");
    let repo = repo_with_remote(dir.path(), &bare(dir.path(), "a.git"));
    let raw = "https://github.com/acme/shop.git";
    let mirror = "https://mirror.example/";
    let pushy = "https://push.example/";
    let deep = "https://deep.example/";
    let env = Env::default();
    let policy = policy(raw);
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["git", "push", raw, "HEAD:main"]);

    assert_eq!(push_target_url(Some(raw), &repo, &ctx), Some(raw.into()));
    assert_eq!(execution_drift(&argv, raw, &repo, &ctx), Ok(()));

    git(
        &repo,
        &[
            "config",
            "url.https://mirror.example/.insteadOf",
            "https://github.com/",
        ],
    );
    assert_eq!(
        push_target_url(Some(raw), &repo, &ctx),
        Some(format!("{mirror}acme/shop.git"))
    );

    // `pushInsteadOf` takes precedence over `insteadOf` when pushing, and a
    // rewrite added after proposal must stale the card.
    git(
        &repo,
        &[
            "config",
            "url.https://push.example/.pushInsteadOf",
            "https://github.com/",
        ],
    );
    assert_eq!(
        push_target_url(Some(raw), &repo, &ctx),
        Some(format!("{pushy}acme/shop.git"))
    );
    let err = execution_drift(&argv, raw, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
    assert!(err.contains("push.example"), "{err}");

    // The longest matching prefix wins within the same rewrite kind.
    git(
        &repo,
        &[
            "config",
            "url.https://deep.example/.pushInsteadOf",
            "https://github.com/acme/",
        ],
    );
    assert_eq!(
        push_target_url(Some(raw), &repo, &ctx),
        Some(format!("{deep}shop.git"))
    );
}

#[test]
fn gh_repo_flags_read_attached_bundled_and_long_forms() {
    for argv in [
        sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-Racme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "pr", "create", "--repo", "acme/shop", "--title", "x"]),
        sv(&["gh", "pr", "create", "--repo=acme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Racme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dRacme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR", "acme/shop", "-t", "x"]),
    ] {
        assert_eq!(gh_repo_flag(&argv).unwrap(), Some("acme/shop".into()));
        assert!(is_gh_pr_create(&argv), "{}", argv.join(" "));
    }

    // Unreadable repo flags fail closed instead of reading as "none".
    for argv in [
        sv(&["gh", "pr", "create", "-R"]),
        sv(&["gh", "pr", "create", "-dR"]),
        sv(&["gh", "pr", "create", "--repo="]),
        sv(&["gh", "pr", "create", "-R", "a/b", "-R", "c/d"]),
        sv(&["gh", "-R", "a/b", "pr", "create", "--repo", "c/d"]),
    ] {
        assert!(gh_repo_flag(&argv).is_err(), "{}", argv.join(" "));
    }

    // A title/body value that reads like `-R`, or a positional after `--`,
    // is not a repo flag.
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "create", "--title", "-R", "--body", "b"])).unwrap(),
        None
    );
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "create", "-tR", "--body", "b"])).unwrap(),
        None,
        "-tR is the title value `R`, not `-t` plus `-R`"
    );
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "create", "--", "-Revil/repo"])).unwrap(),
        None
    );
    assert_eq!(
        gh_repo_flag(&sv(&["gh", "pr", "view", "1"])).unwrap(),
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
    git(&repo, &["remote", "set-url", "origin", approved]);
    let mut policy = policy(approved);
    policy
        .remotes
        .push(recorded("https://github.com/acme/evil.git"));
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);

    assert!(verify_gh_repo_flag("acme/evil", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/unverified", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/shop", approved, &policy).is_ok());

    for argv in [
        sv(&["gh", "pr", "create", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R", "acme/shop", "-t", "x"]),
        sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Racme/shop", "-t", "x"]),
    ] {
        assert_eq!(
            execution_drift(&argv, approved, &repo, &ctx),
            Ok(()),
            "{}",
            argv.join(" ")
        );
    }
    // Every attached/bundled/root spelling of a different repo is seen and
    // stales the card instead of slipping past as "no repo flag".
    for argv in [
        sv(&["gh", "pr", "create", "-R", "acme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Racme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dRacme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR", "acme/evil", "-t", "x"]),
        sv(&["gh", "-Racme/evil", "pr", "create", "-t", "x"]),
    ] {
        let err = execution_drift(&argv, approved, &repo, &ctx).unwrap_err();
        assert!(err.contains("acme/evil"), "{}: {err}", argv.join(" "));
    }
    // Malformed repo flags stale the card rather than falling back to the
    // live remote as if no flag were present.
    for argv in [
        sv(&["gh", "pr", "create", "-R"]),
        sv(&["gh", "pr", "create", "-dR"]),
        sv(&["gh", "pr", "create", "--repo="]),
        sv(&["gh", "pr", "create", "-R", "acme/shop", "-R", "acme/shop"]),
    ] {
        assert!(
            execution_drift(&argv, approved, &repo, &ctx).is_err(),
            "{}",
            argv.join(" ")
        );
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
