//! Guard regression tests for ordinary development repositories (0.5.0 B1).

use std::fs;
use std::process::ExitCode;

use crate::cli_testkit::{CAST_TOML, git};
use crate::guard::run_in;
use crate::guard_git::{GitContext, classify_git};
use crate::guard_git_tests::{argv, setup_git_studio, studio_policy};
use crate::guard_rules::{GuardVerdict, classify_command};
use crate::test_support::TestDir;

fn dev_env(env: &crate::cli::Env, tmp: &TestDir) -> crate::cli::Env {
    let mut out = crate::cli::Env {
        vars: env.vars.clone(),
    };
    out.vars
        .insert("TMPDIR".into(), tmp.path().to_string_lossy().into_owned());
    out
}

#[test]
fn throwaway_temp_repos_allow_local_git_work() {
    let gs = setup_git_studio(CAST_TOML);
    let tmp = TestDir::new("bl-tmprepo");
    let env = dev_env(&gs.env, &tmp);
    let repo = tmp.join("x");
    fs::create_dir_all(&repo).unwrap();

    let (code, msg) = run_in(
        &argv(&["git", "--", "init", "-b", "main"]),
        &env,
        &repo,
        false,
    );
    assert_eq!(code, ExitCode::SUCCESS, "git init: {msg:?}");
    fs::write(repo.join("f"), "one\n").unwrap();
    let (code, msg) = run_in(&argv(&["git", "--", "add", "."]), &env, &repo, false);
    assert_eq!(code, ExitCode::SUCCESS, "git add: {msg:?}");
    let (code, msg) = run_in(
        &argv(&[
            "git",
            "--",
            "-c",
            "user.name=alice",
            "-c",
            "user.email=alice@host-a",
            "commit",
            "-m",
            "one",
        ]),
        &env,
        &repo,
        false,
    );
    assert_eq!(code, ExitCode::SUCCESS, "git commit: {msg:?}");
    let (code, msg) = run_in(&argv(&["git", "--", "--version"]), &env, &repo, false);
    assert_eq!(code, ExitCode::SUCCESS, "git --version: {msg:?}");

    let nested = tmp.join("pytest-of-user/workflow-git");
    fs::create_dir_all(&nested).unwrap();
    let (code, msg) = run_in(
        &argv(&["git", "--", "init", "-b", "main"]),
        &env,
        &nested,
        false,
    );
    assert_eq!(code, ExitCode::SUCCESS, "nested pytest temp repo: {msg:?}");

    let parent = tmp.join("init-parent");
    fs::create_dir_all(&parent).unwrap();
    let (code, msg) = run_in(
        &argv(&["git", "--", "init", "-b", "main", "positional"]),
        &env,
        &parent,
        false,
    );
    assert_eq!(code, ExitCode::SUCCESS, "positional temp init: {msg:?}");
}

#[test]
fn temp_repo_redirects_follow_the_resolved_target() {
    let gs = setup_git_studio(CAST_TOML);
    let tmp = TestDir::new("bl-redirect-tmp");
    let mut env = dev_env(&gs.env, &tmp);
    let repo = tmp.join("p/workflow-git");
    fs::create_dir_all(&repo).unwrap();
    let rp = repo.to_str().unwrap();

    for cmd in [
        vec!["git", "--", "-C", rp, "init", "-b", "main"],
        vec!["git", "--", "-C", rp, "status"],
    ] {
        let (code, msg) = run_in(&argv(&cmd), &env, &gs.work, false);
        assert_eq!(code, ExitCode::SUCCESS, "{cmd:?}: {msg:?}");
    }
    fs::write(repo.join("f"), "one\n").unwrap();
    for cmd in [
        vec!["git", "--", "-C", rp, "add", "."],
        vec![
            "git",
            "--",
            "-C",
            rp,
            "-c",
            "user.name=alice",
            "-c",
            "user.email=alice@host-a",
            "commit",
            "-m",
            "one",
        ],
    ] {
        let (code, msg) = run_in(&argv(&cmd), &env, &gs.work, false);
        assert_eq!(code, ExitCode::SUCCESS, "{cmd:?}: {msg:?}");
    }

    let git_dir = repo.join(".git");
    let (code, msg) = run_in(
        &argv(&[
            "git",
            "--",
            "--git-dir",
            git_dir.to_str().unwrap(),
            "--work-tree",
            rp,
            "status",
        ]),
        &env,
        &gs.work,
        false,
    );
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "explicit temp git/work tree: {msg:?}"
    );

    let tmp_cwd = tmp.join("cwd");
    fs::create_dir_all(&tmp_cwd).unwrap();
    env.vars.insert(
        "GIT_DIR".into(),
        gs.repo.join(".git").to_string_lossy().into_owned(),
    );
    let (code, msg) = run_in(&argv(&["git", "--", "status"]), &env, &tmp_cwd, false);
    assert_eq!(
        code,
        ExitCode::from(126),
        "studio GIT_DIR must refuse: {msg:?}"
    );
}

#[test]
fn temp_worktree_with_common_dir_outside_temp_stays_refused() {
    let gs = setup_git_studio(CAST_TOML);
    let tmp = TestDir::new("bl-tmpcommon");
    let env = dev_env(&gs.env, &tmp);
    let outside = gs.scratch.files.join("outside-common");
    fs::create_dir_all(&outside).unwrap();
    git(&outside, &["init", "-b", "main"]);
    fs::write(outside.join("f"), "base\n").unwrap();
    git(&outside, &["add", "."]);
    git(&outside, &["commit", "-m", "base"]);
    let linked = tmp.join("linked");
    git(
        &outside,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );

    let (code, msg) = run_in(&argv(&["git", "--", "status"]), &env, &linked, false);
    assert_eq!(code, ExitCode::from(126));
    assert!(
        msg.as_deref().unwrap_or("").contains("outside work area"),
        "{msg:?}"
    );
}

#[test]
fn studio_repo_under_temp_is_never_a_throwaway_repo() {
    let gs = setup_git_studio(CAST_TOML);
    let t2 = gs.sdir.join("work/t2");
    fs::create_dir_all(t2.parent().unwrap()).unwrap();
    git(
        &gs.repo,
        &["worktree", "add", "-b", "t2-work", t2.to_str().unwrap()],
    );
    let mut env = crate::cli::Env {
        vars: gs.env.vars.clone(),
    };
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    env.vars.insert("BACKLOT_TASK".into(), "t2".into());
    let (code, msg) = run_in(
        &argv(&["git", "--", "-C", "../t1", "commit", "-m", "hijack"]),
        &env,
        &t2,
        false,
    );
    assert_eq!(code, ExitCode::from(126), "{msg:?}");

    let tmp = TestDir::new("bl-fresh-throwaway");
    let env = dev_env(&gs.env, &tmp);
    let fresh = tmp.join("x");
    fs::create_dir_all(&fresh).unwrap();
    let (code, msg) = run_in(
        &argv(&["git", "--", "init", "-b", "main"]),
        &env,
        &fresh,
        false,
    );
    assert_eq!(code, ExitCode::SUCCESS, "{msg:?}");
}

#[test]
fn reflog_reads_are_reads_for_a_readonly_role() {
    let gs = setup_git_studio(CAST_TOML);
    let policy = studio_policy(&gs.sdir);
    let ctx = GitContext {
        role_dir: Some(&gs.role_dir),
        work_area: Some(&gs.work),
        repo_root: Some(&gs.repo),
        readonly: true,
        ..GitContext::bare(&policy, &gs.work, &gs.env)
    };
    for args in [
        argv(&["reflog"]),
        argv(&["reflog", "show", "--format=%H", "HEAD"]),
    ] {
        let (verdict, _, _) = classify_git(&args, &ctx);
        assert_eq!(verdict, GuardVerdict::Allow, "args={args:?}");
    }
    let (verdict, _, _) = classify_git(&argv(&["reflog", "expire", "--all"]), &ctx);
    assert!(
        matches!(verdict, GuardVerdict::Refuse { .. }),
        "reflog expire must stay a write"
    );
}

#[test]
fn gh_read_pins_and_write_refusals() {
    let gs = setup_git_studio(CAST_TOML);
    let policy = studio_policy(&gs.sdir);
    for args in [
        argv(&["pr", "view"]),
        argv(&["pr", "checks"]),
        argv(&["pr", "list"]),
        argv(&["run", "list"]),
        argv(&["run", "view"]),
        argv(&["repo", "view"]),
        argv(&["workflow", "run", "--help"]),
    ] {
        assert_eq!(
            classify_command("gh", &args, &policy, &gs.work, &gs.env),
            GuardVerdict::Allow,
            "args={args:?}"
        );
    }
    for args in [argv(&["pr", "comment"]), argv(&["workflow", "run"])] {
        assert!(
            matches!(
                classify_command("gh", &args, &policy, &gs.work, &gs.env),
                GuardVerdict::Refuse { .. }
            ),
            "args={args:?}"
        );
    }
    assert!(matches!(
        classify_command("gh", &argv(&["pr", "merge"]), &policy, &gs.work, &gs.env),
        GuardVerdict::Refuse { .. }
    ));
    assert!(matches!(
        classify_command(
            "gh",
            &argv(&[
                "pr",
                "merge",
                "42",
                "-R",
                "acme/shop",
                "--match-head-commit",
                "0123456789abcdef0123456789abcdef01234567"
            ]),
            &policy,
            &gs.work,
            &gs.env
        ),
        GuardVerdict::Card { .. }
    ));
}

#[test]
fn throwaway_role_scratch_dir_allows_local_git_and_blocks_escapes() {
    let gs = setup_git_studio(CAST_TOML);
    let other_tmp = TestDir::new("bl-unrelated-tmp");
    let env = dev_env(&gs.env, &other_tmp);
    let rscratch = gs.role_dir.join("scratch");
    let repo = rscratch.join("r1");
    fs::create_dir_all(&repo).unwrap();
    let rstr = repo.to_str().unwrap();
    let ok_cmds: &[&[&str]] = &[
        &["git", "--", "-C", rstr, "init", "-b", "main"],
        &["git", "--", "-C", rstr, "status"],
        &["git", "--", "-C", rstr, "add", "."],
        &[
            "git",
            "--",
            "-C",
            rstr,
            "-c",
            "user.name=alice",
            "-c",
            "user.email=alice@host-a",
            "commit",
            "-m",
            "one",
        ],
    ];
    for args in &ok_cmds[..2] {
        assert_eq!(
            run_in(&argv(args), &env, &gs.work, false).0,
            ExitCode::SUCCESS
        );
    }
    fs::write(repo.join("f"), "one\n").unwrap();
    for args in &ok_cmds[2..] {
        assert_eq!(
            run_in(&argv(args), &env, &gs.work, false).0,
            ExitCode::SUCCESS
        );
    }
    let esc_link = rscratch.join("esc-repo");
    std::os::unix::fs::symlink(&gs.repo, &esc_link).unwrap();
    let ext_outside = TestDir::new("bl-outside-sym");
    let ext_link = rscratch.join("ext-repo");
    std::os::unix::fs::symlink(ext_outside.path(), &ext_link).unwrap();
    for bad in [
        esc_link,
        ext_link.clone(),
        rscratch.join("sub/../../outside"),
    ] {
        let bstr = bad.to_str().unwrap();
        let (code, _) = run_in(
            &argv(&["git", "--", "-C", bstr, "add", "."]),
            &env,
            &gs.work,
            false,
        );
        assert_eq!(
            code,
            ExitCode::from(126),
            "escape path must refuse: {bad:?}"
        );
    }
    assert_eq!(
        run_in(
            &argv(&["git", "--", "-C", ext_link.to_str().unwrap(), "status"]),
            &env,
            &gs.work,
            false
        )
        .0,
        ExitCode::from(126)
    );
    let linked = rscratch.join("linked-studio");
    git(
        &gs.repo,
        &[
            "worktree",
            "add",
            "-b",
            "wt-scratch",
            linked.to_str().unwrap(),
        ],
    );
    assert_eq!(
        run_in(&argv(&["git", "--", "status"]), &env, &linked, false).0,
        ExitCode::from(126)
    );

    let policy = studio_policy(&gs.sdir);
    let mut err_ctx = GitContext::bare(&policy, &gs.work, &env);
    err_ctx.role_dir = Some(&gs.role_dir);
    err_ctx.work_area = Some(&gs.work);
    err_ctx.repo_root = Some(&gs.repo);
    err_ctx.snapshot_error = Some("bad snapshot");
    assert!(matches!(
        classify_git(&argv(&["-C", rstr, "status"]), &err_ctx).0,
        GuardVerdict::Refuse { .. }
    ));
}
