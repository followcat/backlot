//! Send-in-flight discipline for producer inbox batching.

use std::collections::BTreeSet;

use backlot_model::event::{AuditVerdict, Verdict};
use backlot_model::state::{
    AuditReportRecord, Message, StudioState, SupervisionEventRecord, SupervisionStep, apply,
};
use backlot_model::testkit::*;

use crate::notices::{self, Notice};
use crate::producer_inbox::{self, select_with_unjoinable, terminal_close};
use crate::test_support::TestDir;

fn notice(source_seq: u64, label: &'static str) -> Notice {
    Notice {
        source_seq,
        to: "producer".into(),
        label,
        body: format!("body for {label} {source_seq}"),
    }
}

fn message(seq: u64, file: Option<&str>, source_seq: Option<u64>) -> Message {
    Message {
        seq,
        from: "user".into(),
        to: "producer".into(),
        file: file.map(str::to_string),
        purpose: None,
        source_seq,
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: seq * 1000,
        via: None,
        delivered_ms: None,
        prompt: None,
    }
}

fn small_message(seq: u64, source: u64, label: &str) -> Message {
    let mut m = message(
        seq,
        Some(&format!("messages/{source}-{label}.md")),
        Some(source),
    );
    m.from = "stage".into();
    m
}

fn running_state() -> StudioState {
    state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    )
}

fn terminal_state() -> StudioState {
    state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
        ],
    )
}

#[test]
fn small_notices_do_not_chase_an_in_flight_user_send() {
    let dir = TestDir::new("backlot-producer-inflight");
    let mut state = running_state();
    state
        .messages
        .push(message(30, Some("messages/30-tell.md"), None));
    let mut in_flight = BTreeSet::new();
    in_flight.insert(30);

    let held = select_with_unjoinable(&state, &dir, vec![notice(5, "verdict")], &in_flight);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);

    let retry = select_with_unjoinable(&state, &dir, vec![notice(5, "verdict")], &BTreeSet::new());
    assert_eq!(retry.queue.len(), 1, "{retry:?}");
}

#[test]
fn a_late_small_does_not_chase_an_in_flight_terminal_batch() {
    let dir = TestDir::new("backlot-producer-inflight");
    let state = terminal_state();
    let close = terminal_close(&state).expect("terminal close");
    producer_inbox::mark_released(&dir, close).unwrap();

    let mut state = state;
    state.messages.push(small_message(20, 4, "verdict"));
    let mut in_flight = BTreeSet::new();
    in_flight.insert(20);
    let held = select_with_unjoinable(&state, &dir, vec![notice(8, "verdict")], &in_flight);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);
    assert_eq!(held.terminal_release, None);
}

/// A producer-bound supervision changes-requested notice is needs-you
/// mail: it queues immediately and carries the dispute opening. Once
/// rework delivery supersedes its source the opening is dead —
/// `backlot dispute` would refuse it — so the queued copy takes the
/// ordinary supervision stale row instead of staying as a refused
/// instruction.
#[test]
fn supervision_changes_requested_is_immediate_and_stales_after_rework() {
    let dir = TestDir::new("backlot-producer-inflight");
    let mut state = state_with(
        &base_events(),
        vec![("producer", cast("t1", "actor-a", "a"))],
    );
    {
        let t = state.tasks.get_mut("t1").unwrap();
        t.audit_verdicts.push(AuditReportRecord {
            verdict: AuditVerdict::ChangesRequested,
            report: "reports/audit.md".into(),
            findings: vec![],
            follow_ups: vec![],
            usage: None,
            seq: 7,
            ts_ms: 0,
        });
        t.supervision_events.push(SupervisionEventRecord {
            step: SupervisionStep::ChangesRequested,
            seq: 8,
            ts_ms: 0,
        });
    }

    let owed = notices::owed(&state, &dir);
    let supervision: Vec<_> = owed
        .into_iter()
        .filter(|n| n.label == "supervision")
        .collect();
    assert_eq!(supervision.len(), 1, "{supervision:?}");
    assert_eq!(supervision[0].to, "producer");
    assert!(supervision[0].body.contains("backlot dispute"));
    let selected = select_with_unjoinable(&state, &dir, supervision, &BTreeSet::new());
    assert_eq!(selected.queue.len(), 1, "{selected:?}");
    assert!(selected.held.is_empty());

    state.messages.push(small_message(30, 8, "supervision"));
    assert_eq!(
        crate::stale::drop_reason("studio", &state, &[], &state.messages[0]),
        None,
        "the queued dispute opening is still live before rework"
    );
    apply(
        &mut state,
        &ev(9, "actor-t1-c1", delivered("t1", 2, "a", 1)),
    );
    assert!(
        notices::owed(&state, &dir)
            .iter()
            .all(|n| n.label != "supervision"),
        "the source is no longer recomputable after rework"
    );
    assert_eq!(
        crate::stale::drop_reason("studio", &state, &[], &state.messages[0]),
        Some("superseded"),
        "a dead dispute opening must stale-drop instead of staying queued"
    );

    // The small-verdict exemption is unchanged: a producer verdict copy
    // is still held as a factual record even once the task moves on.
    state.messages.push(small_message(31, 9, "verdict"));
    assert!(
        crate::producer_inbox::small_message(&state.messages[1]),
        "a producer verdict copy stays small"
    );
    assert_eq!(
        crate::stale::drop_reason("studio", &state, &[], &state.messages[1]),
        None,
        "the small verdict exemption still holds"
    );
}

/// A stale immediate notice is dropped by the send sweep and therefore
/// cannot be the turn that releases a routine-only producer wake.
#[test]
fn a_stale_immediate_does_not_release_small_notices() {
    let dir = TestDir::new("backlot-producer-inflight");
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "feature", 1)));
    let mut state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("director", cast("t2", "actor-b", "b")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
        ],
    );
    assert_eq!(terminal_close(&state), None);
    state
        .messages
        .push(message(30, Some("messages/7-delivered.md"), Some(7)));
    let unjoinable = crate::deliver::producer_unjoinable("studio", &state, &[], BTreeSet::new());
    assert!(unjoinable.contains(&30), "{unjoinable:?}");

    let held = select_with_unjoinable(&state, &dir, vec![notice(8, "verdict")], &unjoinable);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);
}
