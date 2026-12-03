//! Tests for the replay-only final ledger timestamp fact.

use crate::event::{Event, EventKind};
use crate::state::{StudioState, replay};
use crate::testkit::*;

fn stamped(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: crate::event::LEDGER_VERSION,
        seq,
        ts_ms,
        by: by(role),
        kind,
    }
}

#[test]
fn last_event_ts_ms_is_zero_on_an_empty_ledger() {
    assert_eq!(replay(&[]).last_event_ts_ms, 0);
    assert_eq!(StudioState::default().last_event_ts_ms, 0);
}

#[test]
fn last_event_ts_ms_is_the_final_log_events_clock() {
    let state = replay(&base_events());
    assert_eq!(state.last_event_ts_ms, 3000);
}

#[test]
fn last_event_ts_ms_follows_log_order_not_the_maximum_clock() {
    let events = vec![
        stamped(1, 9_000, "user", studio_kind()),
        stamped(2, 2_000, "producer", role_started("producer")),
    ];
    let state = replay(&events);
    assert_eq!(state.last_event_ts_ms, 2_000);
}

#[test]
fn last_event_ts_ms_counts_unknown_forward_compatible_events() {
    let mut events = base_events();
    let unknown: Event = serde_json::from_str(
        r#"{"v":1,"seq":4,"ts_ms":7000,"by":{"role":"stage"},"kind":"future.note"}"#,
    )
    .unwrap();
    events.push(unknown);
    let state = replay(&events);
    assert_eq!(state.last_event_ts_ms, 7_000);
    assert!(state.unknown_kinds.contains("future.note"));
}

#[test]
fn last_event_ts_ms_is_replay_only_in_json() {
    let state = replay(&base_events());
    let value = serde_json::to_value(&state).unwrap();
    assert!(value.get("last_event_ts_ms").is_none());
    let decoded: StudioState = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.last_event_ts_ms, 0);
}
