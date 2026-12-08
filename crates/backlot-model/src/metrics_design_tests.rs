//! S0c design-quality counter replay tests over neutral ledgers.

use std::collections::BTreeMap;

use crate::design::{DesignSlot, EntrySource, SignMode};
use crate::event::{Cause, Event, EventKind};
use crate::metrics::{
    MetricsInput, StudioEventsInput, compute_metrics, compute_metrics_with_decisions,
};
use crate::state;
use crate::testkit::{ev, studio_kind};

fn entry(version: u32, round: u32, slot: DesignSlot, source: Option<EntrySource>) -> EventKind {
    EventKind::DesignEntry {
        version,
        round,
        slot,
        file: format!("design/v{version}/r{round}.md"),
        source,
        refs: Vec::new(),
        questions: Vec::new(),
        checks: Vec::new(),
    }
}

fn opened(version: u32, round: u32) -> EventKind {
    EventKind::DesignOpened {
        version,
        round,
        suggest_skip: false,
        reason: None,
        doc_file: format!("design/v{version}.md"),
    }
}

fn signed(version: u32, round: u32) -> EventKind {
    EventKind::DesignSigned {
        version,
        round,
        mode: SignMode::Approved,
        doc_file: format!("design/v{version}.md"),
        note: None,
    }
}

fn req(version: u32) -> EventKind {
    EventKind::ReqVersion {
        version,
        file: format!("req/v{version}.md"),
        summary: format!("req v{version}"),
    }
}

fn decision(seq: u64, ad: u32) -> EventKind {
    EventKind::MessageQueued {
        to: "producer".into(),
        file: Some(format!("messages/{seq}-ad-{ad}.md")),
        purpose: Some("decision".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    }
}

fn halt(reason: &str) -> EventKind {
    EventKind::StudioHalted {
        reason: reason.into(),
    }
}

/// One signed design in round 1, then a decision, a halt, a requirement bump
/// and two design entries after the sign-off.
fn signed_ledger() -> Vec<Event> {
    vec![
        ev(1, "user", studio_kind()),
        ev(2, "producer", req(1)),
        ev(3, "producer", opened(1, 1)),
        ev(4, "writer", entry(1, 1, DesignSlot::Proposal, None)),
        ev(5, "director", entry(1, 1, DesignSlot::Buildability, None)),
        ev(6, "producer", entry(1, 1, DesignSlot::Summary, None)),
        ev(
            7,
            "user",
            entry(1, 1, DesignSlot::UserInput, Some(EntrySource::Tell)),
        ),
        ev(
            8,
            "producer",
            entry(1, 1, DesignSlot::UserInput, Some(EntrySource::ProducerNote)),
        ),
        ev(9, "user", signed(1, 1)),
        ev(10, "director", halt("line stop")),
        ev(11, "producer", req(2)),
        ev(12, "writer", entry(2, 1, DesignSlot::Supplement, None)),
        ev(13, "director", entry(2, 1, DesignSlot::Supplement, None)),
        ev(14, "director", decision(14, 2)),
    ]
}

fn report(
    events: Vec<Event>,
    superseded: &[u64],
    since_ms: Option<u64>,
) -> crate::metrics::MetricsReport {
    let mut map = BTreeMap::new();
    map.insert("acme-shop".to_string(), superseded.to_vec());
    compute_metrics_with_decisions(
        &MetricsInput {
            studios: vec![StudioEventsInput {
                studio: "acme-shop".into(),
                events,
                signals: Some(Vec::new()),
                usage: None,
            }],
            hollywood_events: Vec::new(),
            hollywood_include_unscoped: false,
            hollywood_signals: None,
            prices: BTreeMap::new(),
            since_ms,
            now_ms: 100_000,
        },
        &map,
    )
}

#[test]
fn design_quality_counters_count_the_signed_round() {
    let metrics = report(signed_ledger(), &[14], None);
    let d = &metrics.studios[0].design;

    assert_eq!(d.signed_designs, 1);
    assert_eq!(d.rounds_to_sign_total, 1);
    assert_eq!(d.rounds_to_sign_max, Some(1));
    assert_eq!(d.rounds_to_sign_mean, Some(1.0));
    // The producer's relay note is not a person input.
    assert_eq!(d.person_inputs, 1);
    assert_eq!(d.person_inputs_per_round, Some(1.0));
    assert_eq!(d.superseded_ads, 1);
    assert_eq!(d.halts_after_sign, 1);
    assert_eq!(d.req_version_after_sign, 1);
    assert_eq!(d.revisions_after_sign, 2);

    // The aggregate pools the same raw counts.
    assert_eq!(metrics.all.design.rounds_to_sign_total, 1);
    assert_eq!(metrics.all.design.person_inputs_per_round, Some(1.0));
    assert_eq!(metrics.all.design.superseded_ads, 1);
}

#[test]
fn rounds_to_sign_counts_every_round() {
    let mut events = vec![
        ev(1, "user", studio_kind()),
        ev(2, "producer", req(1)),
        ev(3, "producer", opened(1, 1)),
        ev(4, "writer", entry(1, 1, DesignSlot::Proposal, None)),
        ev(5, "director", entry(1, 1, DesignSlot::Buildability, None)),
        ev(6, "producer", entry(1, 1, DesignSlot::Summary, None)),
        ev(7, "producer", opened(1, 2)),
        ev(8, "writer", entry(1, 2, DesignSlot::Proposal, None)),
        ev(9, "director", entry(1, 2, DesignSlot::Buildability, None)),
        ev(10, "producer", entry(1, 2, DesignSlot::Summary, None)),
        ev(11, "user", signed(1, 2)),
    ];
    events.push(ev(
        12,
        "user",
        entry(1, 2, DesignSlot::UserInput, Some(EntrySource::Hook)),
    ));

    let metrics = report(events, &[], None);
    let d = &metrics.studios[0].design;
    assert_eq!(d.signed_designs, 1);
    assert_eq!(d.rounds_to_sign_total, 2);
    assert_eq!(d.rounds_to_sign_max, Some(2));
    assert_eq!(d.person_inputs, 1);
    assert_eq!(d.person_inputs_per_round, Some(0.5));
    // An entry after the sign is a revision, not a person input to a design.
    assert_eq!(d.revisions_after_sign, 1);
}

#[test]
fn escapes_before_sign_are_excluded() {
    let events = vec![
        ev(1, "user", studio_kind()),
        ev(2, "producer", req(1)),
        ev(3, "producer", opened(1, 1)),
        ev(4, "writer", entry(1, 1, DesignSlot::Proposal, None)),
        ev(5, "director", entry(1, 1, DesignSlot::Buildability, None)),
        ev(6, "producer", entry(1, 1, DesignSlot::Summary, None)),
        // Before sign-off: not an escape.
        ev(7, "director", halt("before sign")),
        ev(8, "user", signed(1, 1)),
        // After sign-off: an escape.
        ev(9, "director", halt("after sign")),
    ];

    let d = &report(events, &[], None).studios[0].design;
    assert_eq!(d.halts_after_sign, 1);
}

#[test]
fn a_later_sign_does_not_erase_earlier_escapes() {
    let events = vec![
        ev(1, "user", studio_kind()),
        ev(2, "producer", req(1)),
        ev(3, "producer", opened(1, 1)),
        ev(4, "writer", entry(1, 1, DesignSlot::Proposal, None)),
        ev(5, "director", entry(1, 1, DesignSlot::Buildability, None)),
        ev(6, "producer", entry(1, 1, DesignSlot::Summary, None)),
        ev(7, "user", signed(1, 1)),
        ev(8, "director", halt("escape of v1")),
        ev(9, "producer", req(2)),
        ev(10, "producer", opened(2, 1)),
        ev(11, "writer", entry(2, 1, DesignSlot::Proposal, None)),
        ev(12, "director", entry(2, 1, DesignSlot::Buildability, None)),
        ev(13, "producer", entry(2, 1, DesignSlot::Summary, None)),
        ev(14, "user", signed(2, 1)),
        ev(15, "director", halt("escape of v2")),
    ];

    let d = &report(events, &[], None).studios[0].design;
    assert_eq!(d.signed_designs, 2);
    // The halt after the first sign survives the second sign.
    assert_eq!(d.halts_after_sign, 2);
    assert_eq!(d.req_version_after_sign, 1);
}

#[test]
fn superseded_ads_filter_by_sign_and_window() {
    // A pre-sign decision and a post-sign decision.
    let events = vec![
        ev(1, "user", studio_kind()),
        ev(2, "producer", req(1)),
        ev(3, "director", decision(3, 1)),
        ev(4, "producer", opened(1, 1)),
        ev(5, "writer", entry(1, 1, DesignSlot::Proposal, None)),
        ev(6, "director", entry(1, 1, DesignSlot::Buildability, None)),
        ev(7, "producer", entry(1, 1, DesignSlot::Summary, None)),
        ev(8, "user", signed(1, 1)),
        ev(9, "director", decision(9, 2)),
        ev(10, "director", halt("after sign")),
    ];

    // Only the post-sign decision counts.
    let d = &report(events.clone(), &[3, 9], None).studios[0].design;
    assert_eq!(d.superseded_ads, 1);
    assert_eq!(d.halts_after_sign, 1);

    // A window that starts after the post-sign decision excludes it; the halt
    // at seq 10 (ts 10000) is still inside.
    let d = &report(events, &[3, 9], Some(9_500)).studios[0].design;
    assert_eq!(d.superseded_ads, 0);
    assert_eq!(d.halts_after_sign, 1);
}

#[test]
fn unknown_cause_and_design_slot_replay_without_error() {
    // Hand-written ledger lines carrying values this build does not know.
    let finding_line = r#"{"v":1,"seq":1,"ts_ms":1000,"by":{"role":"director"},"kind":"task.finding","task":"t1","delivery":1,"findings":[{"id":"D1","summary":"a gap","severity":"high","cause":"spec_gap"}]}"#;
    let finding: Event = serde_json::from_str(finding_line).expect("unknown cause replays");
    match &finding.kind {
        EventKind::TaskFinding { findings, .. } => {
            assert_eq!(findings[0].cause, Cause::Unknown);
        }
        other => panic!("expected task.finding, got {other:?}"),
    }

    let entry_line = r#"{"v":1,"seq":2,"ts_ms":2000,"by":{"role":"writer"},"kind":"design.entry","version":1,"round":1,"slot":"challenge","file":"design/v1/r1.md"}"#;
    let design_entry: Event = serde_json::from_str(entry_line).expect("unknown slot replays");
    match &design_entry.kind {
        EventKind::DesignEntry { slot, .. } => assert_eq!(*slot, DesignSlot::Unknown),
        other => panic!("expected design.entry, got {other:?}"),
    }

    // The whole ledger replays and still computes.
    let state = state::replay(&[finding, design_entry]);
    assert!(state.design.is_some());
    let metrics = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events: signed_ledger(),
            signals: None,
            usage: None,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: BTreeMap::new(),
        since_ms: None,
        now_ms: 100_000,
    });
    assert_eq!(metrics.studios[0].design.signed_designs, 1);
}
