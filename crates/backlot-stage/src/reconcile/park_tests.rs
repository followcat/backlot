//! Park predicate and reconcile lifecycle tests: quiet parking, selective
//! wake, unpark triggers, and restart behavior over closed parked seats.

use std::collections::BTreeMap;

use backlot_model::event::*;
use backlot_model::state::*;
use backlot_model::summary::Work;
use backlot_model::testkit::*;

use super::*;

const STUDIO: &str = "acme-shop";

fn log(events: Vec<Event>) -> StudioState {
    replay(&events)
}

pub(super) fn resumable_studio_kind() -> EventKind {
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

pub(super) fn ready_events() -> Vec<Event> {
    vec![
        ev(1, "user", resumable_studio_kind()),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "s".into(),
            },
        ),
    ]
}

pub(super) fn started(seq: u64, role: &str, sess: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: None,
            session_id: Some(sess.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

pub(super) fn parked(seq: u64) -> Event {
    ev(
        seq,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(4_000),
            reason: None,
        },
    )
}

pub(super) fn closed_parked(seq: u64, role: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleClosed {
            role: role.into(),
            reason: Some(PARKED.into()),
        },
    )
}

fn live(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(n, a)| (n.to_string(), a.to_string()))
        .collect()
}

fn starts(actions: &[Action]) -> Vec<&Start> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Start(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn stops(actions: &[Action]) -> Vec<(&str, &str, bool, &str)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Stop {
                role,
                terminal,
                close,
                reason,
                ..
            } => Some((role.as_str(), terminal.as_str(), *close, reason.as_str())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_parked_studio_closes_both_fixed_seats_with_reason_parked() {
    let mut events = ready_events();
    events.push(started(5, "producer", "sess-p"));
    events.push(started(6, "director", "sess-d"));
    events.push(parked(7));
    let state = log(events);
    let view = live(&[
        ("bl-acme-shop-producer", "t5"),
        ("bl-acme-shop-director", "t6"),
    ]);
    let actions = reconcile(STUDIO, &state, &view, 10_000);
    let mut got = stops(&actions);
    got.sort_unstable();
    let mut want = [
        ("producer", "bl-acme-shop-producer", true, PARKED),
        ("director", "bl-acme-shop-director", true, PARKED),
    ];
    want.sort_unstable();
    assert_eq!(got, want, "{actions:?}");
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, Action::Lost { .. } | Action::Resumed { .. })),
        "parking is neither a loss nor a recovery: {actions:?}"
    );
}

pub(super) fn closed_parked_events() -> Vec<Event> {
    let mut events = ready_events();
    events.push(started(5, "producer", "sess-p"));
    events.push(started(6, "director", "sess-d"));
    events.push(parked(7));
    events.push(closed_parked(8, "producer"));
    events.push(closed_parked(9, "director"));
    events
}

#[test]
fn a_message_wakes_only_its_parked_addressee_with_the_recorded_session() {
    let mut events = closed_parked_events();
    events.push(ev(
        10,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/10.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 20_000);
    let starts = starts(&actions);
    assert_eq!(starts.len(), 1, "{actions:?}");
    assert_eq!(starts[0].role, "director");
    assert_eq!(
        starts[0]
            .resume
            .as_ref()
            .map(|r| (r.session.as_str(), r.reason)),
        Some(("sess-d", PARKED))
    );
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, Action::Start(s) if s.role == "producer")),
        "the producer stays parked: {actions:?}"
    );
}

#[test]
fn unpark_conditions_are_the_work_conditions_not_a_message() {
    let mut events = closed_parked_events();
    events.push(ev(
        10,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/10.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    assert_eq!(park::unpark_cause(&log(events.clone())), None);

    events.push(ev(11, "director", task_created("t2", "fix", 1)));
    assert_eq!(park::unpark_cause(&log(events)), Some("next step"));

    let mut events = closed_parked_events();
    events.push(ev(10, "director", task_created("t2", "fix", 1)));
    events.push(ev(11, "director", cast("t2", "actor-a", "a")));
    assert_eq!(park::unpark_cause(&log(events)), Some("task.created"));

    let mut events = closed_parked_events();
    events.push(ev(
        10,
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
    ));
    assert_eq!(park::unpark_cause(&log(events)), Some("writer wanted"));
}

#[test]
fn after_unpark_both_fixed_seats_are_wanted_and_resume_their_sessions() {
    let mut events = closed_parked_events();
    events.push(ev(
        10,
        "stage",
        EventKind::StudioUnparked {
            cause: "next step".into(),
            reason: None,
        },
    ));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 20_000);
    let starts = starts(&actions);
    assert_eq!(starts.len(), 2, "{actions:?}");
    for (role, sess) in [("producer", "sess-p"), ("director", "sess-d")] {
        let start = starts.iter().find(|s| s.role == role).unwrap();
        assert_eq!(
            start
                .resume
                .as_ref()
                .map(|r| (r.session.as_str(), r.reason)),
            Some((sess, PARKED))
        );
    }
}

#[test]
fn a_restart_over_a_parked_studio_launches_and_recovers_nothing() {
    let actions = reconcile(STUDIO, &log(closed_parked_events()), &live(&[]), 20_000);
    assert!(actions.is_empty(), "{actions:?}");
}

#[test]
fn automatic_blockers_cover_live_work_sessions_and_the_quiet_clock() {
    // This is the pure ledger half plus the stage map shape the pass reads;
    // the full append path is covered by daemon integration tests elsewhere.
    let mut events = ready_events();
    events.push(started(5, "producer", "sess-p"));
    events.push(started(6, "director", "sess-d"));
    let state = log(events);

    // Ledger-visible conditions each refuse parking with a useful name.
    let mut busy = state.clone();
    apply(&mut busy, &ev(7, "director", task_created("t2", "fix", 1)));
    assert!(
        backlot_model::park::ledger_blockers(&busy)
            .iter()
            .any(|b| b.detail.contains("cast t2"))
    );

    let mut busy = state.clone();
    apply(
        &mut busy,
        &ev(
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
        ),
    );
    assert!(
        backlot_model::park::ledger_blockers(&busy)
            .iter()
            .any(|b| b.detail.contains("message 7"))
    );

    let mut busy = state.clone();
    apply(
        &mut busy,
        &ev(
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
        ),
    );
    assert!(
        backlot_model::park::ledger_blockers(&busy)
            .iter()
            .any(|b| b.detail.contains("director"))
    );

    // The all-clear ledger itself has no blocker; the stage-only rows are
    // exercised through `automatic_blockers` in the daemon tests.
    assert!(backlot_model::park::ledger_blockers(&state).is_empty());
    assert_eq!(state.studio.as_ref().unwrap().park_after_s, 300);
    assert_eq!(
        backlot_model::park::last_role_or_person_activity_ms(&state),
        2_000
    );
    let _ = Work::Waiting; // keep the work enum in this test's semantic vocabulary
}
