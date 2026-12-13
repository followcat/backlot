//! `studio member add` against live work: eager task worktrees, writable and
//! readonly delivery, and cleanup through prune/delete.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::EventKind;
use backlot_model::{EventBy, NewEvent};

use crate::cli_testkit::*;
use crate::store::{self, Pending};
use crate::studio_cast_tests::REAL_CAST;

fn repo(root: &Path, name: &str) -> String {
    let p = root.join(name);
    fs::create_dir_all(&p).unwrap();
    git(&p, &["init", "-b", "main"]);
    fs::write(p.join("f"), format!("{name}\n")).unwrap();
    git(&p, &["add", "."]);
    git(&p, &["commit", "-m", "base"]);
    p.to_string_lossy().into_owned()
}

fn workspace(scratch: &Scratch, env: &crate::cli::Env, alpha: &str) {
    let cast = fixture(
        scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{REAL_CAST}"),
    );
    ok(
        env,
        &format!("studio new --title Shop --member {alpha} --cast {cast}"),
    );
}

fn sdir(scratch: &Scratch) -> PathBuf {
    store::studio_dir(&scratch.dir, "acme-shop")
}

fn append_raw(dir: &Path, role: &str, kind: EventKind) {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn add_worktree(repo: &Path, branch: &str, target: &Path, base: Option<&str>) {
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let mut args = vec!["worktree", "add", "-b", branch, target.to_str().unwrap()];
    if let Some(base) = base {
        args.push(base);
    }
    git(repo, &args);
}

#[allow(clippy::too_many_arguments)]
fn prepare_task(
    scratch: &Scratch,
    env: &crate::cli::Env,
    acc: &str,
    task: &str,
    title: &str,
    kind: &str,
    actor: &str,
    readonly: bool,
) {
    ok(
        env,
        &format!("task new --title {title} --kind {kind} --acceptance-file {acc} --as director"),
    );
    let ro = if readonly { " --readonly" } else { "" };
    ok(
        env,
        &format!("cast --task {task} --actor {actor}{ro} --as director"),
    );
    let dir = sdir(scratch);
    let alpha = dir.join("workspace/alpha");
    let branch = format!("backlot/acme-shop/{task}");
    add_worktree(
        &alpha,
        &branch,
        &dir.join("work").join(task).join("alpha"),
        Some("backlot/acme-shop/integration"),
    );
    append_raw(
        &dir,
        "stage",
        EventKind::RoleStarted {
            role: format!("actor-{task}-c1"),
            terminal: None,
            actor: None,
            session_id: None,
            reason: Some("test start".into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    );
}

#[test]
fn running_writable_and_readonly_tasks_survive_and_use_the_added_member() {
    let (scratch, env) = scratch();
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let alpha_src = repo(&outside, "alpha");
    workspace(&scratch, &env, &alpha_src);
    let dir = sdir(&scratch);
    let alpha_ws = dir.join("workspace/alpha");
    add_worktree(
        &alpha_ws,
        "backlot/acme-shop/integration",
        &dir.join("work/integration/alpha"),
        None,
    );
    let req = fixture(&scratch, "req.md", "# req\n");
    ok(
        &env,
        &format!("req revise --file {req} --summary s --as producer"),
    );
    let acc = fixture(&scratch, "acc.md", "# acc\n");
    prepare_task(
        &scratch, &env, &acc, "t1", "one", "feature", "actor-a", false,
    );
    prepare_task(
        &scratch, &env, &acc, "t2", "audit", "audit", "actor-b", true,
    );

    // t1 already has real work in alpha: one committed file and one dirty file.
    let alpha_t1 = dir.join("work/t1/alpha");
    fs::write(alpha_t1.join("committed"), "old work\n").unwrap();
    git(&alpha_t1, &["add", "."]);
    git(&alpha_t1, &["commit", "-m", "alpha work"]);
    fs::write(alpha_t1.join("dirty"), "do not touch\n").unwrap();

    let beta_src = repo(&outside, "beta");
    ok(
        &env,
        &format!("studio member add --member {beta_src} --reason grow"),
    );
    for task in ["t1", "t2"] {
        let beta = dir.join("work").join(task).join("beta");
        assert!(beta.is_dir(), "{beta:?}");
        assert_eq!(
            git(&beta, &["branch", "--show-current"]),
            format!("backlot/acme-shop/{task}")
        );
    }
    assert!(alpha_t1.join("dirty").is_file());
    assert_eq!(git(&alpha_t1, &["log", "-1", "--format=%s"]), "alpha work");

    // A writable actor can commit and deliver in the added member.
    let beta_t1 = dir.join("work/t1/beta");
    let base = git(&beta_t1, &["rev-parse", "HEAD"]);
    fs::write(beta_t1.join("beta-change"), "new work\n").unwrap();
    git(&beta_t1, &["add", "."]);
    git(&beta_t1, &["commit", "-m", "beta work"]);
    let tip = git(&beta_t1, &["rev-parse", "HEAD"]);
    let report = fixture(&scratch, "report.md", "# report\nbeta delivered\n");
    ok(
        &env,
        &format!(
            "deliver --commits beta:{base}..{tip} --report {report} --as actor-t1-c1 --task t1"
        ),
    );
    let state = store::load_state(&dir).unwrap();
    assert_eq!(
        state.tasks["t1"].deliveries[0].commits,
        format!("beta:{base}..{tip}")
    );

    // The readonly audit task sees clean, unmoved worktrees in both members.
    let audit_report = fixture(&scratch, "audit.md", "# audit\nclean\n");
    ok(
        &env,
        &format!("deliver --report {audit_report} --as actor-t2-c1 --task t2"),
    );
    let state = store::load_state(&dir).unwrap();
    assert_eq!(state.tasks["t2"].deliveries[0].commits, "");
}

#[test]
fn prune_and_delete_reap_initial_and_added_members() {
    let (scratch, env) = scratch();
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let alpha_src = repo(&outside, "alpha");
    workspace(&scratch, &env, &alpha_src);
    let beta_src = repo(&outside, "beta");
    ok(
        &env,
        &format!("studio member add --member {beta_src} --reason grow"),
    );
    let dir = sdir(&scratch);
    add_worktree(
        &dir.join("workspace/alpha"),
        "backlot/acme-shop/integration",
        &dir.join("work/integration/alpha"),
        None,
    );
    assert!(dir.join("workspace/alpha").exists());
    assert!(dir.join("workspace/beta").exists());
    assert!(dir.join("work/integration/alpha").exists());
    assert!(dir.join("work/integration/beta").exists());

    ok(&env, "studio finish --force --as user");
    let out = ok(&env, "studio prune acme-shop --force");
    assert!(out.contains("acme-shop"), "{out}");
    assert!(!dir.join("work/integration/alpha").exists());
    assert!(!dir.join("work/integration/beta").exists());

    let out = ok(&env, "studio delete acme-shop --force --json --as user");
    assert!(out.contains("\"archived\": true"), "{out}");
    assert!(!dir.join("workspace/alpha").exists());
    assert!(!dir.join("workspace/beta").exists());
    // The source checkouts are never the studio's to remove.
    assert!(Path::new(&alpha_src).exists());
    assert!(Path::new(&beta_src).exists());
}
