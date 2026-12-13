//! Every conversion refusal is pre-write: no ledger event, workspace,
//! manifest, staging path or worktree mutation comes from the refused add.

use std::fs;
use std::path::PathBuf;

use backlot_model::event::EventKind;
use backlot_model::{EventBy, NewEvent};

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store::{self, Pending};
use crate::studio_cast_tests::REAL_CAST;
use crate::studio_convert_testkit::*;
use crate::test_support::TestDir;

fn append_raw(dir: &std::path::Path, kind: EventKind) {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("stage"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn quick_finished(
    scratch: &Scratch,
    env: &Env,
    extra: &str,
    checks: bool,
) -> (TestDir, PathBuf, PathBuf) {
    let outside = TestDir::new("backlot-refusal-src");
    let alpha = if extra.contains("--no-git") {
        let dir = outside.join("alpha");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    } else {
        repo_at(&outside, "alpha")
    };
    let beta = repo_at(&outside, "beta");
    let mut cast = format!("design_gate = \"off\"\n{REAL_CAST}");
    if checks {
        cast.push_str("\n[[checks]]\nname = \"unit\"\nrun = \"true\"\ntimeout_s = 60\n");
    }
    let cast = fixture(scratch, "cast-refusal.toml", &cast);
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!(" {extra}")
    };
    ok(
        env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}{extra}",
            alpha.display()
        ),
    );
    ok(env, "studio finish --force --as user");
    (outside, alpha, beta)
}

fn assert_refused_no_write(env: &Env, dir: &std::path::Path, cmd: &str, needle: &str) {
    let before = event_count(dir);
    let msg = refused(env, cmd);
    assert!(msg.contains(needle), "{msg} missing {needle:?}");
    assert_eq!(event_count(dir), before, "{cmd} wrote an event");
    assert!(!dir.join("workspace").exists(), "{cmd} created workspace");
    assert!(
        !dir.join("workspace.json").exists(),
        "{cmd} created manifest"
    );
    assert!(!dir.join("work/.convert-integration").exists());
}

#[test]
fn convert_refusals_write_nothing() {
    // A live single-repository studio hears the finish-first hint.
    let (scratch, env) = crate::cli_testkit::scratch();
    let outside = TestDir::new("backlot-live-src");
    let alpha = repo_at(&outside, "alpha");
    let beta = repo_at(&outside, "beta");
    let cast = fixture(
        &scratch,
        "cast-live.toml",
        &format!("design_gate = \"off\"\n{REAL_CAST}"),
    );
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            alpha.display()
        ),
    );
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    assert_refused_no_write(
        &env,
        &dir,
        &format!(
            "studio member add --member {} --reason grow",
            beta.display()
        ),
        "finish it first",
    );
    assert_refused_no_write(
        &env,
        &dir,
        &format!(
            "studio member add --member {} --reason grow --as director",
            beta.display()
        ),
        "user's call",
    );

    // Finished --no-git and --machine studios refuse before touching paths.
    for (extra, needle) in [("--no-git", "no-git"), ("--machine host-b", "--machine")] {
        let (scratch, env) = crate::cli_testkit::scratch();
        let (_outside, _alpha, beta) = quick_finished(&scratch, &env, extra, false);
        let dir = store::studio_dir(&scratch.dir, "acme-shop");
        assert_refused_no_write(
            &env,
            &dir,
            &format!(
                "studio member add --member {} --reason grow",
                beta.display()
            ),
            needle,
        );
    }

    // Declared checks spell out the reopen → check remove → finish path;
    // leftover run directories are treated the same way.
    let (scratch, env) = crate::cli_testkit::scratch();
    let (_outside, _alpha, beta) = quick_finished(&scratch, &env, "", true);
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    assert_refused_no_write(
        &env,
        &dir,
        &format!(
            "studio member add --member {} --reason grow",
            beta.display()
        ),
        "reopen it, run `backlot studio check remove <name>`",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    fs::create_dir_all(fx.sdir.join("checks/run-1")).unwrap();
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "reopen it, run `backlot studio check remove <name>`",
    );

    // State gates: a non-terminal task and a live role both refuse pre-write.
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    append_raw(
        &fx.sdir,
        EventKind::TaskCreated {
            task: "t2".into(),
            title: "open".into(),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/a.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    );
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "every task terminal",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    append_raw(
        &fx.sdir,
        EventKind::RoleStarted {
            role: "director".into(),
            terminal: None,
            actor: None,
            session_id: None,
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    );
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "no role live, held or restarting",
    );

    // Names, collisions and pre-existing conversion paths.
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow --repo-name Bad",
            fx.beta.display()
        ),
        "bad member name",
    );
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow --repo-name beta",
            fx.beta.display()
        ),
        "collides with the original",
    );
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member other={} --reason grow",
            fx.alpha.display()
        ),
        "shares a git repository",
    );
    // The person's own `workspace/` stays exactly as it was: still there,
    // still empty, no manifest beside it.
    fs::create_dir(fx.sdir.join("workspace")).unwrap();
    let before = event_count(&fx.sdir);
    let msg = refused(
        &env,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
    );
    assert!(msg.contains("workspace path already exists"), "{msg}");
    assert_eq!(event_count(&fx.sdir), before);
    assert_eq!(fs::read_dir(fx.sdir.join("workspace")).unwrap().count(), 0);
    assert!(!fx.sdir.join("workspace.json").exists());
    assert!(!fx.sdir.join("work/.convert-integration").exists());

    // Dirty and unknown work entries, wrong integration branch, detached
    // ahead task work, a missing original and a colliding member branch.
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    fs::write(fx.sdir.join("work/integration/dirty"), "x").unwrap();
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "work/integration is dirty",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    fs::create_dir(fx.sdir.join("work/stray")).unwrap();
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "unexpected entry",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    git(
        &fx.sdir.join("work/integration"),
        &["checkout", "-b", "wrong"],
    );
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "expected 'backlot/acme-shop/integration'",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    let task = fx.sdir.join("work/t1");
    git(&task, &["checkout", "--detach"]);
    commit_in(&task, "ahead");
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "commits not on backlot/acme-shop/t1",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    fs::rename(&fx.alpha, fx.outside.join("alpha-moved")).unwrap();
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "missing or is not a git repository root",
    );
    let (scratch, env) = crate::cli_testkit::scratch();
    let fx = finished_single(&scratch, &env);
    git(&fx.beta, &["branch", "backlot/acme-shop/integration"]);
    assert_refused_no_write(
        &env,
        &fx.sdir,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
        "already has branch 'backlot/acme-shop/integration'",
    );
}
