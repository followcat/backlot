//! Additive launch-telemetry fields on `role.started` / `role.resumed`
//! (req v8 item 4, AD-73): omission, round-trip, old-ledger
//! compatibility, and reducer neutrality. Counts only.

use crate::event::{Event, EventKind, LEDGER_VERSION};
use crate::state::replay;
use crate::testkit::ev;

fn started(prompt_bytes: Option<u64>, compact_tokens: Option<u32>) -> EventKind {
    EventKind::RoleStarted {
        role: "actor-t1-c1".into(),
        terminal: Some("term-1".into()),
        actor: None,
        session_id: Some("session-1".into()),
        reason: None,
        prompt_hash: Some("abcd".into()),
        prompt_bytes,
        compact_tokens,
    }
}

fn resumed(
    prompt_bytes: Option<u64>,
    compact_tokens: Option<u32>,
    conversation_db_bytes: Option<u64>,
) -> EventKind {
    EventKind::RoleResumed {
        role: "actor-t1-c1".into(),
        terminal: Some("term-1".into()),
        actor: None,
        session_id: Some("session-1".into()),
        reason: Some("recovered".into()),
        prompt_hash: Some("abcd".into()),
        prompt_bytes,
        compact_tokens,
        conversation_db_bytes,
    }
}

#[test]
fn launch_telemetry_omits_absent_count_fields() {
    for (seq, kind) in [(4, started(None, None)), (5, resumed(None, None, None))] {
        let event = ev(seq, "stage", kind);
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["v"], LEDGER_VERSION);
        assert!(value.get("prompt_bytes").is_none(), "{value}");
        assert!(value.get("compact_tokens").is_none(), "{value}");
        assert!(value.get("conversation_db_bytes").is_none(), "{value}");
        let parsed: Event = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(parsed, event);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    }
}

#[test]
fn launch_telemetry_counts_round_trip() {
    let started_event = ev(4, "stage", started(Some(2_048), Some(160_000)));
    let started_wire = serde_json::to_string(&started_event).unwrap();
    let started_value: serde_json::Value = serde_json::from_str(&started_wire).unwrap();
    assert_eq!(started_value["prompt_bytes"], 2_048);
    assert_eq!(started_value["compact_tokens"], 160_000);
    assert!(started_value.get("conversation_db_bytes").is_none());
    let parsed_started: Event = serde_json::from_str(&started_wire).unwrap();
    assert_eq!(parsed_started, started_event);

    let resumed_event = ev(
        5,
        "stage",
        resumed(Some(2_048), Some(120_000), Some(3_400_000)),
    );
    let resumed_wire = serde_json::to_string(&resumed_event).unwrap();
    let resumed_value: serde_json::Value = serde_json::from_str(&resumed_wire).unwrap();
    assert_eq!(resumed_value["prompt_bytes"], 2_048);
    assert_eq!(resumed_value["compact_tokens"], 120_000);
    assert_eq!(resumed_value["conversation_db_bytes"], 3_400_000);
    let parsed_resumed: Event = serde_json::from_str(&resumed_wire).unwrap();
    assert_eq!(parsed_resumed, resumed_event);
}

#[test]
fn launch_telemetry_legacy_lines_without_counts_still_parse() {
    let old_started = r#"{"v":1,"seq":4,"ts_ms":4000,"by":{"role":"stage"},"kind":"role.started","role":"actor-t1-c1","terminal":"term-1","session_id":"session-1","prompt_hash":"abcd"}"#;
    let parsed_started: Event = serde_json::from_str(old_started).unwrap();
    assert_eq!(parsed_started.v, LEDGER_VERSION);
    let started_kind = match &parsed_started.kind {
        EventKind::RoleStarted {
            prompt_bytes,
            compact_tokens,
            ..
        } => (prompt_bytes, compact_tokens),
        other => panic!("expected role.started, got {other:?}"),
    };
    assert_eq!(started_kind, (&None, &None));
    assert!(
        serde_json::to_value(&parsed_started)
            .unwrap()
            .get("prompt_bytes")
            .is_none()
    );

    let old_resumed = r#"{"v":1,"seq":5,"ts_ms":5000,"by":{"role":"stage"},"kind":"role.resumed","role":"actor-t1-c1","terminal":"term-1","session_id":"session-1","reason":"recovered","prompt_hash":"abcd"}"#;
    let parsed_resumed: Event = serde_json::from_str(old_resumed).unwrap();
    let resumed_kind = match &parsed_resumed.kind {
        EventKind::RoleResumed {
            prompt_bytes,
            compact_tokens,
            conversation_db_bytes,
            ..
        } => (prompt_bytes, compact_tokens, conversation_db_bytes),
        other => panic!("expected role.resumed, got {other:?}"),
    };
    assert_eq!(resumed_kind, (&None, &None, &None));
}

#[test]
fn launch_telemetry_counts_do_not_change_reduced_state() {
    let plain = vec![
        ev(4, "stage", started(None, None)),
        ev(5, "stage", resumed(None, None, None)),
    ];
    let counted = vec![
        ev(4, "stage", started(Some(2_048), Some(160_000))),
        ev(
            5,
            "stage",
            resumed(Some(2_048), Some(120_000), Some(3_400_000)),
        ),
    ];
    let without_counts = replay(&plain);
    let with_counts = replay(&counted);
    assert_eq!(without_counts, with_counts);
}
