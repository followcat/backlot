//! Bounds, answer routing, `msg show`, ledger rendering, closure,
//! and no-supervisor isolation tests for trouble consultations.

use std::fs;

use backlot_model::event::{EventKind, LOOPING, NO_PROGRESS, STALLED, TaskStateChange, Verdict};
use backlot_model::state::RoleLifecycle;
use backlot_model::testkit::{base_events, cast, delivered, reviewed, task_created, task_state};
use backlot_model::wanted::owed_consults;
use backlot_model::{EventBy, NewEvent};
use serde_json::Value;

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, ok, scratch, usage};
use crate::render;
use crate::store::{self, Pending};
use crate::trouble;
use crate::trouble_tests::{
    STUDIO, append_ev, attention_ev, make_stage, run_deliver, run_deliver_sync, seed_sup_studio,
    studio_dir,
};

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

    let t1_c1 = owed_consults(&st2)
        .into_iter()
        .find(|m| m.for_role.as_deref() == Some("actor-t1-c1"))
        .unwrap()
        .seq;
    for seq in [s1, l1] {
        append_ev(
            &dir,
            "stage",
            EventKind::AttentionCleared {
                target: seq,
                reason: Some("done".into()),
            },
        );
    }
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
            prompt: None,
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
                    prompt: None,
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
