//! State-reduction and replay tests.

use std::collections::BTreeMap;

use crate::event::*;
use crate::state::*;
use crate::testkit::*;
use crate::validate::{Refusal, validate};

/// A scripted studio run covering most event kinds.
fn script() -> Vec<Event> {
    let mut set = BTreeMap::new();
    set.insert("report".to_string(), "reports/t1-d1-fixed.md".to_string());
    vec![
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
        ev(4, "director", task_created("t2", "fix", 1)),
        ev(5, "director", cast("t1", "actor-a", "a")),
        ev(6, "actor", delivered("t1", 1, "a", 1)),
        ev(
            7,
            "director",
            reviewed(
                "t1",
                1,
                Verdict::ChangesRequested,
                vec![finding("D1", Cause::DeliveryDefect)],
            ),
        ),
        ev(8, "actor", delivered("t1", 2, "a", 1)),
        ev(9, "director", reviewed("t1", 2, Verdict::Accepted, vec![])),
        ev(
            10,
            "producer",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/10-note.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        ev(11, "stage", EventKind::MessageDelivered { target: 10 }),
        ev(
            12,
            "producer",
            EventKind::Correction {
                target: 6,
                reason: "report file was renamed".into(),
                set,
            },
        ),
        ev(
            13,
            "stage",
            EventKind::AttentionRaised {
                role: "actor".into(),
                reason: "stalled".into(),
                detail: "no output".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        ),
        ev(
            14,
            "stage",
            EventKind::AttentionCleared {
                target: 13,
                reason: Some("actor resumed".into()),
            },
        ),
        ev(
            15,
            "actor",
            EventKind::TaskState {
                task: "t2".into(),
                state: TaskStateChange::Abandoned,
                reason: "superseded".into(),
            },
        ),
    ]
}

/// Replay must equal applying one event at a time, at every prefix.
#[test]
fn replay_matches_one_at_a_time_at_every_prefix() {
    let log = script();
    for n in 0..=log.len() {
        let mut state = StudioState::default();
        for e in &log[..n] {
            apply(&mut state, e);
        }
        assert_eq!(state, replay(&log[..n]), "prefix {n}");
    }
}

#[test]
fn task_flow_cast_to_running_to_accepted() {
    let s = replay(&script());
    let t1 = &s.tasks["t1"];
    assert_eq!(t1.status, TaskStatus::Accepted);
    assert_eq!(t1.rework_rounds, 1);
    assert_eq!(t1.deliveries.len(), 2);
    assert_eq!(t1.cast.as_ref().unwrap().candidate, "actor-a");
    assert_eq!(s.tasks["t2"].status, TaskStatus::Abandoned);
    // Correction on seq 6 changed the delivery's report in the view.
    assert_eq!(t1.deliveries[0].report, "reports/t1-d1-fixed.md");
    assert_eq!(s.corrections.len(), 1);
    // Message link and attention lifecycle were applied.
    assert!(s.messages[0].delivered);
    assert!(!s.attention[0].open);
    assert_eq!(s.last_seq, 15);
}

/// Rework cap: the third changes_requested lands the task at `at_cap`.
#[test]
fn rework_cap_sends_task_to_at_cap() {
    let mut log = base_events();
    log.push(ev(4, "director", cast("t1", "actor-a", "a")));
    for i in 0..3u64 {
        let d = (i + 1) as u32;
        log.push(ev(10 + i * 2, "actor", delivered("t1", d, "a", 1)));
        log.push(ev(
            11 + i * 2,
            "director",
            reviewed("t1", d, Verdict::ChangesRequested, vec![]),
        ));
    }
    let s = replay(&log);
    let t = &s.tasks["t1"];
    assert_eq!(t.rework_rounds, 3);
    assert_eq!(t.status, TaskStatus::AtCap);
}

/// Pause and resume around a delivery; resume restores the old status.
#[test]
fn pause_and_resume_restore_status() {
    let mut log = base_events();
    log.push(ev(4, "director", cast("t1", "actor-a", "a")));
    log.push(ev(5, "actor", delivered("t1", 1, "a", 1)));
    log.push(ev(
        6,
        "director",
        EventKind::TaskState {
            task: "t1".into(),
            state: TaskStateChange::Paused,
            reason: "waiting on user".into(),
        },
    ));
    let s = replay(&log);
    assert_eq!(s.tasks["t1"].status, TaskStatus::Paused);
    assert_eq!(s.tasks["t1"].paused_from, Some(TaskStatus::Delivered));

    let mut log2 = log.clone();
    log2.push(ev(
        7,
        "director",
        EventKind::TaskState {
            task: "t1".into(),
            state: TaskStateChange::Resumed,
            reason: "user answered".into(),
        },
    ));
    let s2 = replay(&log2);
    assert_eq!(s2.tasks["t1"].status, TaskStatus::Delivered);
}

/// A new requirement version marks unfinished tasks as behind.
#[test]
fn new_requirement_marks_unfinished_tasks_behind() {
    let mut log = base_events();
    log.push(ev(4, "director", cast("t1", "actor-a", "a")));
    log.push(ev(
        5,
        "producer",
        EventKind::ReqVersion {
            version: 2,
            file: "req/v2.md".into(),
            summary: "grew checkout".into(),
        },
    ));
    let s = replay(&log);
    assert!(s.tasks["t1"].is_behind(s.requirement_version));
    let mut log2 = log;
    log2.push(ev(6, "actor", delivered("t1", 1, "a", 1)));
    log2.push(ev(
        7,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    ));
    let s2 = replay(&log2);
    // Accepted under the old pin: finished, so not "behind".
    assert!(!s2.tasks["t1"].is_behind(s2.requirement_version));
}

/// A corrected verdict recomputes the task's status.
#[test]
fn corrected_verdict_recomputes_status() {
    let mut log = base_events();
    log.push(ev(4, "director", cast("t1", "actor-a", "a")));
    log.push(ev(5, "actor", delivered("t1", 1, "a", 1)));
    log.push(ev(
        6,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    ));
    let mut set = BTreeMap::new();
    set.insert("verdict".to_string(), "changes_requested".to_string());
    log.push(ev(
        7,
        "producer",
        EventKind::Correction {
            target: 6,
            reason: "verdict clicked wrong".into(),
            set,
        },
    ));
    let s = replay(&log);
    assert_eq!(s.tasks["t1"].status, TaskStatus::Running);
    assert_eq!(s.tasks["t1"].reviews[0].verdict, Verdict::ChangesRequested);
}

/// `message.dropped` marks a still-queued message dropped: it is
/// neither pending nor delivered — recorded, never sent. Validation
/// requires the target be a `message.queued` that is still open: a
/// report, a missing seq, a delivered message and an already-dropped
/// one all refuse.
#[test]
fn message_dropped_marks_the_message() {
    let drop = |target: u64| EventKind::MessageDropped {
        target,
        reason: "attention cleared".into(),
    };
    let state = state_with(
        &base_events(),
        vec![
            (
                "stage",
                EventKind::MessageQueued {
                    to: "director".into(),
                    file: Some("messages/3-attention.md".into()),
                    purpose: None,
                    source_seq: Some(3),
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
            (
                "director",
                EventKind::ReportSent {
                    to: "producer".into(),
                    node: "integration".into(),
                    file: "reports/5-r.md".into(),
                },
            ),
        ],
    );
    assert_eq!(validate(&state, &new_ev("stage", drop(4))), Ok(()));
    let mut s = state.clone();
    apply(&mut s, &ev(6, "stage", drop(4)));
    assert!(s.messages[0].dropped);
    assert!(!s.messages[0].delivered);
    // A report is not a message; nothing lives at 99.
    assert_eq!(
        validate(&s, &new_ev("stage", drop(5))),
        Err(Refusal::NoMessage(5))
    );
    assert_eq!(
        validate(&s, &new_ev("stage", drop(99))),
        Err(Refusal::NoMessage(99))
    );
    // Dropped once is done; delivered is done too.
    assert_eq!(
        validate(&s, &new_ev("stage", drop(4))),
        Err(Refusal::MessageDropped(4))
    );
    apply(
        &mut s,
        &ev(7, "stage", EventKind::MessageDelivered { target: 4 }),
    );
    assert!(s.messages[0].delivered);
    assert_eq!(
        validate(&s, &new_ev("stage", drop(4))),
        Err(Refusal::MessageDone(4))
    );
}

fn started(role: &str, terminal: &str, session: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(terminal.into()),
        actor: Some(actor("a")),
        session_id: Some(session.into()),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

/// `role.closed` flips live off but keeps the actor identity and the
/// session ID — a closed person stays resumable.
#[test]
fn role_closed_keeps_identity_and_session() {
    let mut log = base_events();
    log.push(ev(4, "stage", started("producer", "t3", "sess-1")));
    log.push(ev(
        5,
        "stage",
        EventKind::RoleClosed {
            role: "producer".into(),
            reason: Some("no longer desired".into()),
        },
    ));
    let r = &replay(&log).roles["producer"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Closed);
    assert!(!r.live && r.closed);
    assert_eq!(r.actor, Some(actor("a")));
    assert_eq!(r.session_id.as_deref(), Some("sess-1"));
    assert_eq!(r.terminal.as_deref(), Some("t3"));
    assert_eq!(r.since_ms, 5000);
}

/// A lost role reads `lost`, a closed one `closed` — a deliberate stop
/// is never mistaken for a loss.
#[test]
fn lost_and_closed_are_distinct() {
    let mut log = base_events();
    log.push(ev(4, "stage", started("writer", "t4", "sess-w")));
    log.push(ev(
        5,
        "stage",
        EventKind::RoleLost {
            role: "writer".into(),
            reason: None,
        },
    ));
    let r = &replay(&log).roles["writer"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Lost);
    assert!(!r.live && !r.closed);
}

/// `role.session` fills the id an adapter finds only after launch;
/// a later event may correct it.
#[test]
fn role_session_sets_the_session_id() {
    let mut log = base_events();
    log.push(ev(
        4,
        "stage",
        EventKind::RoleStarted {
            role: "producer".into(),
            terminal: Some("t3".into()),
            actor: Some(actor("a")),
            session_id: None,
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    ));
    log.push(ev(
        5,
        "stage",
        EventKind::RoleSession {
            role: "producer".into(),
            session_id: "codex-1".into(),
        },
    ));
    let r = &replay(&log).roles["producer"];
    assert_eq!(r.session_id.as_deref(), Some("codex-1"));
    assert_eq!(r.lifecycle(), RoleLifecycle::Live);
    // The seq target is the role, so `session_id` stays correctable.
    let mut set = BTreeMap::new();
    set.insert("session_id".to_string(), "codex-2".to_string());
    let mut log2 = log;
    log2.push(ev(
        6,
        "producer",
        EventKind::Correction {
            target: 5,
            reason: "picked the wrong rollout".into(),
            set,
        },
    ));
    assert_eq!(
        replay(&log2).roles["producer"].session_id.as_deref(),
        Some("codex-2")
    );
}

/// `stage.answered` stamps the role's answer time — bookkeeping,
/// never an attention record — and an unknown role's line is skipped
/// on replay the way every total fold skips what it cannot land on.
#[test]
fn stage_answered_stamps_the_role_only() {
    let mut log = base_events();
    log.push(ev(4, "stage", role_started("producer")));
    log.push(ev(
        5,
        "stage",
        EventKind::StageAnswered {
            role: "producer".into(),
            dialog: FOLDER_TRUST.into(),
            key: "enter".into(),
            cwd: "/home/user/acme-shop".into(),
        },
    ));
    log.push(ev(
        6,
        "stage",
        EventKind::StageAnswered {
            role: "ghost".into(),
            dialog: FOLDER_TRUST.into(),
            key: "enter".into(),
            cwd: "/home/user/acme-shop".into(),
        },
    ));
    let state = replay(&log);
    assert_eq!(state.roles["producer"].stage_answer_ms, Some(5000));
    assert!(!state.roles.contains_key("ghost"));
    assert!(state.attention.is_empty(), "{:?}", state.attention);
}

/// A later `role.started` (or `role.resumed`) clears the closed state.
#[test]
fn a_later_start_clears_the_closed_state() {
    let mut log = base_events();
    log.push(ev(4, "stage", started("actor-t1-c1", "t5", "sess-1")));
    log.push(ev(
        5,
        "stage",
        EventKind::RoleClosed {
            role: "actor-t1-c1".into(),
            reason: Some("recast".into()),
        },
    ));
    log.push(ev(6, "stage", started("actor-t1-c1", "t7", "sess-2")));
    let r = &replay(&log).roles["actor-t1-c1"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Live);
    assert!(r.live && !r.closed);
    assert_eq!(r.terminal.as_deref(), Some("t7"));
    assert_eq!(r.session_id.as_deref(), Some("sess-2"));
    assert_eq!(r.since_ms, 6000);
}

/// Events serialize as one JSON object per line with the `kind` tag.
#[test]
fn event_json_shape_is_flat() {
    let e = ev(3, "director", cast("t1", "actor-a", "a"));
    let line = serde_json::to_string(&e).unwrap();
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["kind"], "task.cast");
    assert_eq!(v["seq"], 3);
    assert_eq!(v["task"], "t1");
    assert_eq!(v["by"]["role"], "director");
    let back: Event = serde_json::from_str(&line).unwrap();
    assert_eq!(back, e);
}

/// Every event stamps `last_by_role` with its seq, ts_ms and kind
/// so liveness evidence can track role ledger activity across restarts.
#[test]
fn last_by_role_tracks_each_roles_latest_event() {
    let mut state = replay(&script());
    let director = &state.last_by_role["director"];
    assert_eq!(director.seq, 9);
    assert_eq!(director.ts_ms, 9000);
    assert_eq!(director.kind, "task.reviewed");

    let actor = &state.last_by_role["actor"];
    assert_eq!(actor.seq, 15);
    assert_eq!(actor.kind, "task.state");

    // Round-trip through serde preserves `last_by_role`.
    let json = serde_json::to_string(&state).unwrap();
    let back: StudioState = serde_json::from_str(&json).unwrap();
    assert_eq!(back.last_by_role, state.last_by_role);

    // An event with an empty role does not create a "" entry.
    let mut anon = ev(16, "", EventKind::MessageDelivered { target: 10 });
    anon.ts_ms = 16_000;
    apply(&mut state, &anon);
    assert!(!state.last_by_role.contains_key(""));
}
