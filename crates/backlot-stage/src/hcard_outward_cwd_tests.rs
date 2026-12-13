//! C1-F3: a missing cwd never silently falls back to `.`, and outward
//! diagnostics tell a missing target apart from a non-git directory.

use crate::cli::Env;
use crate::guard_git_env::{GitExecFn, run_real_git, with_git_override};
use crate::test_support::TestDir;

use super::ensure_outward_repo;

#[test]
fn real_git_probe_fails_closed_when_the_cwd_is_missing() {
    let root = TestDir::new("backlot-git-missing-cwd");
    let gone = root.join("gone");
    let env = Env::default();
    // The test process itself runs inside the checked-out repository: before
    // C1-F3 this probe silently answered for that repository through `.`.
    assert_eq!(
        run_real_git(&["rev-parse", "--show-toplevel"], &gone, &env, None),
        None,
        "a missing cwd must never fall back to '.'"
    );
}

#[test]
fn missing_target_and_non_git_directories_get_distinct_advice() {
    let root = TestDir::new("backlot-outward-target");
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let gone = root.join("gone");
    let env = Env::default();

    let err = ensure_outward_repo("git", &gone, &[], &env, None).unwrap_err();
    assert!(err.contains("does not exist"), "{err}");

    let err = ensure_outward_repo("git", &plain, &[], &env, None).unwrap_err();
    assert!(!err.contains("does not exist"), "{err}");
    assert!(err.contains("not inside a git repository"), "{err}");
}

#[test]
fn a_repository_target_passes_the_probe() {
    let root = TestDir::new("backlot-outward-repo");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let out = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .output()
        .expect("git runs");
    assert!(out.status.success());
    let env = Env::default();
    assert_eq!(ensure_outward_repo("git", &repo, &[], &env, None), Ok(()));
    assert_eq!(ensure_outward_repo("gh", &repo, &[], &env, None), Ok(()));
    assert_eq!(
        ensure_outward_repo("sh", &root.join("gone"), &[], &env, None),
        Ok(()),
        "only git and gh cards need a repository"
    );
}

/// A machine target is a remote path the hub cannot stat, so git's own
/// error is the missing-target signal; the two diagnostics stay distinct.
#[test]
fn machine_targets_keep_missing_and_non_git_apart() {
    let root = TestDir::new("backlot-outward-machine");
    let remote_only = root.join("remote-only");
    let env = Env::default();
    let probe = |stderr: &'static str| {
        let runner: std::sync::Arc<GitExecFn> =
            std::sync::Arc::new(move |_args: &[&str], _cwd: &std::path::Path| {
                Some((128, String::new(), stderr.to_string()))
            });
        with_git_override(runner, || {
            ensure_outward_repo("git", &remote_only, &[], &env, None)
        })
    };
    let err =
        probe("fatal: cannot change to '/home/user/x': No such file or directory").unwrap_err();
    assert!(err.contains("does not exist"), "{err}");
    let err = probe("fatal: not a git repository (or any parent up to mount point)").unwrap_err();
    assert!(!err.contains("does not exist"), "{err}");
    assert!(err.contains("not inside a git repository"), "{err}");
}
