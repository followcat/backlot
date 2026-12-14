//! C2B-03: an outward card binds to the repository it named, so a remote
//! URL, pushurl or `gh -R`/`--repo` target that moved since proposal makes
//! the card stale instead of pushing or opening a PR elsewhere.

use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::RecordedRemote;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::hcard_outward_gh::verify_gh_repo_flag;
use crate::test_support::TestDir;

use super::{execution_drift, push_target_url};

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

    // An explicit URL operand is bound by its own resolved text, whether it
    // arrives positionally or through `--repo`.
    let by_url = sv(&["git", "push", &a_url, "HEAD:main"]);
    assert_eq!(execution_drift(&by_url, &a_url, &repo, &ctx), Ok(()));
    let err = execution_drift(&by_url, &b_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");
    // `--repo` alone names the target; a positional <repository> word
    // takes precedence over it (see the precedence test below).
    let by_repo_flag = sv(&["git", "push", "--repo", &a_url]);
    assert_eq!(execution_drift(&by_repo_flag, &a_url, &repo, &ctx), Ok(()));
    let err = execution_drift(&by_repo_flag, &b_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("remote moved"), "{err}");

    // An empty explicit target cannot name the approved repository.
    let empty = sv(&["git", "push", "", "HEAD:main"]);
    assert!(execution_drift(&empty, &a_url, &repo, &ctx).is_err());
    let empty_repo_flag = sv(&["git", "push", "--repo=", "HEAD:main"]);
    assert!(execution_drift(&empty_repo_flag, &a_url, &repo, &ctx).is_err());
}

#[test]
fn push_cards_bind_the_positional_repository_before_the_repo_flag() {
    let dir = TestDir::new("backlot-bind-push-precedence");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    let b_url = b.to_string_lossy().into_owned();
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);

    // `git push --repo=<approved> <repository>` pushes to <repository>: the
    // positional word wins, so a repointed origin stales the card instead of
    // hiding behind the still-approved `--repo` value.
    git(&repo, &["remote", "set-url", "origin", &b_url]);
    let over_flag = sv(&["git", "push", "--repo", &a_url, "origin", "HEAD:main"]);
    let err = execution_drift(&over_flag, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");

    // Two explicit targets: the positional URL is the one git pushes to.
    let approved_positional = sv(&["git", "push", "--repo", &b_url, &a_url, "HEAD:main"]);
    assert_eq!(
        execution_drift(&approved_positional, &a_url, &repo, &ctx),
        Ok(())
    );
    let moved_positional = sv(&["git", "push", "--repo", &a_url, &b_url, "HEAD:main"]);
    let err = execution_drift(&moved_positional, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");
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

    // A named remote that is gone is stale too.
    let named = sv(&["git", "push", "origin", "HEAD:main"]);
    assert!(execution_drift(&named, &a_url, &repo, &ctx).is_err());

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

    // Every attached/bundled/root spelling of a different repo is seen and
    // stales the card instead of slipping past as "no repo flag".
    for argv in [
        sv(&["gh", "--", "pr", "create", "-Racme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R", "acme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Racme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R=acme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dRacme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR", "acme/evil", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR=acme/evil", "-t", "x"]),
        sv(&["gh", "-Racme/evil", "pr", "create", "-t", "x"]),
        sv(&["gh", "-dR", "acme/evil", "pr", "create", "-t", "x"]),
        sv(&["gh", "--", "pr", "create", "-Racme/evil", "-t", "x"]),
    ] {
        let err = execution_drift(&argv, approved, &repo, &ctx).unwrap_err();
        assert!(err.contains("acme/evil"), "{}: {err}", argv.join(" "));
    }
    for argv in [
        sv(&["gh", "pr", "create", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R", "acme/shop", "-t", "x"]),
        sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R=acme/shop", "-t", "x"]),
    ] {
        assert_eq!(
            execution_drift(&argv, approved, &repo, &ctx),
            Ok(()),
            "{}",
            argv.join(" ")
        );
    }
    // Malformed repo flags stale the card rather than falling back to the
    // live remote as if no flag were present.
    for argv in [
        sv(&["gh", "pr", "create", "-R"]),
        sv(&["gh", "pr", "create", "--repo"]),
        sv(&["gh", "pr", "create", "-dR"]),
        sv(&["gh", "pr", "create", "-R="]),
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
fn gh_cards_without_a_repo_flag_bind_every_live_remote_url() {
    let dir = TestDir::new("backlot-bind-gh-urls");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    let b_url = b.to_string_lossy().into_owned();
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["gh", "pr", "create", "--title", "x"]);

    // A pushurl pins the push URL; the fetch URL is still a live target of
    // `gh pr create` without `-R`, so moving it stales the card.
    git(&repo, &["config", "remote.origin.pushurl", &a_url]);
    assert_eq!(execution_drift(&argv, &a_url, &repo, &ctx), Ok(()));
    git(&repo, &["remote", "set-url", "origin", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");

    // Every push URL counts, not only the first one.
    git(&repo, &["remote", "set-url", "origin", &a_url]);
    git(&repo, &["config", "--add", "remote.origin.pushurl", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");
}

#[test]
fn gh_repo_flags_against_a_non_network_approved_url_stale() {
    let dir = TestDir::new("backlot-bind-gh-local-target");
    let a = bare(dir.path(), "a.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    // The studio records the repository the flag names, but the card's
    // approved target is a local path: there is no host/path to compare with.
    let mut policy = policy(&a_url);
    policy
        .remotes
        .push(recorded("https://github.com/acme/shop.git"));
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);

    let err = verify_gh_repo_flag("acme/shop", &a_url, &policy).unwrap_err();
    assert!(err.contains("cannot be verified"), "{err}");

    let argv = sv(&["gh", "pr", "create", "-R", "acme/shop", "-t", "x"]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("acme/shop"), "{err}");
    assert!(err.contains("cannot be verified"), "{err}");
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

#[test]
fn c14_gh_pr_create_without_repo_flag_follows_gh_precedence_and_fails_closed() {
    let dir = TestDir::new("backlot-bind-c14-gh-prec");
    let a = bare(dir.path(), "a.git");
    let b = bare(dir.path(), "b.git");
    let repo = repo_with_remote(dir.path(), &a);
    let a_url = a.to_string_lossy().into_owned();
    let b_url = b.to_string_lossy().into_owned();
    let env = Env::default();
    let policy = policy(&a_url);
    let ctx = GitContext::bare(&policy, &repo, &env);
    let argv = sv(&["gh", "pr", "create", "--title", "x"]);

    assert_eq!(execution_drift(&argv, &a_url, &repo, &ctx), Ok(()));

    // Adding an `upstream` remote pointing elsewhere changes what `gh` targets
    // even when `origin` still points at the approved repo.
    git(&repo, &["remote", "add", "upstream", &b_url]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("b.git"), "{err}");

    // Marking `upstream` as `gh-resolved=other` and `origin` as `base` restores it.
    git(&repo, &["config", "remote.upstream.gh-resolved", "other"]);
    git(&repo, &["config", "remote.origin.gh-resolved", "base"]);
    assert_eq!(execution_drift(&argv, &a_url, &repo, &ctx), Ok(()));

    // A non-matching remote marked `gh-resolved=base` creates ambiguity -> fails closed.
    git(&repo, &["remote", "add", "zzz", &b_url]);
    git(&repo, &["config", "remote.zzz.gh-resolved", "base"]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("gh-resolved"), "{err}");

    // Arbitrary `gh-resolved` value (e.g. `evil/repo`) fails closed.
    git(&repo, &["remote", "remove", "zzz"]);
    git(&repo, &["remote", "remove", "upstream"]);
    git(&repo, &["config", "remote.origin.gh-resolved", "evil/repo"]);
    let err = execution_drift(&argv, &a_url, &repo, &ctx).unwrap_err();
    assert!(err.contains("gh-resolved"), "{err}");
}

#[test]
fn h16_gh_pr_create_refuses_cross_fork_head_and_repeated_head_or_base_flags() {
    let dir = TestDir::new("backlot-bind-h16");
    let repo = repo_with_remote(dir.path(), &bare(dir.path(), "a.git"));
    let approved = "https://github.com/Acme/Shop.git";
    git(&repo, &["remote", "set-url", "origin", approved]);
    let policy = policy(approved);
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);

    // Cross-fork `-H`/`--head` in every pflag shape is refused.
    for argv in [
        sv(&["gh", "pr", "create", "-H", "attacker:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Hattacker:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "-H=attacker:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dHattacker:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "--head=attacker:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "-H", "a", "-H", "b", "-t", "x"]),
        sv(&["gh", "pr", "create", "-B", "main", "-B", "dev", "-t", "x"]),
    ] {
        assert!(
            execution_drift(&argv, approved, &repo, &ctx).is_err(),
            "expected refusal for {}",
            argv.join(" ")
        );
    }

    // Same-owner head (case-insensitive) and `--title -H` value are allowed.
    for argv in [
        sv(&["gh", "pr", "create", "-H", "acme:feat", "-t", "x"]),
        sv(&["gh", "pr", "create", "-H", "ACME:feat", "-B", "main", "-t", "x"]),
        sv(&["gh", "pr", "create", "--title", "-H", "--body", "ok"]),
    ] {
        assert_eq!(
            execution_drift(&argv, approved, &repo, &ctx),
            Ok(()),
            "expected Ok for {}",
            argv.join(" ")
        );
    }
}

#[test]
fn m10_mixed_case_github_repo_comparisons_match() {
    let dir = TestDir::new("backlot-bind-m10-case");
    let repo = repo_with_remote(dir.path(), &bare(dir.path(), "a.git"));
    let approved = "https://github.com/Acme/Shop.git";
    git(&repo, &["remote", "set-url", "origin", approved]);
    let policy = policy(approved);
    let env = Env::default();
    let ctx = GitContext::bare(&policy, &repo, &env);

    for repo_flag in ["Acme/Shop", "acme/shop", "ACME/SHOP"] {
        let argv = sv(&["gh", "pr", "create", "-R", repo_flag, "-t", "x"]);
        assert_eq!(
            execution_drift(&argv, approved, &repo, &ctx),
            Ok(()),
            "case-insensitive -R {repo_flag} must match {approved}"
        );
    }

    // Changing only case on origin's GitHub URL does not cause false drift.
    git(
        &repo,
        &["remote", "set-url", "origin", "https://github.com/acme/shop.git"],
    );
    let no_flag = sv(&["gh", "pr", "create", "-t", "x"]);
    assert_eq!(execution_drift(&no_flag, approved, &repo, &ctx), Ok(()));
}
