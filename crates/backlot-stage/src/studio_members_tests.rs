//! Tests for `studio new --member` and `--new-repo`: binding, untouched
//! checkouts, rollback on error, `--dry-run`, and validation refusals.

use std::fs;
use std::path::Path;

use crate::cli_testkit::{commit_in, fixture, git, ok, refused, scratch, usage};
use crate::doc_req_studio_seed::FAKE_CAST;
use crate::gitcmd::real_git;
use crate::store;
use crate::test_support::same_path;
use crate::workareas::{self, Area};

fn init_repo(dir: &Path, file: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    fs::write(dir.join(file), "v1\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "init"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn worktree_count(repo: &Path) -> usize {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .count()
}

fn has_prunable_worktree(repo: &Path) -> bool {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .any(|l| l.starts_with("prunable"))
}

#[test]
fn studio_new_three_members_and_new_repo_binds_and_leaves_sources_untouched() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);

    // 1) Branch ref member (`web#feat-ui`), while source stays checked out on `main`.
    let web = scratch.files.join("web");
    let web_main = init_repo(&web, "web.txt");
    git(&web, &["checkout", "-b", "feat-ui"]);
    let web_feat = commit_in(&web, "feat-ui-commit");
    git(&web, &["checkout", "main"]);
    fs::write(web.join("local-dirty.txt"), "keep me\n").unwrap();

    // 2) Explicit commit SHA member (`api#<sha>`), while source moves ahead on `main`.
    let api = scratch.files.join("api");
    let api_v1 = init_repo(&api, "api.txt");
    let api_v2 = commit_in(&api, "v2");

    // 3) Configured remote ref (`worker#origin/dev`) whose new commit is only on bare origin.
    let origin = scratch.files.join("worker-origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    let seed = scratch.files.join("worker-seed");
    init_repo(&seed, "worker.txt");
    git(
        &seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&seed, &["push", "origin", "main"]);
    let worker = scratch.files.join("worker");
    git(
        &scratch.files,
        &["clone", origin.to_str().unwrap(), worker.to_str().unwrap()],
    );
    git(&seed, &["checkout", "-b", "dev"]);
    let worker_dev = commit_in(&seed, "dev-from-origin");
    git(&seed, &["push", "origin", "dev"]);

    let cmd = format!(
        "studio new --studio acme-shop --title Shop --member {}#feat-ui --member {}#{api_v1} --member {}#origin/dev --new-repo proto --cast {cast} --as user",
        web.display(),
        api.display(),
        worker.display(),
    );
    let out = ok(&env, &cmd);
    assert!(out.contains("studio.created 'Shop'"), "{out}");

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let ws = sdir.join("workspace");
    assert!(!ws.join(".worktrees").exists());
    assert!(!web.join(".worktrees").exists());

    let state = store::load_state(&sdir).unwrap();
    let cfg = state.studio.as_ref().unwrap();
    assert!(same_path(&cfg.repo, &ws));
    assert_eq!(cfg.members.len(), 4, "{:?}", cfg.members);

    assert_eq!(git(&ws.join("web"), &["rev-parse", "HEAD"]), web_feat);
    assert_eq!(git(&ws.join("api"), &["rev-parse", "HEAD"]), api_v1);
    assert_eq!(git(&ws.join("worker"), &["rev-parse", "HEAD"]), worker_dev);
    assert_eq!(
        git(&ws.join("proto"), &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
    assert!(git(&ws.join("proto"), &["rev-parse", "HEAD"]).len() >= 40);

    // Source checkouts and active branches stay completely untouched.
    assert_eq!(git(&web, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git(&web, &["rev-parse", "HEAD"]), web_main);
    assert!(
        git(&web, &["status", "--porcelain"]).contains("local-dirty.txt"),
        "source dirty file vanished"
    );
    assert_eq!(git(&api, &["rev-parse", "HEAD"]), api_v2);
    assert_eq!(git(&worker, &["symbolic-ref", "--short", "HEAD"]), "main");

    // Existing `workareas::ensure` builds per-task trees for all 4 workspace members.
    let mut g = real_git;
    let work_path = workareas::ensure(
        &mut g,
        "acme-shop",
        &cfg.repo,
        &cfg.members,
        cfg.no_git,
        &sdir,
        &Area::Task("t1".into()),
    )
    .unwrap();
    for leaf in ["web", "api", "worker", "proto"] {
        assert!(work_path.join(leaf).is_dir(), "missing work/t1/{leaf}");
    }
}

#[test]
fn rollback_on_third_member_failure_undoes_all_worktrees_and_dirs() {
    let (scratch, mut env) = scratch();
    env.vars.remove("BACKLOT_STUDIO");
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);

    let r1 = scratch.files.join("r1");
    let r2 = scratch.files.join("r2");
    init_repo(&r1, "a.txt");
    init_repo(&r2, "b.txt");

    let origin = scratch.files.join("r3-origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    let r3 = scratch.files.join("r3");
    init_repo(&r3, "c.txt");
    git(&r3, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&r3, &["push", "origin", "main"]);

    // Local bad ref on 3rd member refuses cleanly and leaves nothing behind.
    let err_local = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --member {} --member {}#missing-branch --cast {cast} --as user",
            r1.display(),
            r2.display(),
            r3.display(),
        ),
    );
    assert!(err_local.contains("r3"), "{err_local}");
    assert!(err_local.contains("missing-branch"), "{err_local}");
    assert!(!store::studio_dir(&scratch.dir, "s1").exists());
    assert_eq!(worktree_count(&r1), 1);
    assert_eq!(worktree_count(&r2), 1);

    // Failing remote fetch on 3rd member after r1 and r2 worktrees were created
    // rolls back both worktrees, prunes source repos, and deletes workspace + studio dir.
    let err_remote = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --member {} --member {}#origin/no-such-branch --cast {cast} --as user",
            r1.display(),
            r2.display(),
            r3.display(),
        ),
    );
    assert!(err_remote.contains("r3"), "{err_remote}");
    assert!(err_remote.contains("git fetch origin"), "{err_remote}");
    assert!(!store::studio_dir(&scratch.dir, "s1").exists());
    assert_eq!(worktree_count(&r1), 1);
    assert_eq!(worktree_count(&r2), 1);
    assert!(!has_prunable_worktree(&r1));
    assert!(!has_prunable_worktree(&r2));

    // Drop before `commit()` (simulating `store::append` failure) rolls back everything too.
    {
        let mut g = real_git;
        let members = vec![
            backlot_model::members::MemberSpec {
                name: "r1".into(),
                path: r1.to_string_lossy().into_owned(),
                git_ref: None,
            },
            backlot_model::members::MemberSpec {
                name: "r2".into(),
                path: r2.to_string_lossy().into_owned(),
                git_ref: None,
            },
        ];
        let _guard = crate::members_ops::materialize(&scratch.dir, "s2", &members, &[], &mut g)
            .expect("materialize succeeds");
        assert_eq!(worktree_count(&r1), 2);
        assert!(
            store::studio_dir(&scratch.dir, "s2")
                .join("workspace")
                .is_dir()
        );
    }
    assert_eq!(worktree_count(&r1), 1);
    assert_eq!(worktree_count(&r2), 1);
    assert!(!store::studio_dir(&scratch.dir, "s2").exists());
}

#[test]
fn dry_run_validates_without_writes_and_prints_plan_lines() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);
    let checks_cast = fixture(
        &scratch,
        "cast-checks.toml",
        &format!("{FAKE_CAST}\n[[checks]]\nname = \"lint\"\nrun = \"true\"\n"),
    );

    let web = scratch.files.join("web");
    let web_head = init_repo(&web, "web.txt");
    let origin = scratch.files.join("worker-origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    let seed = scratch.files.join("worker-seed");
    init_repo(&seed, "worker.txt");
    git(
        &seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&seed, &["push", "origin", "main"]);
    let worker = scratch.files.join("worker");
    git(
        &scratch.files,
        &["clone", origin.to_str().unwrap(), worker.to_str().unwrap()],
    );
    git(&seed, &["checkout", "-b", "dev"]);
    commit_in(&seed, "unfetched-dev");
    git(&seed, &["push", "origin", "dev"]);

    let worker_main_short = git(&worker, &["rev-parse", "--short=7", "origin/main"]);
    let web_short = git(&web, &["rev-parse", "--short=7", &web_head]);

    let dry = ok(
        &env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {}#main --member worker_m={}#origin/main --member worker_d={}#origin/dev --new-repo proto#trunk --cast {cast} --dry-run",
            web.display(),
            worker.display(),
            worker.display(),
        ),
    );
    assert!(
        dry.contains(&format!("web ← {} @ main ({web_short})", web.display())),
        "{dry}"
    );
    assert!(
        dry.contains(&format!(
            "worker_m ← {} @ origin/main ({worker_main_short}, will fetch)",
            worker.display()
        )),
        "{dry}"
    );
    assert!(
        dry.contains(&format!(
            "worker_d ← {} @ origin/dev (will fetch)",
            worker.display()
        )),
        "{dry}"
    );
    assert!(dry.contains("proto ← new repo (trunk)"), "{dry}");

    // Nothing touched on disk and origin/dev was NOT fetched locally.
    assert!(!store::studio_dir(&scratch.dir, "acme-shop").exists());
    let check_unfetched = std::process::Command::new("git")
        .args([
            "-C",
            worker.to_str().unwrap(),
            "rev-parse",
            "--verify",
            "origin/dev",
        ])
        .output()
        .unwrap();
    assert!(!check_unfetched.status.success(), "dry run must not fetch");

    // `[[checks]]` cast fails on dry-run.
    let err_checks = refused(
        &env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {} --cast {checks_cast} --dry-run",
            web.display(),
        ),
    );
    assert!(err_checks.contains("[[checks]]"), "{err_checks}");
}

#[test]
fn refuses_invalid_combinations_duplicates_and_machine() {
    let (scratch, mut env) = scratch();
    env.vars.remove("BACKLOT_STUDIO");
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);
    let r1 = scratch.files.join("r1");
    let r2 = scratch.files.join("dup");
    let parent = scratch.files.join("parent");
    init_repo(&r1, "a.txt");
    init_repo(&r2, "b.txt");
    init_repo(&parent, "p.txt");
    let sub = parent.join("subdir");
    fs::create_dir_all(&sub).unwrap();

    // Duplicate names across members and `--new-repo`
    let dup = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --new-repo r1 --cast {cast} --as user",
            r1.display()
        ),
    );
    assert!(dup.contains("duplicate member name 'r1'"), "{dup}");

    let dup2 = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member dup={} --member {} --cast {cast} --as user",
            r1.display(),
            r2.display()
        ),
    );
    assert!(dup2.contains("duplicate member name 'dup'"), "{dup2}");

    // Mutual exclusions + `--machine` refusal
    let both = usage(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --repo {} --member {} --cast {cast}",
            r1.display(),
            r2.display()
        ),
    );
    assert!(both.contains("--repo"), "{both}");

    let with_machine = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --machine host-b --cast {cast} --as user",
            r1.display()
        ),
    );
    assert!(with_machine.contains("--machine"), "{with_machine}");

    let with_init = usage(
        &env,
        "studio new --studio s1 --title S1 --new-repo proto --init --cast cast.toml",
    );
    assert!(with_init.contains("--init"), "{with_init}");

    let with_no_git = usage(
        &env,
        "studio new --studio s1 --title S1 --new-repo proto --no-git --cast cast.toml",
    );
    assert!(with_no_git.contains("--no-git"), "{with_no_git}");

    let with_interactive = usage(
        &env,
        &format!(
            "studio new --studio s1 --member {} --interactive",
            r1.display()
        ),
    );
    assert!(
        with_interactive.contains("--interactive"),
        "{with_interactive}"
    );

    // Plain subdirectory of a git repo must be rejected as not a git repository root.
    let sub_err = refused(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --cast {cast} --as user",
            sub.display()
        ),
    );
    assert!(sub_err.contains("not a git repository"), "{sub_err}");

    // Non-conforming basename (`Acme.App`) refused unless explicitly renamed.
    let dotted = scratch.files.join("Acme.App");
    init_repo(&dotted, "x.txt");
    let bad_name = usage(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member {} --cast {cast}",
            dotted.display()
        ),
    );
    assert!(bad_name.contains("Acme.App"), "{bad_name}");
    let dry_renamed = ok(
        &env,
        &format!(
            "studio new --studio s1 --title S1 --member acme_app={} --cast {cast} --dry-run",
            dotted.display()
        ),
    );
    assert!(dry_renamed.contains("acme_app ←"), "{dry_renamed}");
}
