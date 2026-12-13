//! C2B-03: `gh` `-R`/`--repo` reading must see every spelling pflag accepts
//! and fail closed on shapes it cannot read, so a PR card always knows the
//! repository it names.

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::RecordedRemote;

use crate::hcard_outward_git::is_gh_pr_create;

use super::{gh_repo_flag, gh_repo_key, verify_gh_repo_flag};

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn gh_repo_flags_read_every_pflag_spelling() {
    for argv in [
        sv(&["gh", "--", "pr", "create", "-Racme/shop", "-t", "x"]),
        sv(&["gh", "-R", "acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-Racme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-R=acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-dR", "acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-dRacme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "-dR=acme/shop", "pr", "create", "-t", "x"]),
        sv(&["gh", "--", "pr", "create", "-Racme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "--repo", "acme/shop", "--title", "x"]),
        sv(&["gh", "pr", "create", "--repo=acme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-Racme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-R=acme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dRacme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR", "acme/shop", "-t", "x"]),
        sv(&["gh", "pr", "create", "-dR=acme/shop", "-t", "x"]),
    ] {
        assert_eq!(
            gh_repo_flag(&argv).unwrap(),
            Some("acme/shop".into()),
            "{argv:?}"
        );
        assert!(is_gh_pr_create(&argv), "{}", argv.join(" "));
    }
    // Repeated leading `--` separators still reach the repo flag.
    for argv in [
        sv(&["gh", "--", "--", "pr", "create", "-R", "evil/repo"]),
        sv(&["gh", "--", "--", "-R", "evil/repo", "pr", "create"]),
    ] {
        assert_eq!(gh_repo_flag(&argv).unwrap(), Some("evil/repo".into()));
        assert!(is_gh_pr_create(&argv), "{}", argv.join(" "));
    }
}

#[test]
fn gh_repo_flags_fail_closed_on_unreadable_shapes() {
    for argv in [
        sv(&["gh", "pr", "create", "-R"]),
        sv(&["gh", "pr", "create", "--repo"]),
        sv(&["gh", "pr", "create", "-dR"]),
        sv(&["gh", "pr", "create", "-R="]),
        sv(&["gh", "pr", "create", "-dR="]),
        sv(&["gh", "pr", "create", "--repo="]),
        sv(&["gh", "pr", "create", "-R", ""]),
        sv(&["gh", "pr", "create", "-R", "a/b", "-R", "c/d"]),
        sv(&["gh", "-R", "a/b", "pr", "create", "--repo", "c/d"]),
    ] {
        assert!(gh_repo_flag(&argv).is_err(), "{}", argv.join(" "));
    }
}

#[test]
fn gh_repo_flags_do_not_mistake_values_for_flags() {
    // A title/body value that reads like `-R`, a value-taking bundle, or a
    // positional after `--` is not a repo flag.
    for argv in [
        sv(&["gh", "pr", "create", "--title", "-R", "--body", "b"]),
        sv(&["gh", "pr", "create", "-tRevil/repo", "--body", "b"]),
        sv(&["gh", "pr", "create", "-dt", "-R"]),
        sv(&["gh", "pr", "create", "--", "-R", "evil/repo"]),
        sv(&["gh", "pr", "view", "1"]),
        sv(&["gh", "pr", "create", "-t", "x"]),
    ] {
        assert_eq!(gh_repo_flag(&argv).unwrap(), None, "{argv:?}");
    }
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
fn gh_repo_flag_is_checked_against_recorded_and_approved_repos() {
    let approved = "https://github.com/acme/shop.git";
    let mut policy = PushPolicy {
        remotes: vec![RecordedRemote {
            repo: None,
            name: "origin".into(),
            url: approved.into(),
        }],
        ..PushPolicy::default()
    };
    policy.remotes.push(RecordedRemote {
        repo: None,
        name: "origin".into(),
        url: "https://github.com/acme/other.git".into(),
    });

    assert!(verify_gh_repo_flag("acme/other", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/unverified", approved, &policy).is_err());
    assert!(verify_gh_repo_flag("acme/shop", approved, &policy).is_ok());
}
