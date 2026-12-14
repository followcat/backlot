//! The full automatic-park predicate table. Ledger obligations use
//! synthetic states; live readings, hook evidence, checks and outward
//! executions use the stage's own maps.

use std::path::PathBuf;

use backlot_model::event::*;
use backlot_model::state::*;
use backlot_model::summary::Work;
use backlot_model::testkit::*;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use super::*;
use crate::daemon::Stage;

const STUDIO: &str = "acme-shop";
const QUIET_MS: u64 = 2_000;
const PARK_AFTER_MS: u64 = 300_000;
const NOW: u64 = QUIET_MS + PARK_AFTER_MS;

async fn serve(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    let reply = serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": request["id"],
        "result": {
            "generation": 1, "version": "fake-core 0.0", "framed": true,
            "core": {"id": "core-fake-1", "name": "host-a"},
            "methods": [], "features": [],
        }
    }))
    .unwrap();
    write.write_all(reply.as_bytes()).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(_)) = reader.read_frame().await {}
}

pub(super) async fn new_stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(serve(core_side));
    let (read, write) = tokio::io::split(client_side);
    Stage::for_test(
        Client::open(Box::pin(read), Box::pin(write), None)
            .await
            .unwrap(),
    )
}

fn studio_kind_resumable() -> EventKind {
    let mut kind = studio_kind();
    let EventKind::StudioCreated {
        roles,
        park_after_s,
        ..
    } = &mut kind
    else {
        unreachable!()
    };
    for role in [&mut roles.producer, &mut roles.director, &mut roles.writer] {
        role.runner = "claude".into();
    }
    *park_after_s = 300;
    kind
}

fn started(seq: u64, role: &str, session: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: None,
            session_id: Some(session.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

pub(super) fn quiet_state() -> StudioState {
    replay(&[
        ev(1, "user", studio_kind_resumable()),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "s".into(),
            },
        ),
        started(5, "producer", "sess-p"),
        started(6, "director", "sess-d"),
    ])
}

pub(super) fn quiet_stage(stage: &Stage) {
    let mut work = stage.work.borrow_mut();
    for role in ["producer", "director"] {
        work.insert((STUDIO.into(), role.into()), Work::Waiting);
    }
}

fn blockers(stage: &Stage, state: &StudioState, now: u64) -> Vec<String> {
    park::automatic_blockers(stage, STUDIO, state, now)
}

fn assert_blocked(stage: &Stage, state: &StudioState, needle: &str) {
    let got = blockers(stage, state, NOW);
    assert!(
        got.iter().any(|b| b.contains(needle)),
        "expected {needle:?} in {got:?}"
    );
}

fn apply_one(state: &StudioState, seq: u64, role: &str, kind: EventKind) -> StudioState {
    let mut out = state.clone();
    apply(&mut out, &ev(seq, role, kind));
    out
}

struct NeverChild;
impl crate::checkrun::CheckChild for NeverChild {
    fn poll(&mut self) -> Option<crate::checkrun::PollOut> {
        None
    }
    fn term(&mut self) {}
    fn kill(&mut self) {}
}

#[tokio::test]
async fn the_all_clear_state_parks_exactly_after_the_quiet_window() {
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = quiet_state();
    assert_eq!(blockers(&stage, &state, NOW), Vec::<String>::new());
    assert!(
        blockers(&stage, &state, NOW - 1)
            .iter()
            .any(|b| b.contains("quiet long enough"))
    );

    // A person-owned cast step does not block. Person cards never enter the
    // studio state at all; only an executing outward request does.
    let person_step = apply_one(&state, 7, "user", task_created("t1", "feature", 1));
    assert_eq!(
        blockers(&stage, &person_step, 7_000 + PARK_AFTER_MS),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn every_ledger_work_condition_blocks_auto_parking() {
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = quiet_state();

    let actor_state = apply_one(
        &apply_one(&state, 7, "director", task_created("t1", "feature", 1)),
        8,
        "director",
        cast("t1", "actor-a", "a"),
    );
    assert_blocked(&stage, &actor_state, "actor-t1-c1");

    let writer = apply_one(
        &state,
        7,
        "producer",
        EventKind::MessageQueued {
            to: "writer".into(),
            file: None,
            purpose: Some("plan".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    assert_blocked(&stage, &writer, "writer is wanted");

    let mut consult = state.clone();
    consult.studio.as_mut().unwrap().roles.supervisor = Some(SupervisorConfig {
        actor: actor("sup"),
        consult_cap: 2,
        review: Default::default(),
    });
    consult = apply_one(
        &consult,
        7,
        "director",
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/consult.md".into()),
            purpose: Some("consult".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    assert_blocked(&stage, &consult, "consult 7");

    let message = apply_one(
        &state,
        7,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/7.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    assert_blocked(&stage, &message, "message 7");

    let role_step = apply_one(&state, 7, "director", task_created("t1", "feature", 1));
    assert_blocked(&stage, &role_step, "cast t1");

    let attention = apply_one(
        &state,
        7,
        "stage",
        EventKind::AttentionRaised {
            role: "director".into(),
            reason: "stalled".into(),
            detail: "screen unchanged".into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    );
    assert_blocked(&stage, &attention, "stalled attention");

    let job = apply_one(
        &state,
        7,
        "director",
        EventKind::RoleProgress {
            role: "director".into(),
            task: None,
            text: "job: cargo test".into(),
            progress_kind: Default::default(),
        },
    );
    assert_blocked(&stage, &job, "running work recorded");
}

#[tokio::test]
async fn stage_only_work_sessions_hooks_and_the_threshold_block_auto_parking() {
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = quiet_state();

    stage.checking.borrow_mut().insert(
        STUDIO.into(),
        crate::checkwork::Running::for_test(
            Box::new(NeverChild),
            NOW + 10_000,
            PathBuf::from("/nonexistent/backlot-park-test/check-tree"),
        ),
    );
    assert_blocked(&stage, &state, "stage check");
    stage.checking.borrow_mut().clear();

    stage.outward_running.borrow_mut().insert(
        1,
        crate::hcard_outward::OutwardRunning {
            card: 1,
            studio: STUDIO.into(),
            source_seq: 2,
            argv: vec!["git".into(), "push".into()],
            sdir: PathBuf::from("/nonexistent/backlot-park-test/studio"),
            child: Box::new(NeverChild),
            timeout_ms: NOW + 10_000,
            term_ms: None,
            killed: false,
            timed_out_flag: None,
        },
    );
    assert_blocked(&stage, &state, "outward request");
    stage.outward_running.borrow_mut().clear();

    stage
        .work
        .borrow_mut()
        .insert((STUDIO.into(), "director".into()), Work::Working);
    assert_blocked(&stage, &state, "director is not idle");
    quiet_stage(&stage);

    stage.last_signal.borrow_mut().insert(
        (STUDIO.into(), "producer".into()),
        crate::signals::Signal {
            ts_ms: NOW - 1,
            event: "PreToolUse".into(),
            notification_type: None,
            error: None,
            cwd: None,
            tool_name: None,
            tool_input: None,
            invocation: None,
        },
    );
    assert_blocked(&stage, &state, "quiet long enough");
    stage.last_signal.borrow_mut().clear();

    // A Stop/idle signal is not work and does not reset the quiet clock.
    stage.last_signal.borrow_mut().insert(
        (STUDIO.into(), "producer".into()),
        crate::signals::Signal {
            ts_ms: NOW - 1,
            event: "Stop".into(),
            notification_type: None,
            error: None,
            cwd: None,
            tool_name: None,
            tool_input: None,
            invocation: None,
        },
    );
    assert_eq!(blockers(&stage, &state, NOW), Vec::<String>::new());
    stage.last_signal.borrow_mut().clear();

    let mut no_session = state.clone();
    no_session.roles.get_mut("director").unwrap().session_id = None;
    assert_blocked(&stage, &no_session, "director has no resumable");

    let mut no_resume_runner = state.clone();
    no_resume_runner
        .studio
        .as_mut()
        .unwrap()
        .roles
        .director
        .runner = "fake".into();
    assert_blocked(&stage, &no_resume_runner, "director has no resumable");
}

#[tokio::test]
async fn park_after_zero_never_appends() {
    let stage = new_stage().await;
    quiet_stage(&stage);
    let mut state = quiet_state();
    state.studio.as_mut().unwrap().park_after_s = 0;
    let missing = PathBuf::from("/nonexistent/backlot-park-test/no-such-studio");
    assert!(
        !park::pass(&stage, STUDIO, &missing, &state, NOW).unwrap(),
        "a zero setting must return before any ledger write"
    );
    assert!(!missing.join("events.jsonl").exists());
}

/// S7-4a: a held wake batch and mail a live role still owns keep the
/// automatic park off — the studio must never park mid-window and strand
/// the notice. A `repo_note` is bridged rather than delivered, so it does
/// not hold the park.
#[tokio::test]
async fn pending_wake_batches_and_live_mail_hold_the_automatic_park() {
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = quiet_state();

    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert((STUDIO.into(), "producer".into()), NOW + 8_000);
    assert_blocked(&stage, &state, "coalesced wake");
    stage.coalesce_deadlines.borrow_mut().clear();
    assert_eq!(blockers(&stage, &state, NOW), Vec::<String>::new());

    let message = apply_one(
        &state,
        7,
        "user",
        EventKind::MessageQueued {
            to: "producer".into(),
            file: Some("messages/7-note.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    assert_blocked(&stage, &message, "undelivered mail");

    let report = {
        let mut out = state.clone();
        apply(
            &mut out,
            &ev(
                8,
                "director",
                EventKind::ReportSent {
                    to: "producer".into(),
                    node: "review".into(),
                    file: "reports/8-review.md".into(),
                },
            ),
        );
        out
    };
    assert_blocked(&stage, &report, "undelivered mail");

    let repo_note = apply_one(
        &state,
        9,
        "user",
        EventKind::MessageQueued {
            to: "producer".into(),
            file: Some("messages/9-repo-note.md".into()),
            purpose: Some("repo_note".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    let got = blockers(&stage, &repo_note, NOW);
    assert!(
        !got.iter().any(|b| b.contains("undelivered mail")),
        "a repo note is bridged, never delivered: {got:?}"
    );

    // Mail for a role the ledger does not hold live is the stale sweep's
    // business, not the park's.
    let closed = {
        let mut out = state.clone();
        apply(
            &mut out,
            &ev(
                10,
                "stage",
                EventKind::RoleClosed {
                    role: "producer".into(),
                    reason: Some("no longer desired".into()),
                },
            ),
        );
        apply(
            &mut out,
            &ev(
                11,
                "user",
                EventKind::MessageQueued {
                    to: "producer".into(),
                    file: Some("messages/11-note.md".into()),
                    purpose: None,
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
        );
        out
    };
    let got = blockers(&stage, &closed, NOW);
    assert!(
        !got.iter().any(|b| b.contains("undelivered mail")),
        "{got:?}"
    );
}
