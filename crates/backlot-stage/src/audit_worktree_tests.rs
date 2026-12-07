//! Fail-first tests for audit worktrees starting at the target delivery's
//! end commit rather than integration (single-repo, workspace, fallback,
//! recast reuse, and unchanged non-audit/director-audit tasks).
//! Neutral fixture names only: `acme-shop`, `alice`, `host-a`, `/home/user`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::EventBy;
use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::state::AuditTarget;
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::daemon::Stage;
use crate::reconcile::{Action, Start, reconcile};
use crate::server_fake_core::FakeHcCore;
use crate::store::{self, Pending};

const SUPERVISED_CAST: &str = r#"
mode = "standard"
design_gate = "off"
rework_cap = 2

[producer]
runner = "fake"
model = "model-p"
effort = "high"
permission_profile = "standard"

[director]
runner = "fake"
model = "model-d"
effort = "high"
permission_profile = "standard"

[writer]
runner = "fake"
model = "model-w"
effort = "high"
permission_profile = "standard"

[supervisor]
runner = "fake"
model = "model-s"
effort = "high"
permission_profile = "standard"

[[candidates]]
name = "actor-a"
runner = "fake"
model = "model-a"
effort = "high"
permission_profile = "worktree"
"#;

async fn stage_on(core: &FakeHcCore, base: &Path) -> Stage {
    let endpoint = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: base.to_path_buf(),
        config: base.join("config.toml"),
    });
    let client = Client::connect(&endpoint, None)
        .await
        .expect("connect fake core");
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.exe_dir = base.join("exe").to_string_lossy().into_owned();
    stage.path_env = "/usr/bin:/bin".into();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage
}

fn start_of(dir: &Path, role: &str) -> Start {
    let state = store::load_state(dir).unwrap();
    reconcile("acme-shop", &state, &BTreeMap::new(), 10_000)
        .into_iter()
        .find_map(|a| match a {
            Action::Start(s) if s.role == role => Some(s),
            _ => None,
        })
        .unwrap_or_else(|| panic!("reconcile did not emit Start for {role}"))
}

fn launch_role(base: &Path, sdir: &Path, role: &str) -> Vec<hc_proto::terminal::RunParams> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let core = FakeHcCore::spawn(base.join("hc.sock"), "core-a");
        let stage = stage_on(&core, base).await;
        let state = store::load_state(sdir).unwrap();
        let start = start_of(sdir, role);
        let mut slot = true;
        stage
            .act(
                "acme-shop",
                sdir,
                &state,
                &Action::Start(start),
                &mut slot,
                &Default::default(),
            )
            .await
            .unwrap();
        let runs = core.calls_to("terminal.run");
        runs.into_iter()
            .map(|c| serde_json::from_value(c.params).unwrap())
            .collect()
    })
}

fn setup_single_repo_studio(scratch: &Scratch, env: &Env) -> (PathBuf, PathBuf) {
    let repo = shared_repo(scratch);
    fs::write(repo.join("app.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial app"]);
    let cast = fixture(scratch, "cast.toml", SUPERVISED_CAST);
    ok(
        env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            repo.display()
        ),
    );
    let req = fixture(scratch, "req.md", "# Requirements\nBuild feature\n");
    ok(
        env,
        &format!("req revise --file {req} --summary initial --as producer"),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    (repo, sdir)
}

fn init_member_repo(dir: &Path, file: &str, content: &str) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    fs::write(dir.join(file), content).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "base"]);
}

fn append_event(sdir: &Path, role: &str, kind: EventKind) {
    store::append(sdir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: backlot_model::NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn build_actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "model-a".into(),
        effort: Some("high".into()),
        permission_profile: "worktree".into(),
    }
}

#[test]
fn single_repo_audit_worktree_checks_out_delivery_end_not_integration() {
    let (scratch, env) = scratch();
    let (repo, sdir) = setup_single_repo_studio(&scratch, &env);

    let acc = fixture(&scratch, "acc.md", "# T1\nUpdate app.txt and add new.txt\n");
    ok(
        &env,
        &format!("task new --title BuildApp --kind feature --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");

    // Launch t1's actor so work/t1 is created off integration.
    let runs_t1 = launch_role(&scratch.dir, &sdir, "actor-t1-c1");
    assert_eq!(runs_t1.len(), 1);
    let w1 = sdir.join("work").join("t1");
    let integ = sdir.join("work").join("integration");
    let integ_head = git(&integ, &["rev-parse", "HEAD"]);

    // Actor commits changes only present on the delivery branch (not on integration).
    let base_sha = git(&w1, &["rev-parse", "HEAD"]);
    fs::write(w1.join("app.txt"), "delivered\n").unwrap();
    fs::write(w1.join("delivered_only.txt"), "from delivery\n").unwrap();
    git(&w1, &["add", "."]);
    git(&w1, &["commit", "-m", "deliver app changes"]);
    let end_sha = git(&w1, &["rev-parse", "HEAD"]);
    assert_ne!(end_sha, integ_head);

    let rep = fixture(&scratch, "rep.md", "updated app\n");
    ok(
        &env,
        &format!(
            "deliver --commits {base_sha}..{end_sha} --report {rep} --as actor-t1-c1 --task t1"
        ),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );

    // Supervision pass creates audit task t2; launching t2 checks out end_sha in work/t2.
    assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());
    let state = store::load_state(&sdir).unwrap();
    assert_eq!(
        state.tasks["t2"].audit_for,
        Some(AuditTarget {
            task: "t1".into(),
            delivery: 1,
            review_seq: state.tasks["t1"]
                .pending_supervision
                .as_ref()
                .unwrap()
                .review_seq,
        })
    );

    let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
    assert_eq!(runs_t2.len(), 1);

    let w2 = sdir.join("work").join("t2");
    assert_eq!(git(&w2, &["rev-parse", "HEAD"]), end_sha);
    assert_ne!(git(&w2, &["rev-parse", "HEAD"]), integ_head);
    assert_eq!(
        fs::read_to_string(w2.join("app.txt")).unwrap(),
        "delivered\n"
    );
    assert_eq!(
        fs::read_to_string(w2.join("delivered_only.txt")).unwrap(),
        "from delivery\n"
    );
    let rendered_prompt = fs::read_to_string(sdir.join("prompts").join("actor-t2-c1.md")).unwrap();
    assert!(
        rendered_prompt.contains("checked out at the delivery's end commit")
            && rendered_prompt.contains("delivered code"),
        "rendered audit prompt must note delivered code cwd:\n{rendered_prompt}"
    );
    let audit_acc = fs::read_to_string(sdir.join(&state.tasks["t2"].acceptance)).unwrap();
    assert!(
        audit_acc.contains("Worktree checkout: delivery end commit"),
        "audit acceptance should note delivery end checkout:\n{audit_acc}"
    );

    // An existing audit branch (recast or pruned worktree) attaches without moving.
    git(&repo, &["worktree", "remove", &w2.to_string_lossy()]);
    append_event(
        &sdir,
        "stage",
        EventKind::RoleClosed {
            role: "actor-t2-c1".into(),
            reason: Some("recast".into()),
        },
    );
    append_event(
        &sdir,
        "stage",
        EventKind::TaskCast {
            task: "t2".into(),
            candidate: "supervisor".into(),
            actor: ActorIdentity {
                runner: "fake".into(),
                runner_version: None,
                model: "model-s".into(),
                effort: Some("high".into()),
                permission_profile: "readonly".into(),
            },
            reason: "retry audit".into(),
            tier_override: false,
            priority: None,
        },
    );
    let runs_recast = launch_role(&scratch.dir, &sdir, "actor-t2-c2");
    assert_eq!(runs_recast.len(), 1);
    assert_eq!(git(&w2, &["rev-parse", "HEAD"]), end_sha);
}

#[test]
fn workspace_audit_worktree_branches_delivered_members_and_leaves_untouched_at_integration() {
    let (scratch, env) = scratch();
    let ws = scratch.files.join("ws");
    let api = ws.join("api");
    let web = ws.join("web");
    let docs = ws.join("docs");
    init_member_repo(&api, "svc.txt", "api-base\n");
    init_member_repo(&web, "ui.txt", "web-base\n");
    init_member_repo(&docs, "doc.txt", "docs-base\n");

    let cast = fixture(&scratch, "cast.toml", SUPERVISED_CAST);
    ok(
        &env,
        &format!(
            "studio new --title Shop --member {} --member {} --member {} --cast {cast}",
            api.display(),
            web.display(),
            docs.display(),
        ),
    );
    let req = fixture(&scratch, "req.md", "# Requirements\nUpdate api and web\n");
    ok(
        &env,
        &format!("req revise --file {req} --summary initial --as producer"),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");

    let acc = fixture(&scratch, "acc.md", "# T1\nChange api and web only\n");
    ok(
        &env,
        &format!(
            "task new --title TwoMembers --kind feature --acceptance-file {acc} --as director"
        ),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    launch_role(&scratch.dir, &sdir, "actor-t1-c1");

    let w1 = sdir.join("work").join("t1");
    let integ = sdir.join("work").join("integration");
    let docs_integ_head = git(&integ.join("docs"), &["rev-parse", "HEAD"]);

    let api_base = git(&w1.join("api"), &["rev-parse", "HEAD"]);
    fs::write(w1.join("api/svc.txt"), "api-v2\n").unwrap();
    git(&w1.join("api"), &["add", "."]);
    git(&w1.join("api"), &["commit", "-m", "api change"]);
    let api_end = git(&w1.join("api"), &["rev-parse", "HEAD"]);

    let web_base = git(&w1.join("web"), &["rev-parse", "HEAD"]);
    fs::write(w1.join("web/ui.txt"), "web-v2\n").unwrap();
    git(&w1.join("web"), &["add", "."]);
    git(&w1.join("web"), &["commit", "-m", "web change"]);
    let web_end = git(&w1.join("web"), &["rev-parse", "HEAD"]);

    let rep = fixture(&scratch, "rep.md", "changed api and web\n");
    ok(
        &env,
        &format!(
            "deliver --commits api:{api_base}..{api_end},web:{web_base}..{web_end} --report {rep} --as actor-t1-c1 --task t1"
        ),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );

    assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());
    let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
    assert_eq!(runs_t2.len(), 1);

    let w2 = sdir.join("work").join("t2");
    assert_eq!(git(&w2.join("api"), &["rev-parse", "HEAD"]), api_end);
    assert_eq!(
        fs::read_to_string(w2.join("api/svc.txt")).unwrap(),
        "api-v2\n"
    );
    assert_eq!(git(&w2.join("web"), &["rev-parse", "HEAD"]), web_end);
    assert_eq!(
        fs::read_to_string(w2.join("web/ui.txt")).unwrap(),
        "web-v2\n"
    );
    assert_eq!(
        git(&w2.join("docs"), &["rev-parse", "HEAD"]),
        docs_integ_head
    );
    assert_eq!(
        fs::read_to_string(w2.join("docs/doc.txt")).unwrap(),
        "docs-base\n"
    );
}

#[test]
fn unresolvable_delivery_end_falls_back_to_integration_and_launches() {
    // Subcase A: syntactically invalid range (no `..`) recorded in delivery.
    {
        let (scratch, env) = scratch();
        let (_repo, sdir) = setup_single_repo_studio(&scratch, &env);
        let acc = fixture(&scratch, "acc.md", "# T1\nDo work\n");
        ok(
            &env,
            &format!(
                "task new --title BadSyntax --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let rep = fixture(&scratch, "rep.md", "done\n");
        append_event(
            &sdir,
            "actor-t1-c1",
            EventKind::TaskDelivered {
                task: "t1".into(),
                delivery: 1,
                actor: build_actor(),
                commits: "not-a-range".into(),
                report: rep,
                requirement_version: 1,
                checks: Vec::new(),
                usage: None,
            },
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());

        let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
        assert_eq!(runs_t2.len(), 1, "audit launch must still succeed");

        let state = store::load_state(&sdir).unwrap();
        assert!(
            !state
                .attention
                .iter()
                .any(|a| a.open && a.role == "actor-t2-c1"),
            "fallback must not raise work-area failure attention: {:?}",
            state.attention
        );
        let w2 = sdir.join("work").join("t2");
        let integ = sdir.join("work").join("integration");
        assert_eq!(
            git(&w2, &["rev-parse", "HEAD"]),
            git(&integ, &["rev-parse", "HEAD"])
        );
        let audit_acc = fs::read_to_string(sdir.join(&state.tasks["t2"].acceptance)).unwrap();
        assert!(
            audit_acc
                .to_lowercase()
                .contains("fell back to integration"),
            "audit acceptance must explain fallback:\n{audit_acc}"
        );
    }

    // Subcase B: syntactically valid `sha..sha` whose end commit does not exist in git.
    {
        let (scratch, env) = scratch();
        let (_repo, sdir) = setup_single_repo_studio(&scratch, &env);
        let acc = fixture(&scratch, "acc.md", "# T1\nDo work\n");
        ok(
            &env,
            &format!(
                "task new --title MissingSha --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let rep = fixture(&scratch, "rep.md", "done\n");
        let bad_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        append_event(
            &sdir,
            "actor-t1-c1",
            EventKind::TaskDelivered {
                task: "t1".into(),
                delivery: 1,
                actor: build_actor(),
                commits: format!("0000000000000000000000000000000000000000..{bad_sha}"),
                report: rep,
                requirement_version: 1,
                checks: Vec::new(),
                usage: None,
            },
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());

        let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
        assert_eq!(runs_t2.len(), 1, "audit launch must still succeed");

        let state = store::load_state(&sdir).unwrap();
        let w2 = sdir.join("work").join("t2");
        let integ = sdir.join("work").join("integration");
        assert_eq!(
            git(&w2, &["rev-parse", "HEAD"]),
            git(&integ, &["rev-parse", "HEAD"])
        );
        let audit_acc = fs::read_to_string(sdir.join(&state.tasks["t2"].acceptance)).unwrap();
        assert!(
            audit_acc
                .to_lowercase()
                .contains("fell back to integration")
                && audit_acc.contains(bad_sha),
            "audit acceptance must explain fallback with bad sha:\n{audit_acc}"
        );
    }

    // Subcase C: workspace delivery with one valid member and one bad member SHA.
    {
        let (scratch, env) = scratch();
        let ws = scratch.files.join("ws");
        let api = ws.join("api");
        let web = ws.join("web");
        init_member_repo(&api, "svc.txt", "api-base\n");
        init_member_repo(&web, "ui.txt", "web-base\n");
        let cast = fixture(&scratch, "cast.toml", SUPERVISED_CAST);
        ok(
            &env,
            &format!(
                "studio new --title Shop --member {} --member {} --cast {cast}",
                api.display(),
                web.display(),
            ),
        );
        let req = fixture(&scratch, "req.md", "# Requirements\nPartial fallback\n");
        ok(
            &env,
            &format!("req revise --file {req} --summary initial --as producer"),
        );
        let sdir = store::studio_dir(&scratch.dir, "acme-shop");
        let acc = fixture(&scratch, "acc.md", "# T1\nChange api\n");
        ok(
            &env,
            &format!(
                "task new --title WsPartial --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        launch_role(&scratch.dir, &sdir, "actor-t1-c1");

        let w1 = sdir.join("work").join("t1");
        let integ = sdir.join("work").join("integration");
        let web_integ_head = git(&integ.join("web"), &["rev-parse", "HEAD"]);
        let api_base = git(&w1.join("api"), &["rev-parse", "HEAD"]);
        fs::write(w1.join("api/svc.txt"), "api-v2\n").unwrap();
        git(&w1.join("api"), &["add", "."]);
        git(&w1.join("api"), &["commit", "-m", "api change"]);
        let api_end = git(&w1.join("api"), &["rev-parse", "HEAD"]);

        let bad_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        let rep = fixture(&scratch, "rep.md", "done\n");
        append_event(
            &sdir,
            "actor-t1-c1",
            EventKind::TaskDelivered {
                task: "t1".into(),
                delivery: 1,
                actor: build_actor(),
                commits: format!(
                    "api:{api_base}..{api_end},web:0000000000000000000000000000000000000000..{bad_sha}"
                ),
                report: rep,
                requirement_version: 1,
                checks: Vec::new(),
                usage: None,
            },
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());

        let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
        assert_eq!(runs_t2.len(), 1, "audit launch must still succeed");

        let w2 = sdir.join("work").join("t2");
        assert_eq!(git(&w2.join("api"), &["rev-parse", "HEAD"]), api_end);
        assert_eq!(git(&w2.join("web"), &["rev-parse", "HEAD"]), web_integ_head);
        let state = store::load_state(&sdir).unwrap();
        let audit_acc = fs::read_to_string(sdir.join(&state.tasks["t2"].acceptance)).unwrap();
        assert!(
            audit_acc
                .to_lowercase()
                .contains("fell back to integration")
                && audit_acc.contains("member 'web'")
                && audit_acc.contains(bad_sha),
            "workspace acceptance must explain web fallback:\n{audit_acc}"
        );
    }
}

#[test]
fn build_task_and_director_audit_task_still_branch_from_integration() {
    let (scratch, env) = scratch();
    let (repo, sdir) = setup_single_repo_studio(&scratch, &env);

    // Ensure integration branch exists at base, then move `main` ahead on source repo
    // so `integration` != `HEAD` of `repo`.
    let acc = fixture(&scratch, "acc.md", "# Work\nCheck base\n");
    ok(
        &env,
        &format!("task new --title First --kind feature --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    launch_role(&scratch.dir, &sdir, "actor-t1-c1");
    let integ = sdir.join("work").join("integration");
    let integ_head = git(&integ, &["rev-parse", "HEAD"]);

    let ahead_sha = commit_in(&repo, "main moved ahead");
    assert_ne!(ahead_sha, integ_head);

    // Build task t2 and director-made `--kind audit` task t3 (no `audit_for`).
    ok(
        &env,
        &format!("task new --title BuildTwo --kind feature --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t2 --actor actor-a --as director");
    ok(
        &env,
        &format!("task new --title DirAudit --kind audit --acceptance-file {acc} --as director"),
    );
    ok(
        &env,
        "cast --task t3 --actor actor-a --readonly --as director",
    );

    let runs_t2 = launch_role(&scratch.dir, &sdir, "actor-t2-c1");
    let runs_t3 = launch_role(&scratch.dir, &sdir, "actor-t3-c1");
    assert_eq!(runs_t2.len(), 1);
    assert_eq!(runs_t3.len(), 1);

    let state = store::load_state(&sdir).unwrap();
    assert!(state.tasks["t2"].audit_for.is_none());
    assert!(state.tasks["t3"].audit_for.is_none());
    assert_eq!(
        git(&sdir.join("work").join("t2"), &["rev-parse", "HEAD"]),
        integ_head
    );
    assert_eq!(
        git(&sdir.join("work").join("t3"), &["rev-parse", "HEAD"]),
        integ_head
    );
}
