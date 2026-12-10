//! Follow-up gates 2-4 and the verdict guards (Direction C, AD-54).

use crate::event::{AuditVerdict, Cause, EventKind, Finding, Severity, Verdict};
use crate::follow_up::{FollowUpCategory, FollowUpSpec};
use crate::follow_up_testkit::*;
use crate::state::replay;
use crate::testkit::new_ev;
use crate::validate::{Refusal, validate};

// ── Gate 2: low severity only ──────────────────────────────────

#[test]
fn gate2_medium_and_high_are_refused_on_a_review_and_a_verdict() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    for severity in [Severity::Medium, Severity::High] {
        let item = spec("F1", FollowUpCategory::Docs, severity, "src/a.rs");
        let err = review_verdict(&state, Verdict::Accepted, vec![item.clone()]);
        let msg = err.to_string();
        assert!(msg.contains("--verdict changes-requested"), "{msg}");

        let audit = supervision_state(Vec::new(), Vec::new());
        let err = audit_err(&audit, AuditVerdict::Pass, vec![item]);
        let msg = err.to_string();
        assert!(msg.contains("--verdict changes-requested"), "{msg}");
    }
}

// ── Gate 3: known category only ────────────────────────────────

#[test]
fn gate3_unknown_category_is_refused_at_write_time() {
    let item = spec("F1", FollowUpCategory::Unknown, Severity::Low, "src/a.rs");
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    let msg = review_verdict(&state, Verdict::Accepted, vec![item.clone()]).to_string();
    assert!(msg.contains("F1"), "{msg}");
    assert!(msg.contains("test_polish"), "{msg}");

    let audit = supervision_state(Vec::new(), Vec::new());
    let msg = audit_err(&audit, AuditVerdict::Pass, vec![item]).to_string();
    assert!(msg.contains("F1"), "{msg}");
    assert!(msg.contains("edge_case"), "{msg}");
}

// ── Gate 4: cardinality, fields, uniqueness, distinct files ────

#[test]
fn gate4_three_items_over_two_normalized_files_pass() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    let items = vec![
        low("F1", "./src/a.rs:10"),
        low("F2", "src/a.rs:20:4"),
        low("F3", "src/b.rs:5-9"),
    ];
    assert_eq!(
        validate(
            &state,
            &new_ev("director", review(Verdict::Accepted, items, "done"))
        ),
        Ok(())
    );
}

#[test]
fn gate4_too_many_items_or_files_are_refused() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    let items = vec![
        low("F1", "src/a.rs"),
        low("F2", "src/b.rs"),
        low("F3", "src/c.rs"),
        low("F4", "src/a.rs"),
    ];
    let msg = review_verdict(&state, Verdict::Accepted, items).to_string();
    assert!(msg.contains("3"), "{msg}");

    let three_files = vec![
        low("F1", "src/a.rs"),
        low("F2", "src/b.rs"),
        low("F3", "src/c.rs"),
    ];
    let msg = review_verdict(&state, Verdict::Accepted, three_files).to_string();
    assert!(msg.contains("2"), "{msg}");
}

#[test]
fn gate4_empty_fields_and_bare_spans_are_refused() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    let base = low("F1", "src/a.rs");
    for (field, bad) in [
        (
            "id",
            spec("   ", FollowUpCategory::Docs, Severity::Low, "src/a.rs"),
        ),
        (
            "title",
            FollowUpSpec {
                title: "  ".into(),
                ..base.clone()
            },
        ),
        (
            "location",
            FollowUpSpec {
                location: "   ".into(),
                ..base.clone()
            },
        ),
        (
            "criterion",
            FollowUpSpec {
                criterion: "\t".into(),
                ..base.clone()
            },
        ),
        (
            "location",
            FollowUpSpec {
                location: ":42".into(),
                ..base.clone()
            },
        ),
        (
            "location",
            FollowUpSpec {
                location: "./".into(),
                ..base.clone()
            },
        ),
    ] {
        let msg = review_verdict(&state, Verdict::Accepted, vec![bad]).to_string();
        assert!(msg.contains(field), "{field}: {msg}");
    }
}

#[test]
fn gate4_duplicate_ids_are_refused_even_when_padded() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    let items = vec![low("F1", "src/a.rs"), low(" F1 ", "src/b.rs")];
    let msg = review_verdict(&state, Verdict::Accepted, items).to_string();
    assert!(msg.contains("duplicate"), "{msg}");
    assert!(msg.contains("F1"), "{msg}");
}

// ── Verdict guards ─────────────────────────────────────────────

#[test]
fn follow_ups_require_an_accepting_review_verdict() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    for verdict in [
        Verdict::ChangesRequested,
        Verdict::PartiallyAccepted,
        Verdict::Blocked,
    ] {
        let err = review_verdict(&state, verdict, vec![low("F1", "src/a.rs")]);
        assert!(
            matches!(err, Refusal::InvalidFollowUps(ref msg) if msg.contains("accepted")),
            "{verdict:?}: {err}"
        );
        assert_eq!(
            validate(
                &state,
                &new_ev("director", review(verdict, Vec::new(), "done"))
            ),
            Ok(()),
            "empty follow-ups stay valid for {verdict:?}"
        );
    }
}

#[test]
fn follow_ups_require_a_passing_audit_verdict() {
    let state = supervision_state(Vec::new(), Vec::new());
    let mut kind = EventKind::SupervisionVerdict {
        task: "t2".into(),
        verdict: AuditVerdict::ChangesRequested,
        report: "reports/t2-verdict.md".into(),
        findings: vec![Finding {
            id: "S1".into(),
            summary: "broken".into(),
            severity: Severity::High,
            cause: Cause::DeliveryDefect,
            evidence: Some(crate::supervise::Evidence::Text("reproduced".into())),
        }],
        follow_ups: vec![low("F1", "src/a.rs")],
        usage: None,
    };
    let err = validate(&state, &new_ev("actor-t2-c1", kind.clone()))
        .expect_err("changes-requested must refuse follow-ups");
    assert!(
        matches!(err, Refusal::InvalidFollowUps(ref msg) if msg.contains("pass")),
        "{err}"
    );

    if let EventKind::SupervisionVerdict { follow_ups, .. } = &mut kind {
        follow_ups.clear();
    }
    assert_eq!(validate(&state, &new_ev("actor-t2-c1", kind)), Ok(()));
}
