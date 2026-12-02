//! Send-in-flight discipline for producer inbox batching.

use std::collections::BTreeSet;

use backlot_model::event::Verdict;
use backlot_model::state::{Message, StudioState};
use backlot_model::testkit::*;

use crate::notices::Notice;
use crate::producer_inbox::{self, select_with_in_flight, terminal_close};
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

    let held = select_with_in_flight(&state, &dir, vec![notice(5, "delivered")], &in_flight);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);

    let retry = select_with_in_flight(&state, &dir, vec![notice(5, "delivered")], &BTreeSet::new());
    assert_eq!(retry.queue.len(), 1, "{retry:?}");
}

#[test]
fn a_late_small_does_not_chase_an_in_flight_terminal_batch() {
    let dir = TestDir::new("backlot-producer-inflight");
    let state = terminal_state();
    let close = terminal_close(&state).expect("terminal close");
    producer_inbox::mark_released(&dir, close).unwrap();

    let mut state = state;
    state.messages.push(small_message(20, 4, "delivered"));
    let mut in_flight = BTreeSet::new();
    in_flight.insert(20);
    let held = select_with_in_flight(&state, &dir, vec![notice(8, "supervision")], &in_flight);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);
    assert_eq!(held.terminal_release, None);
}
