//! Supervisor seat CLI tests: cast parsing and seating, consult/answer,
//! the actor cap and director copy, whitelist refusals and removal.

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store;

fn cast_with_supervisor(cap: u32) -> String {
    crate::studio_cast_tests::REAL_CAST.replacen(
        "\n[[candidates]]",
        &format!(
            "\n[supervisor]\nrunner = \"fake\"\nmodel = \"model-s\"\neffort = \"high\"\npermission_profile = \"readonly\"\nconsult_cap = {cap}\n\n[[candidates]]"
        ),
        1,
    )
}

fn studio(scratch: &Scratch, env: &Env, cap: u32) {
    let cast = fixture(
        scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{}", cast_with_supervisor(cap)),
    );
    ok(
        env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
}

fn state(scratch: &Scratch) -> backlot_model::StudioState {
    store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap()
}

fn consult_seq(scratch: &Scratch) -> u64 {
    state(scratch)
        .messages
        .iter()
        .find(|m| m.purpose.as_deref() == Some("consult"))
        .map(|m| m.seq)
        .unwrap()
}

fn make_task(scratch: &Scratch, env: &Env) {
    let req = fixture(scratch, "req.md", "# req\n");
    ok(
        env,
        &format!("req revise --file {req} --summary s --as producer"),
    );
    let acc = fixture(scratch, "acc.md", "# acc\n");
    ok(
        env,
        &format!("task new --title t1 --kind feature --acceptance-file {acc} --as director"),
    );
    ok(env, "cast --task t1 --actor actor-a --as director");
}

#[test]
fn cast_parse_good_unknown_key_and_review_refused() {
    let (sc, _) = scratch();
    let good = fixture(&sc, "good.toml", &cast_with_supervisor(3));
    let parsed = crate::commands::read_cast(std::path::Path::new(&good)).unwrap();
    assert_eq!(parsed.supervisor.as_ref().map(|s| s.consult_cap), Some(3));

    let unknown = fixture(
        &sc,
        "unknown.toml",
        &cast_with_supervisor(2).replace("consult_cap = 2", "consult_cap = 2\nwisdom = \"lots\""),
    );
    let msg = match crate::commands::read_cast(std::path::Path::new(&unknown)).unwrap_err() {
        crate::cli::Fail::Usage(m)
        | crate::cli::Fail::Refused(m)
        | crate::cli::Fail::Core(m)
        | crate::cli::Fail::Unavailable(m) => m,
    };
    assert!(msg.contains("unknown supervisor key 'wisdom'"), "{msg}");

    let review = fixture(
        &sc,
        "review.toml",
        &cast_with_supervisor(2)
            .replace("consult_cap = 2", "consult_cap = 2\nreview = \"requested\""),
    );
    let parsed_review = crate::commands::read_cast(std::path::Path::new(&review)).unwrap();
    assert_eq!(
        parsed_review.supervisor.as_ref().map(|s| s.review),
        Some(backlot_model::supervise::ReviewMode::Requested)
    );

    let bad_review = fixture(
        &sc,
        "bad-review.toml",
        &cast_with_supervisor(2)
            .replace("consult_cap = 2", "consult_cap = 2\nreview = \"invalid\""),
    );
    let msg = match crate::commands::read_cast(std::path::Path::new(&bad_review)).unwrap_err() {
        crate::cli::Fail::Usage(m)
        | crate::cli::Fail::Refused(m)
        | crate::cli::Fail::Core(m)
        | crate::cli::Fail::Unavailable(m) => m,
    };
    assert!(
        msg.contains("supervisor.review") || msg.contains("review"),
        "{msg}"
    );
}

#[test]
fn seating_rule_names_supervisor() {
    let (sc, env) = scratch();
    let seated = cast_with_supervisor(2) + "\n[limits]\nfake = 2\n";
    let cast = fixture(&sc, "seat.toml", &seated);
    let msg = usage(
        &env,
        &format!(
            "studio new --title Shop --repo /home/user/acme-shop --cast {cast} --dry-run --no-git"
        ),
    );
    assert!(
        msg.contains("no slot for the writer, the supervisor or an actor"),
        "{msg}"
    );
}

#[test]
fn consult_answer_round_trips_and_msg_show_pairs_it() {
    let (sc, env) = scratch();
    studio(&sc, &env, 2);
    let q = fixture(&sc, "q.md", "What should we do?\n");
    ok(&env, &format!("tell supervisor --file {q} --as director"));
    let seq = consult_seq(&sc);
    let before = state(&sc);
    let m = before.messages.iter().find(|m| m.seq == seq).unwrap();
    assert_eq!(m.purpose.as_deref(), Some("consult"));
    assert!(
        backlot_model::wanted::wanted_roles(&before)
            .iter()
            .any(|w| w.role == "supervisor")
    );

    let a = fixture(&sc, "a.md", "Stop and gather evidence.\n");
    ok(
        &env,
        &format!("tell director --answer {seq} --file {a} --as supervisor"),
    );
    let state = state(&sc);
    assert!(
        !backlot_model::wanted::wanted_roles(&state)
            .iter()
            .any(|w| w.role == "supervisor")
    );
    let answer = state
        .messages
        .iter()
        .find(|m| m.purpose.as_deref() == Some("consult-answer"))
        .unwrap();
    assert_eq!(answer.source_seq, Some(seq));

    let shown = ok(&env, &format!("msg show {seq}"));
    assert!(shown.contains("What should we do?"), "{shown}");
    assert!(shown.contains("Stop and gather evidence."), "{shown}");
}

#[test]
fn answer_requires_the_consult_sender_and_supervisor() {
    let (sc, env) = scratch();
    studio(&sc, &env, 2);
    let q = fixture(&sc, "q.md", "question\n");
    ok(&env, &format!("tell supervisor --file {q} --as director"));
    let seq = consult_seq(&sc);
    let a = fixture(&sc, "a.md", "answer\n");
    let msg = usage(
        &env,
        &format!("tell director --answer {seq} --file {a} --as producer"),
    );
    assert!(msg.contains("only the supervisor"), "{msg}");
    let msg = usage(
        &env,
        &format!("tell producer --answer {seq} --file {a} --as supervisor"),
    );
    assert!(msg.contains("answer director instead"), "{msg}");
}

#[test]
fn actor_cap_refuses_past_cap_and_director_copy_is_owed() {
    let (sc, env) = scratch();
    studio(&sc, &env, 1);
    make_task(&sc, &env);
    let q = fixture(&sc, "q.md", "actor question\n");
    ok(
        &env,
        &format!("tell supervisor --file {q} --as actor-t1-c1 --task t1"),
    );
    let msg = usage(
        &env,
        &format!("tell supervisor --file {q} --as actor-t1-c1 --task t1"),
    );
    assert!(msg.contains("ask the director"), "{msg}");

    let state = state(&sc);
    let dir = store::studio_dir(&sc.dir, "acme-shop");
    let copy = crate::notices::owed(&state, &dir)
        .into_iter()
        .find(|n| n.label == "consult-copy")
        .expect("actor consult owes a director copy");
    assert_eq!(copy.to, "director");
    assert!(copy.body.contains("consult"), "{}", copy.body);
}

#[test]
fn actor_cannot_consult_for_another_task_and_supervisor_is_whitelisted() {
    let (sc, env) = scratch();
    studio(&sc, &env, 2);
    make_task(&sc, &env);
    let q = fixture(&sc, "q.md", "question\n");
    let msg = usage(
        &env,
        &format!("tell supervisor --file {q} --as actor-t1-c1 --task t9"),
    );
    assert!(msg.contains("own task"), "{msg}");
    let msg = usage(&env, &format!("tell supervisor --file {q} --as supervisor"));
    assert!(msg.contains("may not consult itself"), "{msg}");

    let acc = fixture(&sc, "acc2.md", "# acc\n");
    let msg = refused(
        &env,
        &format!("task new --title x --kind feature --acceptance-file {acc} --as supervisor"),
    );
    assert!(msg.contains("supervisor"), "{msg}");
}

#[test]
fn removing_supervisor_closes_an_owed_consult_with_a_stage_answer() {
    let (sc, env) = scratch();
    studio(&sc, &env, 2);
    let q = fixture(&sc, "q.md", "question\n");
    ok(&env, &format!("tell supervisor --file {q} --as director"));
    let seq = consult_seq(&sc);
    let removed = fixture(&sc, "removed.toml", crate::studio_cast_tests::REAL_CAST);
    ok(&env, &format!("studio cast set --file {removed}"));

    let state = state(&sc);
    assert!(state.studio.as_ref().unwrap().roles.supervisor.is_none());
    let close = state
        .messages
        .iter()
        .find(|m| m.purpose.as_deref() == Some("consult-answer") && m.source_seq == Some(seq))
        .expect("removal closes the owed consult");
    assert_eq!(close.to, "director");
    assert!(close.file.as_deref().unwrap().contains("consult-closed"));
    assert!(backlot_model::wanted::owed_consults(&state).is_empty());
}
