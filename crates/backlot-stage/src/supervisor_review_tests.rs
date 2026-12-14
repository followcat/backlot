//! Fail-first tests for Supervisor Phase 2: Review (审片).
//! Neutral fixture names only: `acme-shop`, `alice`, `host-a`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::EventBy;
use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::state::TaskStatus;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::daemon::Stage;
use crate::guard::run_in;
use crate::ratelimit::AGENT_ERROR;
use crate::store::{self, Pending};

pub(crate) const SUPERVISED_CAST: &str = r#"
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

[[candidates]]
name = "actor-b"
runner = "fake"
model = "model-b"
effort = "high"
permission_profile = "worktree"
"#;

async fn fake_stage(base: &Path) -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let Some(Ok(hello_bytes)) = Some(reader.read_line().await) else {
            return;
        };
        let Ok(Some(hello_line)) = Ok::<_, ()>(hello_bytes) else {
            return;
        };
        let req: Value = serde_json::from_slice(&hello_line).unwrap();
        assert_eq!(req["method"], "hello");
        let hello = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": req["id"],
            "result": {
                "generation": 1,
                "version": "fake-core 0.0",
                "framed": true,
                "core": {"id": "core-fake-1", "name": "fake-core"},
                "methods": [
                    "terminal.run",
                    "terminal.close",
                    "terminal.kill",
                    "terminal.rm",
                    "terminal.send",
                    "terminal.keys",
                    "terminal.label",
                    "terminal.list",
                    "terminal.read",
                    "events.subscribe"
                ],
                "features": [],
            }
        }))
        .unwrap();
        let _ = write.write_all(&hello).await;
        let _ = write.write_all(b"\n").await;

        let mut term_seq = 0u64;
        while let Ok(Some(frame)) = reader.read_frame().await {
            if frame.channel != 0 || frame.kind != Kind::Data {
                continue;
            }
            let req: Value = serde_json::from_slice(&frame.payload).unwrap();
            let method = req["method"].as_str().unwrap_or("");
            let result = match method {
                "terminal.run" => {
                    term_seq += 1;
                    json!({
                        "address": format!("fake://term-{term_seq}"),
                        "name": req["params"]["name"],
                        "labels": {},
                        "argv": [],
                        "cwd": "",
                        "state": "live",
                    })
                }
                "terminal.list" => json!({"terminals": []}),
                "terminal.read" => json!({"text": ""}),
                _ => json!({}),
            };
            let reply = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": result,
            }))
            .unwrap();
            if write
                .write_all(&Frame::data(0, reply).encode())
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage
}

fn tick(base: &Path, now_ms: u64) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut stage = fake_stage(base).await;
        stage.tick_at(&Default::default(), now_ms).await.unwrap();
    });
}

pub(crate) fn setup_studio_with_repo(scratch: &Scratch, env: &Env, cast_toml: &str) -> PathBuf {
    let repo = shared_repo(scratch);
    let cast = fixture(scratch, "cast.toml", cast_toml);
    ok(
        env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            repo.display()
        ),
    );
    let req = fixture(scratch, "req.md", "# Requirements\nBuild widget\n");
    ok(
        env,
        &format!("req revise --file {req} --summary initial --as producer"),
    );
    repo
}

fn append_event(base: &Path, role: &str, kind: EventKind) {
    let dir = store::studio_dir(base, "acme-shop");
    store::append(&dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: backlot_model::NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

#[test]
fn cast_review_modes_parse_default_refuse_and_show() {
    let (scratch, env) = scratch();
    // Default omits `review` in `cast show`.
    let cast_default = fixture(&scratch, "cast-default.toml", SUPERVISED_CAST);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast_default}"),
    );
    let shown = ok(&env, "studio cast show");
    assert!(
        !shown.contains("review ="),
        "default review=\"all\" must be omitted by cast show: {shown}"
    );

    // Every valid mode parses; non-default modes print in `cast show`.
    for mode in ["all", "high", "requested", "off"] {
        let toml = SUPERVISED_CAST.replace(
            "permission_profile = \"standard\"\n\n[[candidates]]",
            &format!("permission_profile = \"standard\"\nreview = \"{mode}\"\n\n[[candidates]]"),
        );
        let path = fixture(&scratch, &format!("cast-{mode}.toml"), &toml);
        let parsed = crate::commands::read_cast(Path::new(&path))
            .unwrap_or_else(|e| panic!("review={mode} failed to parse: {}", e.message()));
        assert!(parsed.supervisor.is_some());
        if mode != "all" {
            ok(&env, &format!("studio cast set --file {path}"));
            let shown_mode = ok(&env, "studio cast show");
            assert!(
                shown_mode.contains(&format!("review = \"{mode}\"")),
                "expected review = \"{mode}\" in cast show:\n{shown_mode}"
            );
        }
    }

    // Back to default omits `review` again.
    ok(&env, &format!("studio cast set --file {cast_default}"));
    let shown_back = ok(&env, "studio cast show");
    assert!(!shown_back.contains("review ="), "{shown_back}");

    // Unknown value refused by name.
    let bogus = SUPERVISED_CAST.replace(
        "permission_profile = \"standard\"\n\n[[candidates]]",
        "permission_profile = \"standard\"\nreview = \"always\"\n\n[[candidates]]",
    );
    let bogus_path = fixture(&scratch, "cast-bogus.toml", &bogus);
    let err = crate::commands::read_cast(Path::new(&bogus_path))
        .expect_err("invalid review must be refused")
        .message()
        .to_string();
    assert!(
        err.contains("always"),
        "refusal should name invalid value 'always': {err}"
    );

    // Phase 1 ledger without `review` field replays unchanged cleanly.
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let raw_before = fs::read_to_string(sdir.join("events.jsonl")).unwrap();
    let line1 = raw_before.lines().next().unwrap();
    let parsed_ev: backlot_model::Event = serde_json::from_str(line1).unwrap();
    assert_eq!(serde_json::to_string(&parsed_ev).unwrap(), line1);
}

#[test]
fn supervised_all_accept_holds_creates_audit_and_pass_completes() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let integ = shared_area(&scratch, "integration");

    // Pre-seed consult session on fixed `supervisor` seat to ensure audit uses a fresh session.
    append_event(
        &scratch.dir,
        "stage",
        EventKind::RoleStarted {
            role: "supervisor".into(),
            terminal: Some("bl-acme-shop-supervisor".into()),
            actor: Some(ActorIdentity {
                runner: "fake".into(),
                runner_version: None,
                model: "model-s".into(),
                effort: Some("high".into()),
                permission_profile: "standard".into(),
            }),
            session_id: Some("consult-sess-99".into()),
            reason: Some("consult".into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    );

    let acc1 = fixture(
        &scratch,
        "acc1.md",
        "# T1 Acceptance\n- Implement foo() returning 42.\n",
    );
    ok(
        &env,
        &format!("task new --title BuildFoo --kind feature --acceptance-file {acc1} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    let rep1 = fixture(&scratch, "rep1.md", "Implemented foo()\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );

    // Dependent task t2 cannot be cast while t1 is pending supervision.
    let acc2 = fixture(&scratch, "acc2.md", "# T2 Acceptance\n- Use foo()\n");
    ok(
        &env,
        &format!(
            "task new --title UseFoo --kind feature --acceptance-file {acc2} --depends-on t1 --as director"
        ),
    );

    // Director accepts t1 -> becomes pending supervision, NOT closed/accepted yet.
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );
    let status_v: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
    assert_eq!(status_v["tasks"]["t1"]["status"], "pending_supervision");
    assert!(status_v["finished"].is_null());

    // Integration of t1 is held behind supervision finishing:
    // 1) dependent cast t2 is refused
    let dep_refused = refused(&env, "cast --task t2 --actor actor-a --as director");
    assert!(
        dep_refused.contains("t1"),
        "expected dependency hold on t1, got: {dep_refused}"
    );
    // 2) guard refuses merging t1 branch into integration while pending supervision
    let mut guard_vars = env.vars.clone();
    guard_vars.insert("BACKLOT_ROLE".into(), "director".into());
    guard_vars.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
    let guard_env = Env { vars: guard_vars };
    let (g_code, g_msg) = run_in(
        &["git".into(), "merge".into(), "backlot/acme-shop/t1".into()],
        &guard_env,
        &integ,
        false,
    );
    assert_ne!(
        g_code,
        std::process::ExitCode::SUCCESS,
        "guard must refuse merging pending_supervision branch into integration: {g_msg:?}"
    );
    assert!(
        g_msg
            .as_deref()
            .unwrap_or("")
            .contains("pending supervision"),
        "expected pending supervision refusal, got: {g_msg:?}"
    );

    // Stage tick creates audit task t3 (--kind audit, --readonly, candidate supervisor, fresh session)
    // and generates acceptance carrying build acceptance + range + evidence rule.
    tick(&scratch.dir, 10_000);
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(
        state.tasks.contains_key("t3"),
        "stage should create audit task t3: {:?}",
        state.tasks.keys().collect::<Vec<_>>()
    );
    let t3 = &state.tasks["t3"];
    assert_eq!(t3.task_kind, "audit");
    let cast3 = t3.cast.as_ref().expect("audit t3 cast");
    assert_eq!(cast3.candidate, "supervisor");
    assert_eq!(cast3.actor.runner, "fake");
    assert_eq!(cast3.actor.model, "model-s");
    assert_eq!(cast3.actor.effort.as_deref(), Some("high"));
    assert_eq!(cast3.actor.permission_profile, "readonly");

    // Audit role is actor-t3-c1 in a fresh session (never consult seat's session).
    let desired = crate::reconcile::reconcile("acme-shop", &state, &BTreeMap::new(), 11_000);
    let start_t3 = desired
        .iter()
        .find_map(|a| match a {
            crate::reconcile::Action::Start(s) if s.role == "actor-t3-c1" => Some(s),
            _ => None,
        })
        .expect("reconcile wants actor-t3-c1");
    assert_eq!(start_t3.resume, None, "audit must start in a fresh session");
    assert_ne!(start_t3.terminal, "bl-acme-shop-supervisor");

    // Generated audit acceptance carries build acceptance, commit range, and evidence rule.
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let audit_acc = fs::read_to_string(sdir.join(&t3.acceptance)).unwrap();
    assert!(
        audit_acc.contains("Implement foo() returning 42."),
        "{audit_acc}"
    );
    assert!(audit_acc.contains(&c1), "{audit_acc}");
    assert!(audit_acc.to_lowercase().contains("evidence"), "{audit_acc}");
    // The audit judges the criteria, not the director's call or the
    // builder's narrative: no director verdict, and the builder's report
    // comes after the criteria, labelled as claims to verify.
    assert!(!audit_acc.contains("Director verdict"), "{audit_acc}");
    let criteria = audit_acc
        .find("## Target acceptance criteria")
        .expect("criteria");
    let claims = audit_acc
        .find("## Builder's own claims (verify, don't trust)")
        .expect("claims section");
    let report = audit_acc.find("Implemented foo()").expect("report body");
    assert!(criteria < claims && claims < report, "{audit_acc}");

    // Prepare readonly audit worktree & submit verdict: pass.
    let _w3 = shared_area(&scratch, "t3");
    let pass_argv = [
        "verdict",
        "--task",
        "t3",
        "--verdict",
        "pass",
        "--report",
        "-",
        "--as",
        "actor-t3-c1",
    ]
    .map(String::from);
    crate::cli_testkit::run_stdin_no_role_ancestor(
        &pass_argv,
        &env,
        Some(
            "# Audit Pass\n\nRead the delivery diff in the supervised build task and its tests. \
              Inspected checks/model-tests.log and reran the focused pass test. \
              Verified the pass completes the audit and unblocks the dependent task.\n",
        ),
    )
    .unwrap();

    // t1 accept completes, t3 is terminal, and integration merge + dependent cast unblock.
    let after_v: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
    assert_eq!(after_v["tasks"]["t1"]["status"], "accepted");
    assert_eq!(after_v["tasks"]["t3"]["status"], "accepted");
    let (g_after, g_after_msg) = run_in(
        &[
            "git".into(),
            "merge".into(),
            "backlot/acme-shop/t1".into(),
            "--no-edit".into(),
        ],
        &guard_env,
        &integ,
        false,
    );
    assert_eq!(
        g_after,
        std::process::ExitCode::SUCCESS,
        "after audit pass, integration merge must be allowed: {g_after_msg:?}"
    );
    ok(&env, "cast --task t2 --actor actor-a --as director");
}

#[test]
fn audit_changes_requested_evidence_rule_rework_and_cap() {
    let (scratch, env) = scratch();
    // Set rework_cap = 1 so one audit send-back + second send-back hits cap.
    let cast_cap1 = SUPERVISED_CAST.replace("rework_cap = 2", "rework_cap = 1");
    setup_studio_with_repo(&scratch, &env, &cast_cap1);
    let acc = fixture(&scratch, "acc.md", "# Acceptance\nReturn non-zero\n");
    ok(
        &env,
        &format!("task new --title FixBug --kind fix --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");

    // Round 1 -> deliver -> director accepts -> audit created (t2).
    let c1 = commit_in(&w1, "v1");
    let rep1 = fixture(&scratch, "rep1.md", "fixed v1\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
    );
    tick(&scratch.dir, 10_000);
    let _w2 = shared_area(&scratch, "t2");

    // changes-requested WITHOUT findings refuses.
    let err_none = refused(
        &env,
        &format!("verdict --task t2 --verdict changes-requested --report {rep1} --as actor-t2-c1"),
    );
    assert!(
        err_none.to_lowercase().contains("evidence"),
        "missing findings must refuse naming evidence: {err_none}"
    );

    // changes-requested with finding WITHOUT evidence refuses.
    let no_ev = fixture(
        &scratch,
        "no-ev.json",
        r#"[{"id":"F1","summary":"looks suspicious","severity":"medium"}]"#,
    );
    let err_no_ev = refused(
        &env,
        &format!(
            "verdict --task t2 --verdict changes-requested --report {rep1} --findings {no_ev} --as actor-t2-c1"
        ),
    );
    assert!(
        err_no_ev.to_lowercase().contains("evidence"),
        "finding without evidence must refuse: {err_no_ev}"
    );

    // changes-requested WITH valid evidence succeeds and sends t1 back to rework (Running, round 1 of 1).
    let with_ev = fixture(
        &scratch,
        "with-ev.json",
        r#"[{"id":"F1","summary":"returns zero","severity":"high","cause":"delivery_defect","evidence":{"command":"cargo test","output":"assertion failed: got 0"}}]"#,
    );
    ok(
        &env,
        &format!(
            "verdict --task t2 --verdict changes-requested --report {rep1} --findings {with_ev} --as actor-t2-c1"
        ),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let s1 = store::load_state(&sdir).unwrap();
    assert_eq!(s1.tasks["t1"].status, TaskStatus::Running);
    assert_eq!(s1.tasks["t1"].rework_rounds, 1);
    let notices = crate::notices::owed(&s1, &sdir);
    assert!(
        notices
            .iter()
            .any(|n| n.to == "actor-t1-c1" && n.label == "rework" && n.body.contains("F1")),
        "build actor must get rework notice with audit finding F1: {notices:?}"
    );

    // Round 2 -> deliver -> director accepts -> second audit (t3) requests changes again -> hits rework_cap -> AtCap (person).
    let c2 = commit_in(&w1, "v2");
    let rep2 = fixture(&scratch, "rep2.md", "fixed v2\n");
    ok(
        &env,
        &format!("deliver --commits {c2}^..{c2} --report {rep2} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 2 --verdict accepted --conclusion ok2 --as director",
    );
    tick(&scratch.dir, 20_000);
    let _w3 = shared_area(&scratch, "t3");
    ok(
        &env,
        &format!(
            "verdict --task t3 --verdict changes-requested --report {rep2} --findings {with_ev} --as actor-t3-c1"
        ),
    );
    let s2 = store::load_state(&sdir).unwrap();
    assert_eq!(s2.tasks["t1"].status, TaskStatus::AtCap);
    let cap_notices = crate::notices::owed(&s2, &sdir);
    assert!(
        cap_notices
            .iter()
            .any(|n| n.to == "producer" && n.label == "at-cap"),
        "capped task must escalate to producer/person: {cap_notices:?}"
    );
}

#[test]
fn selection_modes_high_requested_readonly_and_no_supervisor() {
    // 1) high mode: normal priority accepts straight away; high priority triggers pending_supervision.
    {
        let (scratch, env) = scratch();
        let cast_high = SUPERVISED_CAST.replace(
            "permission_profile = \"standard\"\n\n[[candidates]]",
            "permission_profile = \"standard\"\nreview = \"high\"\n\n[[candidates]]",
        );
        setup_studio_with_repo(&scratch, &env, &cast_high);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");

        ok(
            &env,
            &format!("task new --title LowP --kind feature --acceptance-file {acc} --as director"),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "low");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        let st1: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
        assert_eq!(st1["tasks"]["t1"]["status"], "accepted");

        ok(
            &env,
            &format!("task new --title HighP --kind feature --acceptance-file {acc} --as director"),
        );
        ok(
            &env,
            "cast --task t2 --actor actor-a --priority high --as director",
        );
        let w2 = shared_area(&scratch, "t2");
        let c2 = commit_in(&w2, "high");
        ok(
            &env,
            &format!("deliver --commits {c2}^..{c2} --report {rep} --as actor-t2-c1 --task t2"),
        );
        ok(
            &env,
            "review --task t2 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        let st2: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
        assert_eq!(st2["tasks"]["t2"]["status"], "pending_supervision");
    }

    // 2) requested mode: task new --supervised AND task supervise --task t2 trigger supervision; unmarked does not;
    //    readonly & --kind audit are never supervised even under "all".
    {
        let (scratch, env) = scratch();
        let cast_req = SUPERVISED_CAST.replace(
            "permission_profile = \"standard\"\n\n[[candidates]]",
            "permission_profile = \"standard\"\nreview = \"requested\"\n\n[[candidates]]",
        );
        setup_studio_with_repo(&scratch, &env, &cast_req);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");

        // t1 unflagged -> immediate accept
        ok(
            &env,
            &format!("task new --title Plain --kind feature --acceptance-file {acc} --as director"),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "plain");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert_eq!(
            store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
                .unwrap()
                .tasks["t1"]
                .status,
            TaskStatus::Accepted
        );

        // t2 via `task new --supervised`
        ok(
            &env,
            &format!(
                "task new --title SupNew --kind feature --acceptance-file {acc} --supervised --as director"
            ),
        );
        ok(&env, "cast --task t2 --actor actor-a --as director");
        let w2 = shared_area(&scratch, "t2");
        let c2 = commit_in(&w2, "supnew");
        ok(
            &env,
            &format!("deliver --commits {c2}^..{c2} --report {rep} --as actor-t2-c1 --task t2"),
        );
        ok(
            &env,
            "review --task t2 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        let st2: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
        assert_eq!(st2["tasks"]["t2"]["status"], "pending_supervision");

        // t3 via `task supervise --task t3`
        ok(
            &env,
            &format!(
                "task new --title SupFlag --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "task supervise --task t3 --as director");
        ok(&env, "cast --task t3 --actor actor-a --as director");
        let w3 = shared_area(&scratch, "t3");
        let c3 = commit_in(&w3, "supflag");
        ok(
            &env,
            &format!("deliver --commits {c3}^..{c3} --report {rep} --as actor-t3-c1 --task t3"),
        );
        ok(
            &env,
            "review --task t3 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        let st3: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
        assert_eq!(st3["tasks"]["t3"]["status"], "pending_supervision");
    }

    // 3) "all" never supervises readonly or --kind audit or deliveries under supervisor's own identity.
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");

        // readonly non-audit task
        ok(
            &env,
            &format!(
                "task new --title RoRead --kind analysis --acceptance-file {acc} --as director"
            ),
        );
        ok(
            &env,
            "cast --task t1 --actor actor-a --readonly --as director",
        );
        let _w1 = shared_area(&scratch, "t1");
        ok(
            &env,
            &format!("deliver --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert_eq!(
            store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
                .unwrap()
                .tasks["t1"]
                .status,
            TaskStatus::Accepted
        );

        // --kind audit task
        ok(
            &env,
            &format!(
                "task new --title ManAudit --kind audit --acceptance-file {acc} --as director"
            ),
        );
        ok(
            &env,
            "cast --task t2 --actor actor-a --readonly --as director",
        );
        let _w2 = shared_area(&scratch, "t2");
        ok(
            &env,
            &format!("deliver --report {rep} --as actor-t2-c1 --task t2"),
        );
        ok(
            &env,
            "review --task t2 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert_eq!(
            store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
                .unwrap()
                .tasks["t2"]
                .status,
            TaskStatus::Accepted
        );

        // Delivery under supervisor's own identity (take-over independence)
        let (sc_sup, env_sup) = crate::cli_testkit::scratch();
        let sup_cast = format!(
            "{SUPERVISED_CAST}\n[[candidates]]\nname = \"actor-sup\"\nrunner = \"fake\"\nmodel = \"model-s\"\neffort = \"high\"\npermission_profile = \"standard\"\n"
        );
        setup_studio_with_repo(&sc_sup, &env_sup, &sup_cast);
        let acc3 = fixture(&sc_sup, "acc3.md", "# Acc\n");
        let rep3 = fixture(&sc_sup, "rep3.md", "done\n");
        ok(
            &env_sup,
            &format!(
                "task new --title SelfSup --kind feature --acceptance-file {acc3} --as director"
            ),
        );
        ok(&env_sup, "cast --task t1 --actor actor-sup --as director");
        let w3 = work_area(&sc_sup, "t1");
        let c3 = commit_in(&w3, "sup-work");
        ok(
            &env_sup,
            &format!("deliver --commits {c3}^..{c3} --report {rep3} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env_sup,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        let sdir3 = store::studio_dir(&sc_sup.dir, "acme-shop");
        assert_eq!(
            store::load_state(&sdir3).unwrap().tasks["t1"].status,
            TaskStatus::Accepted
        );
    }

    // 4) Studio without [supervisor] behaves unchanged.
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(
            &scratch,
            &env,
            &format!("design_gate = \"off\"\n{CAST_TOML}"),
        );
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");
        ok(
            &env,
            &format!("task new --title Unsup --kind feature --acceptance-file {acc} --as director"),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = work_area(&scratch, "t1");
        let c1 = commit_in(&w1, "unsup");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        assert_eq!(
            store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
                .unwrap()
                .tasks["t1"]
                .status,
            TaskStatus::Accepted
        );
    }
}

#[test]
fn dispute_once_per_audit_card_uphold_and_overrule() {
    // Subcase A: uphold (cancel dispute card) -> rework; second dispute refused; role cannot apply card.
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
        let acc = fixture(&scratch, "acc.md", "# Acc\nCheck edge case\n");
        let rep = fixture(&scratch, "rep.md", "done\n");
        ok(
            &env,
            &format!("task new --title Edge --kind feature --acceptance-file {acc} --as director"),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "edge");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion clean --as director",
        );
        tick(&scratch.dir, 10_000);
        let _w2 = shared_area(&scratch, "t2");
        let findings = fixture(
            &scratch,
            "f.json",
            r#"[{"id":"F9","summary":"edge panic","severity":"high","cause":"delivery_defect","evidence":"test_edge panicked at line 12"}]"#,
        );
        ok(
            &env,
            &format!(
                "verdict --task t2 --verdict changes-requested --report {rep} --findings {findings} --as actor-t2-c1"
            ),
        );

        ok(
            &env,
            "dispute --task t1 --reason false-positive-on-test-fixture --as director",
        );
        // Second dispute on same audit is refused.
        let second = refused(&env, "dispute --task t1 --reason try-again --as director");
        assert!(
            second.contains("already been disputed") || second.contains("once"),
            "{second}"
        );

        // Card exists in hollywood and carries finding, director reason, and range.
        let list = ok(&env, "card list");
        let card_id = list
            .split_whitespace()
            .find(|w| w.starts_with('c') && w[1..].chars().all(|c| c.is_ascii_digit()))
            .expect("dispute card id")
            .to_string();
        let shown = ok(&env, &format!("card show {card_id}"));
        assert!(shown.contains("F9"), "card missing finding: {shown}");
        assert!(
            shown.contains("false-positive-on-test-fixture"),
            "card missing director reason: {shown}"
        );
        assert!(shown.contains(&c1), "card missing range: {shown}");

        // Applying or cancelling card as director is refused (person-only).
        let role_apply = refused(&env, &format!("card apply {card_id} --as director"));
        assert!(role_apply.contains("user"), "{role_apply}");

        // Person upholds audit (cancels dispute) -> tick executes -> rework triggers on t1.
        ok(
            &env,
            &format!("card cancel {card_id} --reason audit-is-right --as user"),
        );
        tick(&scratch.dir, 20_000);
        let sdir = store::studio_dir(&scratch.dir, "acme-shop");
        let state = store::load_state(&sdir).unwrap();
        assert_eq!(state.tasks["t1"].status, TaskStatus::Running);
        let notices = crate::notices::owed(&state, &sdir);
        assert!(
            notices
                .iter()
                .any(|n| n.to == "actor-t1-c1" && n.label == "rework"),
            "uphold must trigger rework notice: {notices:?}"
        );

        // Second dispute still refused even after uphold.
        let after_uphold = refused(&env, "dispute --task t1 --reason retry --as director");
        assert!(
            after_uphold.contains("already been disputed") || after_uphold.contains("once"),
            "{after_uphold}"
        );
    }

    // Subcase B: overrule (apply dispute card) -> accept completes!
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");
        ok(
            &env,
            &format!(
                "task new --title OverruleMe --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "overrule");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict partially-accepted --conclusion minor-doc-gap --as director",
        );
        tick(&scratch.dir, 10_000);
        let _w2 = shared_area(&scratch, "t2");
        let findings = fixture(
            &scratch,
            "f.json",
            r#"[{"id":"F2","summary":"style nit","severity":"low","evidence":"checked diff line 3"}]"#,
        );
        ok(
            &env,
            &format!(
                "verdict --task t2 --verdict changes-requested --report {rep} --findings {findings} --as actor-t2-c1"
            ),
        );
        ok(
            &env,
            "dispute --task t1 --reason acceptable-gap --as director",
        );
        let list = ok(&env, "card list");
        let card_id = list
            .split_whitespace()
            .find(|w| w.starts_with('c') && w[1..].chars().all(|c| c.is_ascii_digit()))
            .expect("dispute card id")
            .to_string();
        ok(&env, &format!("card apply {card_id} --as user"));
        tick(&scratch.dir, 20_000);
        let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
        assert_eq!(
            state.tasks["t1"].status,
            TaskStatus::PartiallyAccepted,
            "overrule completes accept with director's original verdict"
        );
    }
}

#[test]
fn abandoned_or_twice_failed_audit_completes_with_supervision_skipped() {
    // Subcase A: audit abandoned -> completes with `supervision skipped` info attention.
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");
        ok(
            &env,
            &format!(
                "task new --title SkipAbandon --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "abandon-audit");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        tick(&scratch.dir, 10_000);
        ok(
            &env,
            "task abandon --task t2 --reason audit-stalled --as director",
        );
        tick(&scratch.dir, 20_000);
        let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
        assert_eq!(state.tasks["t1"].status, TaskStatus::Accepted);
        assert!(
            state
                .attention
                .iter()
                .any(|a| a.reason == "supervision skipped" && !a.needs_user),
            "expected informational `supervision skipped` attention: {:?}",
            state.attention
        );
    }

    // Subcase B: audit fails once -> retries once cleanly (`c2`); fails second time -> `supervision skipped` + accept completes.
    {
        let (scratch, env) = scratch();
        setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
        let acc = fixture(&scratch, "acc.md", "# Acc\n");
        let rep = fixture(&scratch, "rep.md", "done\n");
        ok(
            &env,
            &format!(
                "task new --title FailTwice --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(&env, "cast --task t1 --actor actor-a --as director");
        let w1 = shared_area(&scratch, "t1");
        let c1 = commit_in(&w1, "fail-twice");
        ok(
            &env,
            &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
        );
        tick(&scratch.dir, 10_000);

        // First failure on audit c1 (`agent error` attention on `actor-t2-c1`).
        append_event(
            &scratch.dir,
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t2-c1".into(),
                reason: AGENT_ERROR.into(),
                detail: "runner crashed #1".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        );
        tick(&scratch.dir, 20_000);
        let mid_v: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
        assert_eq!(
            mid_v["tasks"]["t1"]["status"], "pending_supervision",
            "first audit failure retries instead of skipping"
        );
        let mid = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
        assert_eq!(mid.tasks["t2"].casts.len(), 2, "expected fresh retry c2");

        // Second failure on audit c2 -> abandons audit & skips supervision, completing t1.
        append_event(
            &scratch.dir,
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t2-c2".into(),
                reason: AGENT_ERROR.into(),
                detail: "runner crashed #2".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        );
        tick(&scratch.dir, 30_000);
        let end = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
        assert_eq!(end.tasks["t1"].status, TaskStatus::Accepted);
        assert_eq!(end.tasks["t2"].status, TaskStatus::Abandoned);
        assert!(
            end.attention
                .iter()
                .any(|a| a.reason == "supervision skipped" && !a.needs_user),
            "expected informational `supervision skipped` attention: {:?}",
            end.attention
        );
    }
}

#[test]
fn legacy_ledger_without_supervised_stays_accepted_and_upgrade_supervises_new_accept() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let integ = shared_area(&scratch, "integration");
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");

    let acc1 = fixture(&scratch, "acc1.md", "# T1\nDone before upgrade\n");
    ok(
        &env,
        &format!(
            "task new --title LegacyTask --kind feature --acceptance-file {acc1} --as director"
        ),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "legacy");
    let rep1 = fixture(&scratch, "rep1.md", "legacy impl\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );

    // Simulate a pre-Phase-2 `task.reviewed` written to the ledger with no `review`
    // in `studio.created` and no `supervised` field in `task.reviewed`.
    let events_path = sdir.join("events.jsonl");
    let before_lines = fs::read_to_string(&events_path).unwrap();
    let next_seq = before_lines.lines().count() as u64 + 1;
    let first_line = before_lines.lines().next().unwrap();
    assert!(
        !first_line.contains("\"review\""),
        "default `[supervisor]` cast must not emit `review`: {first_line}"
    );
    let legacy_review_line = format!(
        "{{\"seq\":{next_seq},\"ts_ms\":5000,\"by\":{{\"role\":\"director\"}},\"kind\":\"task.reviewed\",\"task\":\"t1\",\"delivery\":1,\"reviewer\":\"director\",\"verdict\":\"accepted\",\"conclusion\":\"legacy ok\"}}\n"
    );
    fs::write(&events_path, format!("{before_lines}{legacy_review_line}")).unwrap();

    // 1) Replay stays `Accepted`, `pending_supervision == None`, `ready_to_finish == true`,
    //    `guard_git` allows integration, and stage pass appends nothing.
    let loaded = store::load_state(&sdir).unwrap();
    assert_eq!(loaded.tasks["t1"].status, TaskStatus::Accepted);
    assert!(loaded.tasks["t1"].pending_supervision.is_none());
    let summary = backlot_model::summary::summary_with_bodies(
        &[("acme-shop".into(), loaded)],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        9_000,
    );
    assert!(summary.studios[0].ready_to_finish);

    let changed_before = crate::supervisor_review::pass(&sdir, 10_000).unwrap();
    assert!(
        !changed_before,
        "legacy accepted task must not trigger new supervision audit"
    );
    let after_pass_lines = fs::read_to_string(&events_path).unwrap();
    assert_eq!(after_pass_lines.lines().count(), next_seq as usize);

    let mut guard_vars = env.vars.clone();
    guard_vars.insert("BACKLOT_ROLE".into(), "director".into());
    guard_vars.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
    let (g_code, g_msg) = run_in(
        &[
            "git".into(),
            "merge".into(),
            "backlot/acme-shop/t1".into(),
            "--no-edit".into(),
        ],
        &Env { vars: guard_vars },
        &integ,
        false,
    );
    assert_eq!(
        g_code,
        std::process::ExitCode::SUCCESS,
        "legacy accepted branch must stay mergeable: {g_msg:?}"
    );

    // 2) On that same studio after the upgrade, a NEW accept through `backlot review`
    //    records `supervised: true`, holds in `pending_supervision`, and spawns an audit.
    let acc2 = fixture(&scratch, "acc2.md", "# T2\nNew post-upgrade task\n");
    ok(
        &env,
        &format!("task new --title NewTask --kind feature --acceptance-file {acc2} --as director"),
    );
    ok(&env, "cast --task t2 --actor actor-a --as director");
    let w2 = shared_area(&scratch, "t2");
    let c2 = commit_in(&w2, "post-upgrade");
    let rep2 = fixture(&scratch, "rep2.md", "post-upgrade impl\n");
    ok(
        &env,
        &format!("deliver --commits {c2}^..{c2} --report {rep2} --as actor-t2-c1 --task t2"),
    );
    ok(
        &env,
        "review --task t2 --delivery 1 --verdict accepted --conclusion post-upgrade-ok --as director",
    );

    let after_rev = store::load_state(&sdir).unwrap();
    assert_eq!(after_rev.tasks["t1"].status, TaskStatus::Accepted);
    assert_eq!(after_rev.tasks["t2"].status, TaskStatus::PendingSupervision);
    assert!(after_rev.tasks["t2"].reviews[0].supervised);
    let log_after = fs::read_to_string(&events_path).unwrap();
    let last_line = log_after.lines().last().unwrap();
    assert!(
        last_line.contains("\"supervised\":true"),
        "new post-upgrade accept must persist `supervised: true`: {last_line}"
    );

    let changed_after = crate::supervisor_review::pass(&sdir, 20_000).unwrap();
    assert!(changed_after, "new accept must start supervision audit");
    let audited = store::load_state(&sdir).unwrap();
    assert!(audited.tasks.contains_key("t3"), "expected audit task t3");
    assert_eq!(audited.tasks["t3"].task_kind, "audit");
    assert_eq!(audited.tasks["t1"].status, TaskStatus::Accepted);
}

#[test]
fn audit_casts_the_recast_supervisor_not_the_created_cast() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);

    // The person recasts the supervisor after the studio was created.
    append_event(
        &scratch.dir,
        "user",
        EventKind::RoleRecast {
            role: "supervisor".into(),
            actor: ActorIdentity {
                runner: "fake".into(),
                runner_version: None,
                model: "model-s2".into(),
                effort: Some("xhigh".into()),
                permission_profile: "standard".into(),
            },
            reason: Some("switch every supervisor".into()),
            card: None,
        },
    );

    let acc1 = fixture(&scratch, "acc1.md", "# T1 Acceptance\n- Implement foo().\n");
    ok(
        &env,
        &format!("task new --title BuildFoo --kind feature --acceptance-file {acc1} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    let rep1 = fixture(&scratch, "rep1.md", "Implemented foo()\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );

    tick(&scratch.dir, 10_000);
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    let cast = state.tasks["t2"].cast.as_ref().expect("audit t2 cast");
    assert_eq!(cast.candidate, "supervisor");
    assert_eq!(
        cast.actor.model, "model-s2",
        "audit must use the recast supervisor"
    );
    assert_eq!(cast.actor.effort.as_deref(), Some("xhigh"));
    assert_eq!(cast.actor.permission_profile, "readonly");

    // The retry path shares the same resolution.
    let created = state
        .studio
        .as_ref()
        .unwrap()
        .roles
        .supervisor
        .as_ref()
        .unwrap();
    let again = crate::supervisor_review::audit_actor(&state, created.actor());
    assert_eq!(again.model, "model-s2");
    assert_eq!(again.permission_profile, "readonly");
}

/// Run `verdict --task t2 ... --report -` as the audit actor with `stdin` as
/// the report body, plus any extra flags (e.g. `--findings <file>`).
fn run_verdict_stdin(env: &Env, extra: &[&str], stdin: &str) -> Result<String, crate::cli::Fail> {
    let mut argv: Vec<String> = [
        "verdict",
        "--task",
        "t2",
        "--verdict",
        "changes-requested",
        "--report",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    argv.extend(extra.iter().map(|s| s.to_string()));
    argv.push("--as".into());
    argv.push("actor-t2-c1".into());
    crate::cli_testkit::run_stdin_no_role_ancestor(&argv, env, Some(stdin))
}

/// Run `verdict --task t2 --verdict pass --report -` as the audit actor.
fn run_pass_verdict_stdin(env: &Env, stdin: &str) -> Result<String, crate::cli::Fail> {
    let argv: Vec<String> = [
        "verdict",
        "--task",
        "t2",
        "--verdict",
        "pass",
        "--report",
        "-",
        "--as",
        "actor-t2-c1",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    crate::cli_testkit::run_stdin_no_role_ancestor(&argv, env, Some(stdin))
}

fn usage_message(result: Result<String, crate::cli::Fail>) -> String {
    match result {
        Err(crate::cli::Fail::Usage(m)) => m,
        other => panic!("expected usage error, got {other:?}"),
    }
}

#[test]
fn audit_stdin_report_may_carry_one_findings_json_block() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let acc = fixture(&scratch, "acc.md", "# Acceptance\nReturn non-zero\n");
    ok(
        &env,
        &format!("task new --title FixBug --kind fix --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "v1");
    let rep1 = fixture(&scratch, "rep1.md", "fixed v1\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
    );
    tick(&scratch.dir, 10_000);
    let _w2 = shared_area(&scratch, "t2");

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let ledger = sdir.join("events.jsonl");
    let lines = || fs::read_to_string(&ledger).unwrap().lines().count();

    // A changes-requested verdict with neither findings nor a block keeps the
    // existing evidence refusal, and appends nothing.
    let before = lines();
    let no_source = run_verdict_stdin(&env, &[], "# audit\n\nblocking defect\n").unwrap_err();
    assert!(
        no_source.message().to_lowercase().contains("evidence"),
        "missing findings must refuse naming evidence: {}",
        no_source.message()
    );
    assert_eq!(lines(), before, "a refused verdict appends no event");

    // `--findings <file>` plus a block is a duplicate source.
    let with_ev = fixture(
        &scratch,
        "with-ev.json",
        r#"[{"id":"F1","summary":"returns zero","severity":"high","cause":"delivery_defect","evidence":"acceptance requires non-zero; function returns 0"}]"#,
    );
    let block = "```findings-json\n[]\n```\n";
    let dup = usage_message(run_verdict_stdin(
        &env,
        &["--findings", &with_ev],
        &format!("# audit\n\n{block}"),
    ));
    assert_eq!(
        dup,
        "--findings: cannot be used with a findings-json block in --report -"
    );
    assert_eq!(lines(), before);

    // Two blocks are refused.
    let two = usage_message(run_verdict_stdin(
        &env,
        &[],
        &format!("# audit\n\n{block}\n{block}"),
    ));
    assert_eq!(two, "--report -: expected at most one findings-json block");
    assert_eq!(lines(), before);

    // Malformed JSON is refused with the stdin wording.
    let bad = usage_message(run_verdict_stdin(
        &env,
        &[],
        "# audit\n\n```findings-json\n{not json\n```\n",
    ));
    assert!(
        bad.starts_with("--report -: findings-json block is invalid JSON: "),
        "{bad}"
    );
    assert_eq!(lines(), before);

    // An unknown cause is refused with the stdin wording.
    let unknown = usage_message(run_verdict_stdin(
        &env,
        &[],
        "# audit\n\n```findings-json\n[{\"id\":\"F1\",\"summary\":\"s\",\"severity\":\"high\",\"cause\":\"made_up\"}]\n```\n",
    ));
    assert_eq!(
        unknown,
        "--report -: finding 'F1' has an unknown cause; use one of the ledger causes"
    );
    assert_eq!(lines(), before);

    // A file-backed report ignores a fenced block: it is ordinary text, so
    // the verdict still lacks a findings source and refuses.
    let file_report = fixture(
        &scratch,
        "audit-block.md",
        "# audit\n\n```findings-json\n[]\n```\n",
    );
    let file_refused = refused(
        &env,
        &format!(
            "verdict --task t2 --verdict changes-requested --report {file_report} --as actor-t2-c1"
        ),
    );
    assert!(
        file_refused.to_lowercase().contains("evidence"),
        "a block in a file report is not a findings source: {file_refused}"
    );
    assert_eq!(lines(), before);

    // One valid block with evidence records the same findings the file form
    // parses, and the report copy keeps the block.
    let json = r#"[{"id":"F1","summary":"returns zero","severity":"high","cause":"delivery_defect","evidence":"acceptance requires non-zero; function returns 0"}]"#;
    run_verdict_stdin(
        &env,
        &[],
        &format!("# audit\n\n```findings-json\n{json}\n```\n"),
    )
    .unwrap();
    let state = store::load_state(&sdir).unwrap();
    assert_eq!(state.tasks["t1"].status, TaskStatus::Running);
    assert_eq!(state.tasks["t1"].rework_rounds, 1);
    let outcome = state.tasks["t1"]
        .latest_supervision
        .as_ref()
        .expect("t1 carries the audit verdict");
    let expected: Vec<backlot_model::event::Finding> = serde_json::from_str(json).unwrap();
    assert_eq!(outcome.findings, expected);
    let copied = fs::read_to_string(sdir.join(&outcome.report)).unwrap();
    assert!(
        copied.contains("```findings-json"),
        "the report copy keeps the block: {copied}"
    );
}

#[test]
fn a_vacuous_pass_verdict_is_refused_before_the_audit_closes() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let acc = fixture(&scratch, "acc.md", "# Acceptance\nReturn non-zero\n");
    ok(
        &env,
        &format!("task new --title FixBug --kind fix --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "v1");
    let rep1 = fixture(&scratch, "rep1.md", "fixed v1\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
    );
    tick(&scratch.dir, 10_000);
    let _w2 = shared_area(&scratch, "t2");

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let ledger = sdir.join("events.jsonl");
    let lines = || fs::read_to_string(&ledger).unwrap().lines().count();
    let before = lines();

    // The historical t16/t22 placeholder is refused before the audit closes.
    let placeholder = run_pass_verdict_stdin(&env, "probe").unwrap_err();
    assert!(
        placeholder.message().contains("diffs")
            && placeholder.message().contains("tests/checks")
            && placeholder.message().contains("verified"),
        "placeholder refusal must be actionable: {}",
        placeholder.message()
    );
    assert_eq!(lines(), before, "a refused verdict appends no event");

    // Empty/whitespace stdin is refused with the same guidance.
    let empty = run_pass_verdict_stdin(&env, "   \n").unwrap_err();
    assert!(empty.message().contains("diffs"), "{}", empty.message());
    assert_eq!(lines(), before);

    // A one-line file-backed body is refused too.
    let short = fixture(&scratch, "short.md", "Checks pass.\n");
    let short_err = refused(
        &env,
        &format!("verdict --task t2 --verdict pass --report {short} --as actor-t2-c1"),
    );
    assert!(
        short_err.contains("too short") || short_err.contains("placeholder"),
        "one-line report must be refused: {short_err}"
    );
    assert_eq!(lines(), before);

    // A substantive report records the pass and closes both tasks.
    let body = "# audit verdict\n\nRead the delivery diff in src/validate.rs and its tests. \
        Inspected checks/model-tests.log and reran the focused guard test. \
        Verified that a placeholder pass is refused while a substantive pass still validates.\n";
    run_pass_verdict_stdin(&env, body).unwrap();
    assert!(lines() > before);
    let state = store::load_state(&sdir).unwrap();
    assert_eq!(state.tasks["t1"].status, TaskStatus::Accepted);
    assert_eq!(state.tasks["t2"].status, TaskStatus::Accepted);
    let outcome = state.tasks["t1"]
        .latest_supervision
        .as_ref()
        .expect("t1 carries the pass outcome");
    assert_eq!(
        outcome.verdict,
        backlot_model::supervise::AuditVerdict::Pass
    );
    let copied = fs::read_to_string(sdir.join(&outcome.report)).unwrap();
    assert_eq!(copied, body, "the archived report keeps the full body");
}

#[test]
fn recast_supervisor_identity_is_its_own_work_for_supervision() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let recast = ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "model-a".into(),
        effort: Some("high".into()),
        permission_profile: "worktree".into(),
    };
    // The supervisor is recast to the same identity as candidate actor-a.
    append_event(
        &scratch.dir,
        "user",
        EventKind::RoleRecast {
            role: "supervisor".into(),
            actor: recast,
            reason: None,
            card: None,
        },
    );
    let acc1 = fixture(&scratch, "acc1.md", "# T1 Acceptance\n- Implement foo().\n");
    ok(
        &env,
        &format!("task new --title BuildFoo --kind feature --acceptance-file {acc1} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    let rep1 = fixture(&scratch, "rep1.md", "Implemented foo()\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );
    // The supervisor never audits work made under its own (current) identity.
    let v: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
    assert_eq!(v["tasks"]["t1"]["status"], "accepted");
}

const SUPERVISED_GATE_CAST: &str = r#"
mode = "standard"
design_gate = "required"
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

[[candidates]]
name = "actor-b"
runner = "fake"
model = "model-b"
effort = "high"
permission_profile = "worktree"
"#;

#[test]
fn unsigned_design_defers_supervision_audit_spawn_until_signed() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_GATE_CAST);
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");

    // Sign v1's design through the skip path so tasks may be cast at all.
    ok(
        &env,
        "design open --as producer --suggest-skip --reason trivial",
    );
    ok(&env, "design sign --skip --reason agreed --note go");

    // Accept a delivery into pending supervision, but do not run the pass yet.
    let acc1 = fixture(&scratch, "acc1.md", "# T1 Acceptance\n- Implement foo().\n");
    ok(
        &env,
        &format!("task new --title BuildFoo --kind feature --acceptance-file {acc1} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    let rep1 = fixture(&scratch, "rep1.md", "Implemented foo()\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );
    let st = store::load_state(&sdir).unwrap();
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);

    // A new requirement version resets the design to unsigned — the exact state
    // that froze a live studio: the audit spawn's `task.created`/`task.cast`
    // hit `require_signed` and the refusal aborted the studio's whole pass.
    let req2 = fixture(&scratch, "req2.md", "# Requirements v2\nBigger widget\n");
    ok(
        &env,
        &format!("req revise --file {req2} --summary v2 --as producer"),
    );
    let st = store::load_state(&sdir).unwrap();
    assert_ne!(
        st.design_phase(),
        backlot_model::design::DesignPhase::Signed,
        "req revision must leave the design unsigned"
    );

    // The pass must defer the spawn, not error: `Ok(false)`, no audit task.
    let changed = crate::supervisor_review::pass(&sdir, 30_000).unwrap();
    assert!(
        !changed,
        "an unsigned design gate must defer the audit spawn"
    );
    let st = store::load_state(&sdir).unwrap();
    assert!(
        !st.tasks.contains_key("t2"),
        "no audit task may spawn while the design is unsigned"
    );
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);

    // Once v2 is signed the defer lifts and the same pass spawns the audit.
    ok(
        &env,
        "design open --as producer --suggest-skip --reason trivial --req 2",
    );
    ok(&env, "design sign --skip --reason agreed --note go");
    let changed = crate::supervisor_review::pass(&sdir, 40_000).unwrap();
    assert!(changed, "a signed design must let the audit spawn");
    let st = store::load_state(&sdir).unwrap();
    assert!(st.tasks.contains_key("t2"), "expected audit task t2");
    assert_eq!(st.tasks["t2"].task_kind, "audit");
}

mod delta_evidence_tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use backlot_model::EventBy;
    use backlot_model::event::{ActorIdentity, EventKind, UpstreamChange};

    use crate::cli::Env;
    use crate::cli_testkit::*;
    use crate::store::{self, Pending, PendingFile};

    const CAST_WITH_CHECKS: &str = r#"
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
permission_profile = "readonly"
review = "all"

[[candidates]]
name = "actor-a"
runner = "fake"
model = "model-a"
effort = "high"
permission_profile = "worktree"

[[checks]]
name = "unit"
run = "cargo test -p unit"

[[checks]]
name = "lint"
run = "cargo clippy"

[[checks]]
name = "smoke"
run = "echo smoke"
expect = "OK"

[[checks]]
name = "slow"
run = "sleep 5"
"#;

    fn builder_actor() -> ActorIdentity {
        ActorIdentity {
            runner: "fake".into(),
            runner_version: None,
            model: "model-a".into(),
            effort: Some("high".into()),
            permission_profile: "worktree".into(),
        }
    }

    fn setup_studio_with_cast(
        scratch: &Scratch,
        env: &Env,
        cast_toml: &str,
    ) -> (PathBuf, PathBuf, String) {
        let repo = shared_repo(scratch);
        fs::write(repo.join("app.txt"), "base\n").unwrap();
        fs::write(repo.join("keep.txt"), "untouched\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        let base_sha = git(&repo, &["rev-parse", "HEAD"]);

        let cast = fixture(scratch, "cast.toml", cast_toml);
        ok(
            env,
            &format!(
                "studio new --title Shop --repo {} --cast {cast}",
                repo.display()
            ),
        );
        let req = fixture(scratch, "req.md", "# Req\nBuild feature\n");
        ok(
            env,
            &format!("req revise --file {req} --summary init --as producer"),
        );
        let acc = fixture(scratch, "acc.md", "Implement app changes.\n");
        ok(
            env,
            &format!(
                "task new --title BuildApp --kind feature --acceptance-file {acc} --as director"
            ),
        );
        ok(env, "cast --task t1 --actor actor-a --as director");
        let sdir = store::studio_dir(&scratch.dir, "acme-shop");
        (repo, sdir, base_sha)
    }

    fn setup_checked_studio(scratch: &Scratch, env: &Env) -> (PathBuf, PathBuf, String) {
        setup_studio_with_cast(scratch, env, CAST_WITH_CHECKS)
    }

    fn setup_rework_studio(scratch: &Scratch, env: &Env) -> (PathBuf, PathBuf, String) {
        setup_studio_with_cast(scratch, env, super::SUPERVISED_CAST)
    }

    fn append_delivered(
        sdir: &Path,
        scratch: &Scratch,
        task: &str,
        delivery: u32,
        commits: &str,
        report_text: &str,
    ) -> u64 {
        let rep = fixture(scratch, &format!("{task}-d{delivery}.md"), report_text);
        let rel = format!("reports/{task}-d{delivery}.md");
        let ev = store::append(sdir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: backlot_model::NewEvent::new(
                    EventBy::role(format!("actor-{task}-c{delivery}")),
                    EventKind::TaskDelivered {
                        task: task.into(),
                        delivery,
                        actor: builder_actor(),
                        commits: commits.into(),
                        report: rel.clone(),
                        requirement_version: 1,
                        checks: Vec::new(),
                        usage: None,
                    },
                ),
                files: vec![PendingFile {
                    src: PathBuf::from(&rep),
                    dest: rel,
                    append: None,
                }],
            })
        })
        .unwrap();
        ev.seq
    }

    #[test]
    fn audit_brief_includes_factual_stage_evidence_and_excludes_director_conclusion() {
        let (sc, env) = scratch();
        let (repo, sdir, base_sha) = setup_checked_studio(&sc, &env);

        git(&repo, &["checkout", "-b", "work-d1"]);
        fs::write(repo.join("app.txt"), "base\nupdated line\n").unwrap();
        fs::write(repo.join("added.txt"), "new module\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "d1 changes"]);
        let d1_sha = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-"]);

        let deliv_seq = append_delivered(
            &sdir,
            &sc,
            "t1",
            1,
            &format!("{base_sha}..{d1_sha}"),
            "Builder claims everything passes 100%.\n",
        );

        for (name, exit_code, timed_out, expect_failed, dur) in [
            ("unit", Some(0), false, None, 42_u64),
            ("lint", Some(1), false, None, 19_u64),
            (
                "smoke",
                Some(0),
                false,
                Some("missing OK".to_string()),
                8_u64,
            ),
            ("slow", None, true, None, 5_000_u64),
        ] {
            crate::act::record(
                &sdir,
                EventKind::TaskChecked {
                    task: "t1".into(),
                    delivery: 1,
                    name: name.into(),
                    exit_code,
                    timed_out,
                    expect_failed,
                    output: crate::checks::log_rel(deliv_seq, name),
                    duration_ms: dur,
                },
            )
            .unwrap();
        }

        let upstream = serde_json::to_string(&vec![UpstreamChange {
            summary: "adjusted shared API signature".into(),
            reason: "downstream contract".into(),
            defect: Some("D7".into()),
        }])
        .unwrap();
        let up_file = fixture(&sc, "upstream.json", &upstream);
        ok(
            &env,
            &format!(
                "review --task t1 --delivery 1 --verdict accepted --conclusion DIRECTOR_PRIVATE_CONCLUSION_DO_NOT_ANCHOR:lint,smoke,slow --upstream-changes {up_file} --as director"
            ),
        );

        let changed = crate::supervisor_review::pass(&sdir, 40_000).unwrap();
        assert!(changed, "supervision audit should spawn");
        let st = store::load_state(&sdir).unwrap();
        let audit_acc = fs::read_to_string(sdir.join(&st.tasks["t2"].acceptance)).unwrap();

        let target_idx = audit_acc
            .find("## Target acceptance criteria")
            .expect("target acceptance section");
        let evidence_idx = audit_acc
            .find("## Stage-verified evidence (factual)")
            .expect("factual stage evidence section");
        let claims_idx = audit_acc
            .find("## Builder's own claims (verify, don't trust)")
            .expect("builder claims section");
        assert!(
            target_idx < evidence_idx && evidence_idx < claims_idx,
            "evidence must sit after acceptance and before builder claims:\n{audit_acc}"
        );

        for needle in [
            "unit",
            "cargo test -p unit",
            &format!("checks/{deliv_seq}-unit.log"),
            "lint",
            "cargo clippy",
            &format!("checks/{deliv_seq}-lint.log"),
            "smoke",
            "expect-failed",
            &format!("checks/{deliv_seq}-smoke.log"),
            "slow",
            "timeout",
            &format!("checks/{deliv_seq}-slow.log"),
            "app.txt",
            "added.txt",
            "adjusted shared API signature",
            "downstream contract",
            "D7",
        ] {
            assert!(
                audit_acc.contains(needle),
                "expected '{needle}' in audit brief:\n{audit_acc}"
            );
        }
        assert!(
            !audit_acc.contains("DIRECTOR_PRIVATE_CONCLUSION_DO_NOT_ANCHOR"),
            "director conclusion must not appear in audit brief:\n{audit_acc}"
        );
    }

    fn commit_on_branch(
        repo: &Path,
        branch: &str,
        reset_to: Option<&str>,
        files: &[(&str, &str)],
        msg: &str,
    ) -> (String, usize) {
        if let Some(base) = reset_to {
            git(repo, &["checkout", "-B", branch, base]);
        } else {
            git(repo, &["checkout", branch]);
        }
        for (rel, body) in files {
            let p = repo.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&p, body).unwrap();
            git(repo, &["add", rel]);
        }
        git(repo, &["commit", "-m", msg]);
        let sha = git(repo, &["rev-parse", "HEAD"]).trim().to_string();
        let tracked = git(repo, &["ls-files"])
            .lines()
            .filter(|l| !l.is_empty())
            .count();
        git(repo, &["checkout", "-"]);
        (sha, tracked)
    }

    fn write_finding_json(
        scratch: &Scratch,
        id: &str,
        summary: &str,
        cmd: &str,
        out: &str,
    ) -> String {
        let payload = serde_json::json!([{
            "id": id,
            "summary": summary,
            "severity": "high",
            "cause": "delivery_defect",
            "evidence": { "command": cmd, "output": out }
        }]);
        fixture(scratch, &format!("{id}.json"), &payload.to_string())
    }

    fn parse_finding(
        id: &str,
        summary: &str,
        cmd: &str,
        out: &str,
    ) -> backlot_model::event::Finding {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "summary": summary,
            "severity": "high",
            "cause": "delivery_defect",
            "evidence": { "command": cmd, "output": out }
        }))
        .unwrap()
    }

    fn rework_after_d1_audit_reject(
        scratch: &Scratch,
        env: &Env,
        repo: &Path,
        sdir: &Path,
        base_sha: &str,
        dir_conc: &str,
        sup_fid: &str,
    ) -> String {
        let (d1_sha, _) = commit_on_branch(
            repo,
            "work-d1",
            Some(base_sha),
            &[("app.txt", "v1\n"), ("added.txt", "a1\n")],
            "d1",
        );
        append_delivered(
            sdir,
            scratch,
            "t1",
            1,
            &format!("{base_sha}..{d1_sha}"),
            "CLAIMS_D1",
        );
        ok(
            env,
            &format!(
                "review --task t1 --delivery 1 --verdict accepted --conclusion {dir_conc} --as director"
            ),
        );
        super::tick(&scratch.dir, 10_000);
        let after_d1 = store::load_state(sdir).unwrap();
        assert!(after_d1.tasks.contains_key("t2"), "expected t2 audit task");
        let _w2 = shared_area(scratch, "t2");
        let f_json = write_finding_json(
            scratch,
            sup_fid,
            "supervision defect in d1",
            "cargo test",
            "expected non-zero exit",
        );
        let rep = fixture(scratch, &format!("rep_{sup_fid}.md"), "audit reject\n");
        ok(
            env,
            &format!(
                "verdict --task t2 --verdict changes-requested --report {rep} --findings {f_json} --as actor-t2-c1"
            ),
        );
        let cand = after_d1.tasks["t1"]
            .cast
            .as_ref()
            .expect("t1 cast")
            .candidate
            .clone();
        ok(env, &format!("cast --task t1 --actor {cand} --as director"));
        d1_sha
    }

    #[test]
    fn rework_delta_linear_history_d1_to_d2_and_placed_before_claims() {
        let (scratch, env) = scratch();
        let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
        let d1_sha = rework_after_d1_audit_reject(
            &scratch,
            &env,
            &repo,
            &sdir,
            &base_sha,
            "SECRET_DIR_CONCL_D1",
            "F_SUP",
        );

        let (d2_sha, _) = commit_on_branch(
            &repo,
            "work-d1",
            None,
            &[("app.txt", "v2\n"), ("extra.txt", "e2\n")],
            "d2",
        );
        append_delivered(
            &sdir,
            &scratch,
            "t1",
            2,
            &format!("{base_sha}..{d2_sha}"),
            "CLAIMS_D2_MARKER",
        );

        let state = store::load_state(&sdir).unwrap();
        let delta =
            crate::review_delta::format_rework_delta(&state, &sdir, &state.tasks["t1"], 2, true)
                .expect("rework delta for d2");
        assert!(delta.director_already_accepted);
        let expected_hdr = format!("## Rework delta (d1 -> d2): {d1_sha}..{d2_sha}");
        let expected_counts = "Changed files (2), untouched delivery files: 1";
        for needle in [
            expected_hdr.as_str(),
            "app.txt",
            "extra.txt",
            expected_counts,
            "### Open findings from d1",
            "F_SUP",
        ] {
            assert!(
                delta.markdown.contains(needle),
                "expected '{needle}' in rework delta:\n{}",
                delta.markdown
            );
        }
        assert!(
            !delta.markdown.contains("keep.txt"),
            "unrelated repo file must not appear in delta:\n{}",
            delta.markdown
        );
        assert!(!delta.markdown.contains("SECRET_DIR_CONCL_D1"));
        assert!(!delta.markdown.contains("Fast path:"));

        ok(
            &env,
            "review --task t1 --delivery 2 --verdict accepted --conclusion SECRET_DIR_CONCL_D2 --as director",
        );
        super::tick(&scratch.dir, 20_000);
        let after_d2 = store::load_state(&sdir).unwrap();
        let t3 = after_d2.tasks.get("t3").expect("expected t3 audit task");
        let audit_acc = fs::read_to_string(sdir.join(&t3.acceptance)).unwrap();

        let criteria = audit_acc
            .find("## Target acceptance criteria")
            .expect("criteria");
        let evidence = audit_acc
            .find("## Stage-verified evidence (factual)")
            .expect("evidence");
        let rework = audit_acc.find(&expected_hdr).expect("rework delta");
        let claims = audit_acc
            .find("## Builder's own claims (verify, don't trust)")
            .expect("claims");
        assert!(
            criteria < evidence && evidence < rework && rework < claims,
            "unexpected section order in audit brief:\n{audit_acc}"
        );
        assert!(audit_acc.contains("CLAIMS_D2_MARKER"));
        assert!(!audit_acc.contains("SECRET_DIR_CONCL_D1"));
        assert!(!audit_acc.contains("SECRET_DIR_CONCL_D2"));
        assert!(!audit_acc.contains("Fast path:"));
        assert!(!audit_acc.contains("keep.txt"));
    }

    #[test]
    fn rework_delta_director_already_accepted_fast_path_and_anti_anchoring() {
        // Case A: director accepted d1, supervision rejected d1.
        {
            let (scratch, env) = scratch();
            let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
            let d1_sha = rework_after_d1_audit_reject(
                &scratch,
                &env,
                &repo,
                &sdir,
                &base_sha,
                "SECRET_DIR_CONCL_ACC",
                "F_SUP_A",
            );
            let (d2_sha, _) =
                commit_on_branch(&repo, "work-d1", None, &[("app.txt", "v2\n")], "d2");
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                2,
                &format!("{d1_sha}..{d2_sha}"),
                "CLAIMS_D2_A",
            );
            let state = store::load_state(&sdir).unwrap();
            let notice_delta = crate::review_delta::format_rework_delta(
                &state,
                &sdir,
                &state.tasks["t1"],
                2,
                false,
            )
            .expect("notice delta");
            assert!(notice_delta.director_already_accepted);
            assert!(notice_delta.markdown.contains(
                "Fast path: director already accepted d1; only remaining findings require verification."
            ));
            assert!(notice_delta.markdown.contains("### Open findings from d1"));
            assert!(notice_delta.markdown.contains("F_SUP_A"));
            assert!(!notice_delta.markdown.contains("SECRET_DIR_CONCL_ACC"));

            let audit_delta = crate::review_delta::format_rework_delta(
                &state,
                &sdir,
                &state.tasks["t1"],
                2,
                true,
            )
            .expect("audit delta");
            assert!(audit_delta.director_already_accepted);
            assert!(!audit_delta.markdown.contains("Fast path:"));
            assert!(!audit_delta.markdown.contains("director already accepted"));
            assert!(!audit_delta.markdown.contains("SECRET_DIR_CONCL_ACC"));
            assert!(audit_delta.markdown.contains("F_SUP_A"));
        }

        // Case B: director rejected d1 -> director_already_accepted is false, no fast path.
        {
            let (scratch, env) = scratch();
            let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
            let (d1_sha, _) = commit_on_branch(
                &repo,
                "work-d1",
                Some(&base_sha),
                &[("app.txt", "v1\n")],
                "d1",
            );
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                1,
                &format!("{base_sha}..{d1_sha}"),
                "CLAIMS_D1_B",
            );
            let f_dir_json = write_finding_json(
                &scratch,
                "F_DIR_B",
                "director found regression",
                "cargo test",
                "failed case B",
            );
            ok(
                &env,
                &format!(
                    "review --task t1 --delivery 1 --verdict changes-requested --conclusion SECRET_DIR_CONCL_REJ --findings {f_dir_json} --as director"
                ),
            );
            let st1 = store::load_state(&sdir).unwrap();
            let cand = st1.tasks["t1"].cast.as_ref().unwrap().candidate.clone();
            ok(
                &env,
                &format!("cast --task t1 --actor {cand} --as director"),
            );
            let (d2_sha, _) =
                commit_on_branch(&repo, "work-d1", None, &[("app.txt", "v2\n")], "d2");
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                2,
                &format!("{d1_sha}..{d2_sha}"),
                "CLAIMS_D2_B",
            );
            let state = store::load_state(&sdir).unwrap();
            let notice_delta = crate::review_delta::format_rework_delta(
                &state,
                &sdir,
                &state.tasks["t1"],
                2,
                false,
            )
            .expect("notice delta B");
            assert!(!notice_delta.director_already_accepted);
            assert!(!notice_delta.markdown.contains("Fast path:"));
            assert!(!notice_delta.markdown.contains("director already accepted"));
            assert!(!notice_delta.markdown.contains("SECRET_DIR_CONCL_REJ"));
            assert!(notice_delta.markdown.contains("F_DIR_B"));
        }
    }

    #[test]
    fn open_findings_extracts_director_and_supervision_findings_without_conclusion_prose() {
        // Case A: end-to-end director changes-requested on d1 -> d2 accepted -> t2 audit brief.
        {
            let (scratch, env) = scratch();
            let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
            let (d1_sha, _) = commit_on_branch(
                &repo,
                "work-d1",
                Some(&base_sha),
                &[("app.txt", "v1\n")],
                "d1",
            );
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                1,
                &format!("{base_sha}..{d1_sha}"),
                "CLAIMS_D1",
            );
            let f_dir_json = write_finding_json(
                &scratch,
                "F_DIR",
                "missing null check",
                "cargo test",
                "panic on None",
            );
            ok(
                &env,
                &format!(
                    "review --task t1 --delivery 1 --verdict changes-requested --conclusion SECRET_DIR_PROSE_D1 --findings {f_dir_json} --as director"
                ),
            );
            let st1 = store::load_state(&sdir).unwrap();
            let cand = st1.tasks["t1"].cast.as_ref().unwrap().candidate.clone();
            ok(
                &env,
                &format!("cast --task t1 --actor {cand} --as director"),
            );
            let (d2_sha, _) =
                commit_on_branch(&repo, "work-d1", None, &[("app.txt", "v2\n")], "d2");
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                2,
                &format!("{d1_sha}..{d2_sha}"),
                "CLAIMS_D2",
            );
            ok(
                &env,
                "review --task t1 --delivery 2 --verdict accepted --conclusion SECRET_DIR_PROSE_D2 --as director",
            );
            super::tick(&scratch.dir, 10_000);
            let after = store::load_state(&sdir).unwrap();
            let t2 = after.tasks.get("t2").expect("t2 audit");
            let audit_acc = fs::read_to_string(sdir.join(&t2.acceptance)).unwrap();
            assert!(
                audit_acc.contains("### Open findings from d1\n- (none)"),
                "expected empty audit findings section in:\n{audit_acc}"
            );
            for forbidden in [
                "F_DIR",
                "missing null check",
                "cargo test",
                "SECRET_DIR_PROSE_D1",
                "SECRET_DIR_PROSE_D2",
            ] {
                assert!(
                    !audit_acc.contains(forbidden),
                    "audit brief leaked '{forbidden}':\n{audit_acc}"
                );
            }

            let audit_delta = crate::review_delta::format_rework_delta(
                &after,
                &sdir,
                &after.tasks["t1"],
                2,
                true,
            )
            .expect("audit delta");
            assert!(
                audit_delta
                    .markdown
                    .contains("### Open findings from d1\n- (none)"),
                "expected empty audit findings section in:\n{}",
                audit_delta.markdown
            );
            for forbidden in [
                "F_DIR",
                "missing null check",
                "cargo test",
                "SECRET_DIR_PROSE_D1",
                "SECRET_DIR_PROSE_D2",
            ] {
                assert!(
                    !audit_delta.markdown.contains(forbidden),
                    "audit delta leaked '{forbidden}':\n{}",
                    audit_delta.markdown
                );
            }

            let notice_delta = crate::review_delta::format_rework_delta(
                &after,
                &sdir,
                &after.tasks["t1"],
                2,
                false,
            )
            .expect("notice delta");
            for needle in [
                "### Open findings from d1",
                "F_DIR",
                "missing null check",
                "cargo test",
            ] {
                assert!(
                    notice_delta.markdown.contains(needle),
                    "missing '{needle}' in notice delta:\n{}",
                    notice_delta.markdown
                );
            }
            assert!(!notice_delta.markdown.contains("SECRET_DIR_PROSE_D1"));
            assert!(!notice_delta.markdown.contains("SECRET_DIR_PROSE_D2"));
        }

        // Case B: both director ChangesRequested and supervision ChangesRequested on d1.
        {
            let (scratch, env) = scratch();
            let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
            let d1_sha = rework_after_d1_audit_reject(
                &scratch,
                &env,
                &repo,
                &sdir,
                &base_sha,
                "SECRET_ACC_D1",
                "F_SUP",
            );
            let (d2_sha, _) =
                commit_on_branch(&repo, "work-d1", None, &[("app.txt", "v2\n")], "d2");
            append_delivered(
                &sdir,
                &scratch,
                "t1",
                2,
                &format!("{d1_sha}..{d2_sha}"),
                "CLAIMS_D2",
            );
            let mut state = store::load_state(&sdir).unwrap();
            let t1 = state.tasks.get_mut("t1").unwrap();
            t1.reviews.push(backlot_model::state::ReviewRecord {
                delivery: 1,
                reviewer: "director".into(),
                verdict: backlot_model::event::Verdict::ChangesRequested,
                conclusion: "SECRET_MIXED_CONCL".into(),
                findings: vec![parse_finding(
                    "F_DIR",
                    "dir found edge bug",
                    "cargo clippy",
                    "warning output",
                )],
                upstream_changes: vec![],
                follow_ups: vec![],
                supervised: false,
                seq: 999,
                ts_ms: 99_999,
            });
            let audit_delta = crate::review_delta::format_rework_delta(
                &state,
                &sdir,
                &state.tasks["t1"],
                2,
                true,
            )
            .expect("audit combined delta");
            for needle in [
                "### Open findings from d1",
                "F_SUP",
                "supervision defect in d1",
                "cargo test",
            ] {
                assert!(
                    audit_delta.markdown.contains(needle),
                    "expected '{needle}' in audit delta:\n{}",
                    audit_delta.markdown
                );
            }
            for forbidden in [
                "F_DIR",
                "dir found edge bug",
                "cargo clippy",
                "SECRET_MIXED_CONCL",
                "SECRET_ACC_D1",
            ] {
                assert!(
                    !audit_delta.markdown.contains(forbidden),
                    "audit delta leaked '{forbidden}':\n{}",
                    audit_delta.markdown
                );
            }

            let notice_delta = crate::review_delta::format_rework_delta(
                &state,
                &sdir,
                &state.tasks["t1"],
                2,
                false,
            )
            .expect("notice combined delta");
            for needle in [
                "### Open findings from d1",
                "F_DIR",
                "dir found edge bug",
                "cargo clippy",
                "F_SUP",
                "supervision defect in d1",
                "cargo test",
            ] {
                assert!(
                    notice_delta.markdown.contains(needle),
                    "expected '{needle}' in notice delta:\n{}",
                    notice_delta.markdown
                );
            }
            assert!(!notice_delta.markdown.contains("SECRET_MIXED_CONCL"));
            assert!(!notice_delta.markdown.contains("SECRET_ACC_D1"));
        }
    }

    #[test]
    fn rework_delta_rewritten_history_triggers_range_diff_warning() {
        let (scratch, env) = scratch();
        let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
        let d1_sha = rework_after_d1_audit_reject(
            &scratch,
            &env,
            &repo,
            &sdir,
            &base_sha,
            "DIR_CONCL",
            "F_REWRITE",
        );
        // Pin d1_sha with a tag so history rewrite leaves d1_sha in the local object store.
        git(&repo, &["tag", "d1-old", &d1_sha]);

        let (d2_sha, _) = commit_on_branch(
            &repo,
            "work-d1",
            Some(&base_sha),
            &[("app.txt", "v2-rewritten\n"), ("rewritten.txt", "r2\n")],
            "d2 rewritten",
        );
        append_delivered(
            &sdir,
            &scratch,
            "t1",
            2,
            &format!("{base_sha}..{d2_sha}"),
            "CLAIMS_D2_REWRITE",
        );

        let state = store::load_state(&sdir).unwrap();
        let delta =
            crate::review_delta::format_rework_delta(&state, &sdir, &state.tasks["t1"], 2, true)
                .expect("rewritten delta");
        for needle in [
            format!("## Rework delta (d1 -> d2): {d1_sha}..{d2_sha}"),
            "History rewritten since d1: full commit range review required.".into(),
            "### Range diff".into(),
            "### Open findings from d1".into(),
            "F_REWRITE".into(),
        ] {
            assert!(
                delta.markdown.contains(&needle),
                "expected '{needle}' in:\n{}",
                delta.markdown
            );
        }
        assert!(!delta.markdown.contains("Changed files ("));
    }

    #[test]
    fn delta_and_evidence_fallback_gracefully_on_missing_objects_no_git_and_remote_machine() {
        let (scratch, env) = scratch();
        let (repo, sdir, base_sha) = setup_rework_studio(&scratch, &env);
        let d1_sha = rework_after_d1_audit_reject(
            &scratch,
            &env,
            &repo,
            &sdir,
            &base_sha,
            "DIR_CONCL",
            "F_FALLBACK",
        );
        append_delivered(
            &sdir,
            &scratch,
            "t1",
            2,
            "00000000deadbeef..00000000cafebabe",
            "CLAIMS_D2_MISSING",
        );
        ok(
            &env,
            "review --task t1 --delivery 2 --verdict accepted --conclusion DIR_CONCL_D2 --as director",
        );

        let mut state = store::load_state(&sdir).unwrap();
        let t1 = state.tasks["t1"].clone();
        let pending = t1.pending_supervision.clone().expect("pending_supervision");

        // 1) Missing local commit objects for d2.
        let d_missing = crate::review_delta::format_rework_delta(&state, &sdir, &t1, 2, true)
            .expect("missing objects delta");
        assert!(
            d_missing.markdown.contains(&format!(
                "## Rework delta (d1 -> d2): {d1_sha}..00000000cafebabe"
            )),
            "{}",
            d_missing.markdown
        );
        assert!(
            d_missing.markdown.to_lowercase().contains("unavailable"),
            "{}",
            d_missing.markdown
        );
        assert!(d_missing.markdown.contains("### Open findings from d1"));
        assert!(d_missing.markdown.contains("F_FALLBACK"));

        let ev_missing = crate::review_delta::format_stage_evidence(&sdir, &state, &t1, &pending);
        assert!(ev_missing.contains("### Delivery diff stat"));
        assert!(
            ev_missing.contains("(commit objects unavailable locally)"),
            "{ev_missing}"
        );

        // 2) no_git studio.
        state.studio.as_mut().unwrap().no_git = true;
        let d_nogit = crate::review_delta::format_rework_delta(&state, &sdir, &t1, 2, true)
            .expect("no_git delta");
        assert!(
            d_nogit.markdown.to_lowercase().contains("skipped"),
            "{}",
            d_nogit.markdown
        );
        assert!(d_nogit.markdown.contains("### Open findings from d1"));
        assert!(d_nogit.markdown.contains("F_FALLBACK"));
        let ev_nogit = crate::review_delta::format_stage_evidence(&sdir, &state, &t1, &pending);
        assert!(
            ev_nogit.contains("(git diff skipped: non-local or no-git studio)"),
            "{ev_nogit}"
        );

        // 3) Remote machine studio.
        state.studio.as_mut().unwrap().no_git = false;
        state.studio.as_mut().unwrap().machine = Some("host-a".into());
        let d_remote = crate::review_delta::format_rework_delta(&state, &sdir, &t1, 2, true)
            .expect("remote delta");
        assert!(
            d_remote.markdown.to_lowercase().contains("skipped"),
            "{}",
            d_remote.markdown
        );
        assert!(d_remote.markdown.contains("### Open findings from d1"));
        assert!(d_remote.markdown.contains("F_FALLBACK"));
        let ev_remote = crate::review_delta::format_stage_evidence(&sdir, &state, &t1, &pending);
        assert!(
            ev_remote.contains("(git diff skipped: non-local or no-git studio)"),
            "{ev_remote}"
        );
    }

    #[test]
    fn rework_delta_multimember_new_repo_and_worktree_resolution() {
        let (scratch, env) = scratch();
        let (_repo, sdir, _base_sha) = setup_rework_studio(&scratch, &env);

        let ws = scratch.dir.join("ws");
        let repo_a = ws.join("repo-a");
        let repo_b = ws.join("repo-b");
        for (r, keep) in [(&repo_a, "a_keep.txt"), (&repo_b, "b_keep.txt")] {
            fs::create_dir_all(r).unwrap();
            git(r, &["init", "-b", "main"]);
            fs::write(r.join(keep), "keep\n").unwrap();
            git(r, &["add", "."]);
            git(r, &["commit", "-m", "init"]);
        }
        let a0 = git(&repo_a, &["rev-parse", "HEAD"]).trim().to_string();
        let b0 = git(&repo_b, &["rev-parse", "HEAD"]).trim().to_string();

        let (a1, _) = commit_on_branch(
            &repo_a,
            "work-a",
            Some(&a0),
            &[("a_d1.txt", "d1\n")],
            "a-d1",
        );
        append_delivered(
            &sdir,
            &scratch,
            "t1",
            1,
            &format!("repo-a:{a0}..{a1}"),
            "CLAIMS_D1_MULTI",
        );
        ok(
            &env,
            "review --task t1 --delivery 1 --verdict accepted --conclusion DIR_MULTI_D1 --as director",
        );
        super::tick(&scratch.dir, 10_000);
        let after_d1 = store::load_state(&sdir).unwrap();
        let _w2 = shared_area(&scratch, "t2");
        let f_json = write_finding_json(
            &scratch,
            "F_MULTI",
            "missing member b",
            "cargo test",
            "expected failure",
        );
        let rep = fixture(&scratch, "rep_multi.md", "audit reject multi\n");
        ok(
            &env,
            &format!(
                "verdict --task t2 --verdict changes-requested --report {rep} --findings {f_json} --as actor-t2-c1"
            ),
        );
        let cand = after_d1.tasks["t1"]
            .cast
            .as_ref()
            .unwrap()
            .candidate
            .clone();
        ok(
            &env,
            &format!("cast --task t1 --actor {cand} --as director"),
        );

        let (a2, _) = commit_on_branch(&repo_a, "work-a", None, &[("a_d2.txt", "d2\n")], "a-d2");
        let wt_b = sdir.join("work/t1/repo-b");
        fs::create_dir_all(wt_b.parent().unwrap()).unwrap();
        git(
            &ws,
            &["clone", repo_b.to_str().unwrap(), wt_b.to_str().unwrap()],
        );
        fs::write(wt_b.join("b_new.txt"), "new in d2\n").unwrap();
        git(&wt_b, &["add", "b_new.txt"]);
        git(&wt_b, &["commit", "-m", "b-d2"]);
        let b1 = git(&wt_b, &["rev-parse", "HEAD"]).trim().to_string();
        assert_ne!(
            crate::gitcmd::real_git_with_timeout(
                &["cat-file", "-e", &format!("{b1}^{{commit}}")],
                &repo_b.to_string_lossy(),
                std::time::Duration::from_secs(5),
            )
            .code,
            0,
            "members[1] must lack b1 so repo_dir falls back to work/t1/repo-b"
        );

        append_delivered(
            &sdir,
            &scratch,
            "t1",
            2,
            &format!("repo-a:{a0}..{a2}, repo-b:{b0}..{b1}"),
            "CLAIMS_D2_MULTI",
        );
        ok(
            &env,
            "review --task t1 --delivery 2 --verdict accepted --conclusion DIR_MULTI_D2 --as director",
        );

        let mut state = store::load_state(&sdir).unwrap();
        state.studio.as_mut().unwrap().members = vec![
            repo_a.to_string_lossy().into_owned(),
            repo_b.to_string_lossy().into_owned(),
        ];
        let t1 = &state.tasks["t1"];
        let delta = crate::review_delta::format_rework_delta(&state, &sdir, t1, 2, true)
            .expect("multi-member rework delta");
        for needle in [
            "## Rework delta (d1 -> d2)\n",
            &format!("### repo-a: `{a1}..{a2}`"),
            "a_d2.txt",
            "Changed files (1), untouched delivery files: 1",
            &format!("### repo-b (new in d2): `{b0}..{b1}`"),
            "b_new.txt",
            "Changed files (1), untouched delivery files: 0",
            "### Open findings from d1",
            "F_MULTI",
        ] {
            assert!(
                delta.markdown.contains(needle),
                "expected '{needle}' in multi-member delta:\n{}",
                delta.markdown
            );
        }
        assert!(!delta.markdown.contains("a_keep.txt"));
        assert!(!delta.markdown.contains("b_keep.txt"));

        let pending = t1
            .pending_supervision
            .as_ref()
            .expect("pending_supervision");
        let ev = crate::review_delta::format_stage_evidence(&sdir, &state, t1, pending);
        for needle in [
            &format!("[repo-a] `{a0}..{a2}`:"),
            &format!("[repo-b] `{b0}..{b1}`:"),
            "a_d1.txt",
            "a_d2.txt",
            "b_new.txt",
        ] {
            assert!(
                ev.contains(needle),
                "expected '{needle}' in multi-member stage evidence:\n{ev}"
            );
        }
        assert!(!ev.contains("commit objects unavailable locally"), "{ev}");
    }
}

/// S7-4b: the audit brief inlines only the first 20 report lines plus a
/// pointer, never the director's conclusion or the full narrative.
#[test]
fn audit_brief_caps_the_builder_report_and_keeps_director_prose_out() {
    use backlot_model::event::Verdict;
    use backlot_model::state::{PendingSupervision, replay};
    use backlot_model::testkit::{cast, delivered, ev, reviewed, studio_kind, task_created};

    let dir = crate::test_support::TestDir::new("backlot-audit-cap");
    fs::create_dir_all(dir.join("plan")).unwrap();
    fs::create_dir_all(dir.join("reports")).unwrap();
    fs::write(dir.join("plan/acceptance.md"), "# acceptance\n").unwrap();
    let body: String = (1..=30).map(|i| format!("report line {i}\n")).collect();
    assert!(body.len() < 1_500, "fixture hits the line cap");
    fs::write(dir.join("reports/t1-d1.md"), &body).unwrap();
    let events = vec![
        ev(1, "user", studio_kind()),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first cut".into(),
            },
        ),
        ev(3, "director", task_created("t1", "feature", 1)),
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
        ev(6, "director", reviewed("t1", 1, Verdict::Accepted, vec![])),
    ];
    let state = replay(&events);
    let target = &state.tasks["t1"];
    let pending = PendingSupervision {
        delivery: 1,
        delivery_seq: 5,
        review_seq: 6,
        verdict: Verdict::Accepted,
        conclusion: "the director trusts this".into(),
        upstream_changes: Vec::new(),
        audit_task: None,
        audit_failures: 0,
    };
    let brief = crate::supervisor_review::format_audit_acceptance(
        dir.path(),
        &state,
        target,
        &pending,
        "t2",
    );
    assert!(
        brief.contains("... [truncated; full report: reports/t1-d1.md]"),
        "{brief}"
    );
    assert!(brief.contains("report line 1\n"), "{brief}");
    assert!(brief.contains("report line 20\n"), "{brief}");
    assert!(!brief.contains("report line 21\n"), "{brief}");
    assert!(!brief.contains("report line 30"), "{brief}");
    assert!(
        !brief.contains("the director trusts this"),
        "director conclusion leaked: {brief}"
    );
}

/// M-16 regression: when task IDs have gaps (e.g. `t1` and `t3`, skipping `t2`),
/// `start_audit` allocates the next unused `t<n>` (`t4`, `t5`, ...) without
/// colliding on `TaskExists`, and each audit's acceptance brief header matches
/// its actual allocated audit task ID even when multiple audits spawn in one pass.
#[test]
fn start_audit_avoids_task_id_collision_and_matches_brief_header() {
    use backlot_model::event::{SupervisorConfig, Verdict};
    use backlot_model::state::TaskStatus;
    use backlot_model::supervise::ReviewMode;
    use backlot_model::testkit::{actor, cast, delivered, studio_kind, task_created};

    let (sc, env) = scratch();
    let sdir = store::studio_dir(&sc.dir, "acme-shop");
    fs::create_dir_all(&sdir).unwrap();

    let mut created = studio_kind();
    if let EventKind::StudioCreated { roles, .. } = &mut created {
        roles.supervisor = Some(SupervisorConfig {
            actor: actor("sup"),
            consult_cap: 2,
            review: ReviewMode::All,
        });
    }
    let add = |role: &str, kind: EventKind| {
        store::append(&sdir, move |_, _| {
            Ok::<_, std::convert::Infallible>(store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    };
    add("user", created);
    add(
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "v1".into(),
        },
    );
    // Deliberately create `t1` and `t3` (gap at `t2`), so `tasks.len() + 1 == 3`
    // would collide with existing `t3` without a collision loop.
    for id in ["t1", "t3"] {
        add("director", task_created(id, "feature", 1));
        add("director", cast(id, "actor-a", "a"));
        add(
            &format!("actor-{id}-c1"),
            delivered(id, 1, "a", 1),
        );
        ok(
            &env,
            &format!("review --task {id} --delivery 1 --verdict accepted --conclusion ok --as director"),
        );
    }

    assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());
    let st = store::load_state(&sdir).unwrap();
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);
    assert_eq!(st.tasks["t3"].status, TaskStatus::PendingSupervision);
    let a1 = st.tasks["t1"]
        .pending_supervision
        .as_ref()
        .and_then(|p| p.audit_task.as_deref())
        .expect("t1 audit spawned");
    let a3 = st.tasks["t3"]
        .pending_supervision
        .as_ref()
        .and_then(|p| p.audit_task.as_deref())
        .expect("t3 audit spawned");
    assert_ne!(a1, a3);
    assert_ne!(a1, "t3");
    assert_ne!(a3, "t3");
    assert!(matches!(a1, "t4" | "t5"), "got {a1}");
    assert!(matches!(a3, "t4" | "t5"), "got {a3}");
    for audit_id in [a1, a3] {
        let brief = fs::read_to_string(sdir.join(&st.tasks[audit_id].acceptance)).unwrap();
        assert!(
            brief.starts_with(&format!("# Supervision audit {audit_id}:")),
            "brief header must match allocated id {audit_id}: {brief}"
        );
    }
    let _ = Verdict::Accepted;
}
