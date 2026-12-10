//! Forward-compatible unknown ledger event tests (`EventKind::Unknown`).

use std::collections::BTreeMap;

use crate::event::{Event, EventKind};
use crate::state::replay;
use crate::summary::summary;
use crate::testkit::*;
use crate::validate::validate;

#[test]
fn unknown_kind_parses_advances_seq_refuses_writes_and_marks_summary() {
    let raw = r#"{"v":1,"seq":7,"ts_ms":7000,"by":{"role":"producer"},"kind":"future.annotated","topic":"auth"}"#;
    let parsed: Event = serde_json::from_str(raw).expect("unknown kind line should parse");
    assert_eq!(parsed.v, 1);
    assert_eq!(parsed.seq, 7);
    assert_eq!(parsed.ts_ms, 7000);
    assert_eq!(parsed.by.role, "producer");
    assert_eq!(parsed.kind.name(), "unknown");
    assert_eq!(parsed.kind.raw_name(), "future.annotated");
    assert!(matches!(
        &parsed.kind,
        EventKind::Unknown { raw_kind } if raw_kind == "future.annotated"
    ));
    assert!(
        serde_json::to_string(&parsed).is_err(),
        "unknown events are read-only and must not re-serialize"
    );

    let bad_known =
        r#"{"v":1,"seq":8,"ts_ms":8000,"by":{"role":"director"},"kind":"task.created"}"#;
    assert!(
        serde_json::from_str::<Event>(bad_known).is_err(),
        "known kinds with invalid payloads must still fail"
    );

    let mut events = base_events();
    let baseline = summary(
        &[("acme-shop".into(), replay(&events))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        42,
    );
    let baseline_summary = serde_json::to_value(&baseline).unwrap();
    let s0 = &baseline_summary["studios"][0];
    assert!(s0.get("needs_upgrade").is_none());
    assert!(s0.get("unknown_kinds").is_none());

    events.push(parsed);
    let state = replay(&events);
    assert_eq!(state.last_seq, 7);
    assert_eq!(state.tasks.len(), 1, "existing tasks stay intact");

    let err = validate(
        &state,
        &new_ev(
            "producer",
            EventKind::MessageQueued {
                to: "director".into(),
                file: None,
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    )
    .expect_err("ledger with unknown kinds must refuse appends");
    assert_eq!(
        err.to_string(),
        "this ledger has records from a newer backlot (future.annotated); upgrade backlot"
    );

    let upgraded = serde_json::to_value(summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        42,
    ))
    .unwrap();
    assert_eq!(upgraded["studios"][0]["needs_upgrade"], true);
    assert_eq!(
        upgraded["studios"][0]["unknown_kinds"],
        serde_json::json!(["future.annotated"])
    );
}

#[test]
fn studio_halted_and_resumed_replay_and_unknown_compat() {
    let mut events = base_events();
    let halt_line = r#"{"v":1,"seq":4,"ts_ms":4000,"by":{"role":"producer"},"kind":"studio.halted","reason":"wrong base"}"#;
    let halt_ev: Event = serde_json::from_str(halt_line).expect("parse studio.halted");
    assert!(
        matches!(
            &halt_ev.kind,
            EventKind::StudioHalted { reason } if reason == "wrong base"
        ),
        "expected EventKind::StudioHalted, got {:?}",
        halt_ev.kind
    );
    events.push(halt_ev);

    let halted_state = replay(&events);
    let halted = halted_state
        .halted
        .as_ref()
        .expect("state.halted must be populated on replay");
    assert_eq!(halted.by, "producer");
    assert_eq!(halted.reason, "wrong base");
    assert_eq!(halted.since_ms, 4000);

    let sum_halted = serde_json::to_value(summary(
        &[("acme-shop".into(), halted_state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        5000,
    ))
    .unwrap();
    assert_eq!(
        sum_halted["studios"][0]["halted"],
        serde_json::json!({
            "by": "producer",
            "reason": "wrong base",
            "since": 4000
        })
    );

    // Resuming clears state.halted cleanly; a future unknown event alongside still falls back cleanly.
    let resume_line = r#"{"v":1,"seq":5,"ts_ms":6000,"by":{"role":"director"},"kind":"studio.resumed","note":"fixed base","false_positive":true}"#;
    let resume_ev: Event = serde_json::from_str(resume_line).expect("parse studio.resumed");
    assert!(matches!(
        &resume_ev.kind,
        EventKind::StudioResumed { note: Some(n), false_positive: true } if n == "fixed base"
    ));
    events.push(resume_ev);
    let resumed_state = replay(&events);
    assert!(resumed_state.halted.is_none());

    let future_line = r#"{"v":1,"seq":6,"ts_ms":7000,"by":{"role":"stage"},"kind":"studio.future_stop","extra":1}"#;
    let future_ev: Event = serde_json::from_str(future_line).expect("parse future unknown");
    assert!(matches!(
        future_ev.kind,
        EventKind::Unknown { ref raw_kind } if raw_kind == "studio.future_stop"
    ));
    events.push(future_ev);
    let compat_state = replay(&events);
    assert!(compat_state.unknown_kinds.contains("studio.future_stop"));
}

#[test]
fn follow_up_fields_are_additive_and_omitted_when_empty() {
    let review_line = r#"{"v":1,"seq":4,"ts_ms":4000,"by":{"role":"director"},"kind":"task.reviewed","task":"t1","delivery":1,"reviewer":"director","verdict":"accepted","conclusion":"ok"}"#;
    let review: Event = serde_json::from_str(review_line).expect("legacy review line");
    let EventKind::TaskReviewed { follow_ups, .. } = &review.kind else {
        panic!("expected task.reviewed")
    };
    assert!(follow_ups.is_empty());
    let wire = serde_json::to_string(&review).unwrap();
    assert!(!wire.contains("follow_ups"), "{wire}");

    let created_line = r#"{"v":1,"seq":5,"ts_ms":5000,"by":{"role":"director"},"kind":"task.created","task":"t9","title":"polish","task_kind":"docs","requirement_version":1,"acceptance":"plan/9.md"}"#;
    let created: Event = serde_json::from_str(created_line).expect("legacy task.created line");
    let EventKind::TaskCreated { follow_up_for, .. } = &created.kind else {
        panic!("expected task.created")
    };
    assert!(follow_up_for.is_none());
    assert!(
        !serde_json::to_string(&created)
            .unwrap()
            .contains("follow_up_for")
    );
}

#[test]
fn unknown_follow_up_category_replays_on_review_and_audit_records() {
    let mut events = base_events();
    let review_line = r#"{"v":1,"seq":4,"ts_ms":4000,"by":{"role":"director"},"kind":"task.reviewed","task":"t1","delivery":1,"reviewer":"director","verdict":"accepted","conclusion":"ok","follow_ups":[{"id":"F1","title":"polish the renderer","location":"src/a.rs:10","category":"future_cat","severity":"low","criterion":"same output, less code"}]}"#;
    let review: Event = serde_json::from_str(review_line).expect("review with future category");
    let EventKind::TaskReviewed { follow_ups, .. } = &review.kind else {
        panic!("expected task.reviewed")
    };
    assert_eq!(follow_ups[0].category, crate::FollowUpCategory::Unknown);
    events.push(review);
    let state = replay(&events);
    let recorded = &state.tasks["t1"].reviews[0].follow_ups[0];
    assert_eq!(recorded.id, "F1");
    assert_eq!(recorded.category, crate::FollowUpCategory::Unknown);

    let mut supervised = vec![
        ev(1, "user", {
            let mut kind = studio_kind();
            if let EventKind::StudioCreated { roles, .. } = &mut kind {
                roles.supervisor = Some(crate::event::SupervisorConfig {
                    actor: actor("sup"),
                    consult_cap: 2,
                    review: crate::event::ReviewMode::All,
                });
            }
            kind
        }),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ev(3, "director", task_created("t1", "feature", 1)),
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
        ev(
            6,
            "director",
            reviewed_supervised("t1", 1, crate::event::Verdict::Accepted, Vec::new()),
        ),
        ev(
            7,
            "stage",
            EventKind::TaskCreated {
                task: "t2".into(),
                title: "Supervise t1 delivery 1".into(),
                task_kind: "audit".into(),
                requirement_version: 1,
                acceptance: "plan/7-t2-acceptance.md".into(),
                dependencies: Vec::new(),
                follow_up_for: None,
            },
        ),
    ];
    let mut sup = actor("sup");
    sup.permission_profile = "readonly".into();
    supervised.push(ev(
        8,
        "stage",
        EventKind::TaskCast {
            task: "t2".into(),
            candidate: "supervisor".into(),
            actor: sup,
            reason: "supervise t1".into(),
            tier_override: false,
            priority: None,
        },
    ));
    supervised.push(ev(
        9,
        "stage",
        EventKind::SupervisionStarted {
            task: "t1".into(),
            delivery: 1,
            audit_task: "t2".into(),
            review_seq: 6,
        },
    ));
    let verdict_line = r#"{"v":1,"seq":10,"ts_ms":10000,"by":{"role":"actor-t2-c1"},"kind":"supervision.verdict","task":"t2","verdict":"pass","report":"reports/t2-verdict.md","follow_ups":[{"id":"A1","title":"sort imports","location":"src/b.rs:5","category":"cleanup","severity":"low","criterion":"no reordering churn"}]}"#;
    let verdict: Event = serde_json::from_str(verdict_line).expect("verdict with follow-ups");
    supervised.push(verdict);
    let state = replay(&supervised);
    let recorded = &state.tasks["t2"].audit_verdicts[0].follow_ups[0];
    assert_eq!(recorded.id, "A1");
    assert_eq!(state.tasks["t1"].status, crate::state::TaskStatus::Accepted);

    let mut events = base_events();
    let created_line = r#"{"v":1,"seq":4,"ts_ms":4000,"by":{"role":"producer"},"kind":"task.created","task":"t1-fu1","title":"follow up","task_kind":"feature","requirement_version":1,"acceptance":"plan/4-t1-fu1.md","follow_up_for":"t1"}"#;
    let created: Event =
        serde_json::from_str(created_line).expect("task.created with follow_up_for");
    events.push(created);
    let state = replay(&events);
    assert_eq!(state.tasks["t1-fu1"].follow_up_for.as_deref(), Some("t1"));
}
