//! Stage-initiated supervisor trouble consult tests: rework, stuck
//! attentions, bounds, answer routing, closure, `msg show`, and studios
//! without `[supervisor]`.

use std::fs;
use std::path::Path;

use backlot_model::event::{
    Cause, EventKind, LOOPING, NO_PROGRESS, STALLED, SupervisorConfig, TaskStateChange, Verdict,
};
use backlot_model::state::{RoleLifecycle, StudioState, TaskStatus};
use backlot_model::testkit::{
    actor, base_events, cast, delivered, finding, reviewed, studio_kind, task_created, task_state,
};
use backlot_model::wanted::owed_consults;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, ok, scratch, usage};
use crate::daemon::Stage;
use crate::render;
use crate::store::{self, Pending};
use crate::trouble;

const STUDIO: &str = "acme-shop";

async fn serve_noop(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let _hello = reader.read_line().await.unwrap().unwrap();
    let hi = json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0", "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": ["terminal.list", "terminal.send"], "features": [],
        }
    });
    write.write_all(format!("{hi}\n").as_bytes()).await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let req: Value = serde_json::from_slice(&frame.payload).unwrap();
        let body = json!({ "jsonrpc": "2.0", "id": req["id"], "result": {} });
        write
            .write_all(&Frame::data(0, serde_json::to_vec(&body).unwrap()).encode())
            .await
            .unwrap();
    }
}

async fn make_stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(serve_noop(core_side));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    Stage::for_test(client)
}

fn append_ev(dir: &Path, role: &str, kind: EventKind) -> u64 {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn studio_with_sup_kind(consult_cap: u32, rework_cap: u32) -> EventKind {
    let mut kind = studio_kind();
    let EventKind::StudioCreated {
        roles,
        rework_cap: cap,
        ..
    } = &mut kind
    else {
        unreachable!()
    };
    *cap = rework_cap;
    roles.supervisor = Some(SupervisorConfig {
        actor: actor("sup"),
        consult_cap,
    });
    kind
}

fn seed_sup_studio(dir: &Path, consult_cap: u32, rework_cap: u32) {
    fs::create_dir_all(dir.join("req")).unwrap();
    fs::create_dir_all(dir.join("plan")).unwrap();
    fs::create_dir_all(dir.join("reports")).unwrap();
    fs::create_dir_all(dir.join("attention")).unwrap();
    fs::write(dir.join("req/v1.md"), "spec\n").unwrap();
    fs::write(dir.join("plan/acceptance.md"), "- pass checks\n").unwrap();
    fs::write(dir.join("reports/t1-d1.md"), "delivery report\n").unwrap();

    append_ev(dir, "user", studio_with_sup_kind(consult_cap, rework_cap));
    append_ev(
        dir,
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "v1".into(),
        },
    );
    append_ev(dir, "director", task_created("t1", "feature", 1));
    append_ev(dir, "director", cast("t1", "actor-a", "a"));
}

fn attention_ev(role: &str, reason: &str, detail: &str) -> EventKind {
    EventKind::AttentionRaised {
        role: role.into(),
        reason: reason.into(),
        detail: detail.into(),
        needs_user: false,
        account: None,
        reset_at_ms: None,
    }
}

fn role_env(scratch: &Scratch, role: &str, task: Option<&str>) -> Env {
    let mut vars = std::collections::BTreeMap::new();
    vars.insert(
        "BACKLOT_STATE_DIR".into(),
        scratch.dir.to_string_lossy().into_owned(),
    );
    vars.insert("BACKLOT_STUDIO".into(), STUDIO.into());
    vars.insert("BACKLOT_ROLE".into(), role.into());
    if let Some(t) = task {
        vars.insert("BACKLOT_TASK".into(), t.into());
    }
    Env { vars }
}

fn fake_cast_toml() -> String {
    let mut s = format!("design_gate = \"off\"\n{CAST_TOML}");
    for tag in ["p", "d", "w", "a", "b"] {
        s = s.replace(&format!("runner-{tag}"), "fake");
    }
    s
}

fn cast_toml_sup(cap: u32) -> String {
    fake_cast_toml().replacen(
        "[[candidates]]",
        &format!(
            "[supervisor]\nrunner = \"fake\"\nmodel = \"model-s\"\neffort = \"high\"\npermission_profile = \"readonly\"\nconsult_cap = {cap}\n\n[[candidates]]"
        ),
        1,
    )
}

fn studio_dir(sc: &Scratch) -> std::path::PathBuf {
    sc.dir.join("studios").join(STUDIO)
}

async fn run_deliver(stage: &Stage, dir: &Path, now_ms: u64) -> StudioState {
    let before = store::load_state(dir).unwrap();
    stage
        .deliver(STUDIO, dir, &before, &[], now_ms)
        .await
        .unwrap();
    store::load_state(dir).unwrap()
}

fn run_deliver_sync(dir: &Path, now_ms: u64) -> StudioState {
    crate::link::runtime().unwrap().block_on(async {
        let stage = make_stage().await;
        run_deliver(&stage, dir, now_ms).await
    })
}

#[tokio::test]
async fn rework_queues_one_consult_with_context_and_director_copy_and_skips_at_cap() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 1);

    append_ev(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));
    let rev_seq = append_ev(
        &dir,
        "director",
        reviewed(
            "t1",
            1,
            Verdict::ChangesRequested,
            vec![finding("f1", Cause::DeliveryDefect)],
        ),
    );
    fs::write(
        dir.join(format!("reports/{rev_seq}-findings-review.json")),
        "[{\"id\":\"f1\"}]\n",
    )
    .unwrap();

    let stage = make_stage().await;
    let state = run_deliver(&stage, &dir, 10_000).await;

    let consults: Vec<_> = state
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("consult"))
        .collect();
    assert_eq!(consults.len(), 1, "{consults:?}");
    let c = consults[0];
    assert_eq!(c.from, "stage");
    assert_eq!(c.to, "supervisor");
    assert_eq!(c.for_role.as_deref(), Some("actor-t1-c1"));
    assert_eq!(c.source_seq, Some(rev_seq));

    let body = fs::read_to_string(dir.join(c.file.as_deref().unwrap())).unwrap();
    for want in [
        "t1",
        "title t1",
        "plan/acceptance.md",
        "a..b",
        "conclusion on t1 d1",
        "f1",
        &format!("{rev_seq}-findings-review.json"),
        "concrete next step",
        "backlot tell actor-t1-c1 --answer",
    ] {
        assert!(body.contains(want), "body misses `{want}`:\n{body}");
    }

    // Director receives `consult-copy` in the same deliver pass.
    assert!(
        state
            .messages
            .iter()
            .any(|m| m.to == "director" && m.source_seq == Some(c.seq)),
        "expected consult-copy to director: {:?}",
        state.messages
    );

    // Repeating deliver does not duplicate for the same rework round.
    let again = run_deliver(&stage, &dir, 11_000).await;
    assert_eq!(
        again
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("consult"))
            .count(),
        1
    );

    // Next delivery crosses `rework_cap = 1` (`AtCap`): no rework consult queued.
    append_ev(
        &dir,
        "supervisor",
        EventKind::MessageQueued {
            to: "actor-t1-c1".into(),
            file: Some("messages/ans.md".into()),
            purpose: Some("consult-answer".into()),
            source_seq: Some(c.seq),
            about: None,
            for_role: None,
        },
    );
    append_ev(&dir, "actor-t1-c1", delivered("t1", 2, "a", 1));
    append_ev(
        &dir,
        "director",
        reviewed("t1", 2, Verdict::ChangesRequested, vec![]),
    );
    let after_cap = run_deliver(&stage, &dir, 12_000).await;
    assert_eq!(after_cap.tasks["t1"].status, TaskStatus::AtCap);
    assert_eq!(
        after_cap
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("consult"))
            .count(),
        1
    );
}

#[tokio::test]
async fn stuck_attentions_trigger_for_actors_and_director_only() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 2);
    append_ev(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));

    // Ignored roles & ignored attention reasons.
    append_ev(&dir, "stage", attention_ev("producer", STALLED, "idle"));
    append_ev(&dir, "stage", attention_ev("writer", LOOPING, "loops"));
    append_ev(
        &dir,
        "stage",
        attention_ev("supervisor", NO_PROGRESS, "idle"),
    );
    append_ev(
        &dir,
        "stage",
        attention_ev("actor-t1-c1", "permission prompt", "Bash: ls"),
    );

    let stage = make_stage().await;
    let ignored_state = run_deliver(&stage, &dir, 10_000).await;
    assert!(owed_consults(&ignored_state).is_empty());

    // Actor `stalled`, `looping`, and `no progress` plus `director` stuck.
    let mut seqs = Vec::new();
    for (tid, reason) in [("t1", STALLED), ("t2", LOOPING), ("t3", NO_PROGRESS)] {
        if tid != "t1" {
            append_ev(&dir, "director", task_created(tid, "feature", 1));
            append_ev(&dir, "director", cast(tid, "actor-a", "a"));
        }
        let aseq = append_ev(
            &dir,
            "stage",
            attention_ev(
                &format!("actor-{tid}-c1"),
                reason,
                &format!("stuck: {reason}"),
            ),
        );
        seqs.push((format!("actor-{tid}-c1"), reason, aseq));
    }
    let dir_seq = append_ev(
        &dir,
        "stage",
        attention_ev("director", LOOPING, "repeating verdict command"),
    );
    seqs.push(("director".into(), LOOPING, dir_seq));

    let state = run_deliver(&stage, &dir, 12_000).await;
    let consults: Vec<_> = state
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("consult"))
        .collect();
    assert_eq!(consults.len(), 4, "{consults:?}");

    for (role, reason, aseq) in &seqs {
        let c = consults
            .iter()
            .find(|m| m.source_seq == Some(*aseq))
            .unwrap_or_else(|| panic!("missing consult for {role} ({reason}) #{aseq}"));
        assert_eq!(c.from, "stage");
        assert_eq!(c.for_role.as_deref(), Some(role.as_str()));
        let body = fs::read_to_string(dir.join(c.file.as_deref().unwrap())).unwrap();
        assert!(body.contains(reason), "{body}");
        assert!(body.contains(&format!("attention/{aseq}.txt")), "{body}");
        assert!(body.contains("concrete next step"), "{body}");
        if role == "actor-t1-c1" {
            assert!(body.contains("a..b"), "{body}");
            assert!(body.contains("plan/acceptance.md"), "{body}");
        }
        if role == "director" {
            assert!(
                !state.messages.iter().any(|m| m.to == "director"
                    && m.source_seq == Some(c.seq)
                    && m.purpose.is_none()),
                "director consult should not copy director"
            );
        } else {
            assert!(
                state
                    .messages
                    .iter()
                    .any(|m| m.to == "director" && m.source_seq == Some(c.seq)),
                "actor stuck consult should copy director"
            );
        }
    }
}

fn seed_cli_studio(sc: &Scratch, user_env: &Env, cast_toml: &str, two_tasks: bool) {
    let cast_file = fixture(sc, "cast.toml", cast_toml);
    let req_file = fixture(sc, "req.md", "# spec\n");
    let acc_file = fixture(sc, "acc.md", "- check\n");
    ok(
        user_env,
        &format!("studio new --title {STUDIO} --repo /home/user/acme-shop --cast {cast_file}"),
    );
    let prod_env = role_env(sc, "producer", None);
    let dir_env = role_env(sc, "director", None);
    ok(
        &prod_env,
        &format!("req revise --file {req_file} --summary s"),
    );
    ok(
        &dir_env,
        &format!("task new --title build --kind feature --acceptance-file {acc_file}"),
    );
    ok(&dir_env, "cast --task t1 --actor actor-a");
    if two_tasks {
        ok(
            &dir_env,
            &format!("task new --title api --kind feature --acceptance-file {acc_file}"),
        );
        ok(&dir_env, "cast --task t2 --actor actor-b");
    }
}

#[test]
fn bounds_gate_open_consults_and_never_touch_actor_cap() {
    let (sc, user_env) = scratch();
    seed_cli_studio(&sc, &user_env, &cast_toml_sup(2), true);
    let dir = studio_dir(&sc);
    let ans_file = fixture(&sc, "ans.md", "run cargo test\n");
    let q_file = fixture(&sc, "q.md", "which API?\n");
    let sup_env = role_env(&sc, "supervisor", None);
    let actor_env = role_env(&sc, "actor-t1-c1", Some("t1"));

    // 1. Open stage consult for t1 blocks new consult for t1, not t2;
    //    open stage consult for director blocks second attention for director.
    let s1 = append_ev(
        &dir,
        "stage",
        attention_ev("actor-t1-c1", STALLED, "wait 1"),
    );
    append_ev(&dir, "stage", attention_ev("director", STALLED, "dir wait"));
    let st1 = run_deliver_sync(&dir, 10_000);
    assert_eq!(owed_consults(&st1).len(), 2);

    let l1 = append_ev(
        &dir,
        "stage",
        attention_ev("actor-t1-c1", LOOPING, "loop 1"),
    );
    append_ev(&dir, "stage", attention_ev("director", LOOPING, "dir loop"));
    append_ev(
        &dir,
        "stage",
        attention_ev("actor-t2-c1", STALLED, "t2 wait"),
    );
    let st2 = run_deliver_sync(&dir, 11_000);
    // Only t2 opened; t1 and director second triggers stayed blocked while unanswered.
    assert_eq!(owed_consults(&st2).len(), 3);
    assert_eq!(
        st2.messages
            .iter()
            .filter(|m| m.for_role.as_deref() == Some("actor-t1-c1"))
            .count(),
        1
    );
    assert_eq!(
        st2.messages
            .iter()
            .filter(|m| m.for_role.as_deref() == Some("director"))
            .count(),
        1
    );

    // 2. Answering t1's consult unblocks a new trouble on t1, and actor consult_cap (2) stays intact.
    let t1_c1 = owed_consults(&st2)
        .into_iter()
        .find(|m| m.for_role.as_deref() == Some("actor-t1-c1"))
        .unwrap()
        .seq;
    append_ev(
        &dir,
        "stage",
        EventKind::AttentionCleared {
            target: s1,
            reason: Some("done".into()),
        },
    );
    append_ev(
        &dir,
        "stage",
        EventKind::AttentionCleared {
            target: l1,
            reason: Some("done".into()),
        },
    );
    ok(
        &sup_env,
        &format!("tell actor-t1-c1 --answer {t1_c1} --file {ans_file}"),
    );
    append_ev(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));
    append_ev(
        &dir,
        "director",
        reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
    );
    let st3 = run_deliver_sync(&dir, 12_000);
    assert_eq!(
        st3.messages
            .iter()
            .filter(|m| m.for_role.as_deref() == Some("actor-t1-c1"))
            .count(),
        2
    );
    ok(&actor_env, &format!("tell supervisor --file {q_file}"));
    ok(&actor_env, &format!("tell supervisor --file {q_file}"));
    let err = usage(&actor_env, &format!("tell supervisor --file {q_file}"));
    assert!(err.contains("consult cap (2)"), "{err}");
}

#[tokio::test]
async fn task_cap_three_allows_three_and_blocks_fourth_and_preserves_after_actor_cap() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 1, 5);

    // Exhaust actor's own consult_cap (1) first.
    append_ev(
        &dir,
        "actor-t1-c1",
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/actor-q.md".into()),
            purpose: Some("consult".into()),
            source_seq: None,
            about: None,
            for_role: None,
        },
    );

    let stage = make_stage().await;
    for round in 1..=4u32 {
        append_ev(&dir, "actor-t1-c1", delivered("t1", round, "a", 1));
        append_ev(
            &dir,
            "director",
            reviewed("t1", round, Verdict::ChangesRequested, vec![]),
        );
        let st = run_deliver(&stage, &dir, 10_000 + u64::from(round) * 1_000).await;
        let stage_count = st
            .messages
            .iter()
            .filter(|m| m.from == "stage" && m.purpose.as_deref() == Some("consult"))
            .count();
        if round <= 3 {
            assert_eq!(stage_count as u32, round);
            let cseq = owed_consults(&st)
                .into_iter()
                .find(|m| m.from == "stage")
                .unwrap()
                .seq;
            append_ev(
                &dir,
                "supervisor",
                EventKind::MessageQueued {
                    to: "actor-t1-c1".into(),
                    file: Some(format!("messages/ans-{round}.md")),
                    purpose: Some("consult-answer".into()),
                    source_seq: Some(cseq),
                    about: None,
                    for_role: None,
                },
            );
        } else {
            assert_eq!(stage_count, 3, "4th stage consult on t1 must be suppressed");
        }
    }
}

#[test]
fn answer_routing_msg_show_render_and_cast_removal() {
    let (sc, user_env) = scratch();
    seed_cli_studio(&sc, &user_env, &cast_toml_sup(2), false);
    let dir = studio_dir(&sc);
    let ans_file = fixture(&sc, "ans.md", "Check Cargo.toml dependencies.\n");
    let sup_env = role_env(&sc, "supervisor", None);
    append_ev(&dir, "stage", attention_ev("actor-t1-c1", STALLED, "stuck"));

    let st = run_deliver_sync(&dir, 10_000);
    let cseq = owed_consults(&st)[0].seq;

    let err_stage = usage(
        &sup_env,
        &format!("tell stage --answer {cseq} --file {ans_file}"),
    );
    assert!(err_stage.contains("actor-t1-c1"), "{err_stage}");
    let err_dir = usage(
        &sup_env,
        &format!("tell director --answer {cseq} --file {ans_file}"),
    );
    assert!(err_dir.contains("actor-t1-c1"), "{err_dir}");

    ok(
        &sup_env,
        &format!("tell actor-t1-c1 --answer {cseq} --file {ans_file}"),
    );

    let shown = ok(&user_env, &format!("msg show {cseq}"));
    assert!(shown.contains("from stage for actor-t1-c1"), "{shown}");
    assert!(shown.contains("For: actor-t1-c1"), "{shown}");
    assert!(shown.contains("Check Cargo.toml dependencies."), "{shown}");

    let shown_json: Value =
        serde_json::from_str(&ok(&user_env, &format!("msg show {cseq} --json"))).unwrap();
    assert_eq!(shown_json["from"], "stage");
    assert_eq!(shown_json["for"], "actor-t1-c1");
    assert_eq!(shown_json["purpose"], "consult");
    assert_eq!(shown_json["answer"]["to"], "actor-t1-c1");

    let (log, _) = store::load_events(&dir).unwrap();
    let cevent = log.iter().find(|e| e.seq == cseq).unwrap();
    let rendered = render::confirm(cevent);
    assert!(
        rendered.contains("from stage for actor-t1-c1"),
        "{rendered}"
    );

    // Supervisor removal closes open stage consults targeting `for_role`, not "stage".
    append_ev(
        &dir,
        "stage",
        attention_ev("director", LOOPING, "dir loops"),
    );
    let st2 = run_deliver_sync(&dir, 12_000);
    let c2_seq = owed_consults(&st2)[0].seq;
    let plain_cast = fixture(&sc, "plain.toml", &fake_cast_toml());
    ok(&user_env, &format!("studio cast set --file {plain_cast}"));
    let after_rm = store::load_state(&dir).unwrap();
    assert!(owed_consults(&after_rm).is_empty());
    let close_msg = after_rm
        .messages
        .iter()
        .find(|m| m.purpose.as_deref() == Some("consult-answer") && m.source_seq == Some(c2_seq))
        .expect("closure answer on removal");
    assert_eq!(close_msg.to, "director");
    assert_eq!(close_msg.from, "stage");
}

#[tokio::test]
async fn closure_on_task_close_and_role_release_and_no_supervisor_unchanged() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 2);
    append_ev(&dir, "director", task_created("t2", "feature", 1));
    append_ev(&dir, "director", cast("t2", "actor-b", "b"));
    append_ev(
        &dir,
        "stage",
        attention_ev("actor-t1-c1", STALLED, "t1 stuck"),
    );
    append_ev(
        &dir,
        "stage",
        attention_ev("actor-t2-c1", STALLED, "t2 stuck"),
    );
    append_ev(&dir, "stage", attention_ev("director", LOOPING, "dir loop"));

    let stage = make_stage().await;
    let st = run_deliver(&stage, &dir, 10_000).await;
    assert_eq!(owed_consults(&st).len(), 3);

    append_ev(
        &dir,
        "director",
        task_state("t1", TaskStateChange::Abandoned, "cut"),
    );
    append_ev(
        &dir,
        "stage",
        EventKind::RoleClosed {
            role: "actor-t2-c1".into(),
            reason: Some("released".into()),
        },
    );
    append_ev(
        &dir,
        "stage",
        EventKind::RoleClosed {
            role: "director".into(),
            reason: Some("released".into()),
        },
    );

    let closed_state = run_deliver(&stage, &dir, 11_000).await;
    assert!(owed_consults(&closed_state).is_empty());
    let closures: Vec<_> = closed_state
        .messages
        .iter()
        .filter(|m| m.from == "stage" && m.purpose.as_deref() == Some("consult-answer"))
        .collect();
    assert_eq!(closures.len(), 3, "{closures:?}");
    for m in closures {
        assert!(m.file.as_deref().unwrap().contains("consult-closed"));
    }
    assert_eq!(
        closed_state.roles["director"].lifecycle(),
        RoleLifecycle::Closed
    );

    // Studio without `[supervisor]` creates zero consults.
    let sc2 = scratch().0;
    let dir2 = studio_dir(&sc2);
    fs::create_dir_all(&dir2).unwrap();
    for e in base_events() {
        store::append(&dir2, move |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(&e.by.role), e.kind.clone()),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    append_ev(&dir2, "director", cast("t1", "actor-a", "a"));
    append_ev(&dir2, "actor-t1-c1", delivered("t1", 1, "a", 1));
    append_ev(
        &dir2,
        "director",
        reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
    );
    append_ev(
        &dir2,
        "stage",
        attention_ev("actor-t1-c1", STALLED, "stuck"),
    );
    append_ev(
        &dir2,
        "stage",
        attention_ev("director", NO_PROGRESS, "idle"),
    );

    assert!(trouble::owed(&store::load_state(&dir2).unwrap(), &dir2).is_empty());
    let no_sup_state = run_deliver(&stage, &dir2, 10_000).await;
    assert!(
        no_sup_state
            .messages
            .iter()
            .all(|m| m.purpose.as_deref() != Some("consult")),
        "{:?}",
        no_sup_state.messages
    );
}
