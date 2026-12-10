//! Follow-up location normalization and Gate 1 (declared checks).

use crate::event::*;
use crate::follow_up;
use crate::follow_up_testkit::*;
use crate::state::replay;
use crate::testkit::check_decl;
use crate::testkit::new_ev;
use crate::validate::{Refusal, validate};

// ── Location normalization ─────────────────────────────────────

#[test]
fn normalize_location_strips_spans_and_cleans_segments() {
    assert_eq!(
        follow_up::normalize_location_file("  src/a.rs:10  "),
        "src/a.rs"
    );
    assert_eq!(
        follow_up::normalize_location_file("src/a.rs:20:4"),
        "src/a.rs"
    );
    assert_eq!(
        follow_up::normalize_location_file("src/b.rs:5-9"),
        "src/b.rs"
    );
    assert_eq!(
        follow_up::normalize_location_file("src/c.rs:10:4-12:2"),
        "src/c.rs"
    );
    assert_eq!(
        follow_up::normalize_location_file(".\\src\\a.rs:10"),
        "src/a.rs"
    );
    assert_eq!(
        follow_up::normalize_location_file("C:\\src\\a.rs:10"),
        "C:/src/a.rs"
    );
}

#[test]
fn normalize_location_collapses_internal_parent_segments() {
    assert_eq!(follow_up::normalize_location_file("a/b/../c"), "a/c");
    assert_eq!(follow_up::normalize_location_file("../a/b/../c"), "../a/c");
    assert_eq!(follow_up::normalize_location_file("../../a"), "../../a");
}

#[test]
fn normalize_location_without_a_file_is_empty() {
    for raw in ["", "   ", ":42", ".", "./", "a/.."] {
        assert_eq!(follow_up::normalize_location_file(raw), "", "{raw:?}");
    }
}

// ── Gate 1: declared checks ────────────────────────────────────

#[test]
fn gate1_zero_declared_checks_passes() {
    let state = replay(&delivery_events(Vec::new(), Vec::new()));
    assert_eq!(
        validate(
            &state,
            &new_ev(
                "director",
                review(Verdict::Accepted, vec![low("F1", "src/a.rs")], "done")
            )
        ),
        Ok(())
    );
}

#[test]
fn gate1_all_declared_checks_passed_passes() {
    let state = replay(&delivery_events(
        vec![check_decl("unit", "cargo test", 600)],
        vec![("unit", Some(0), false)],
    ));
    assert_eq!(
        validate(
            &state,
            &new_ev(
                "director",
                review(Verdict::Accepted, vec![low("F1", "src/a.rs")], "done")
            )
        ),
        Ok(())
    );
}

#[test]
fn gate1_missing_declared_check_is_refused_even_for_the_user() {
    let state = replay(&delivery_events(
        vec![check_decl("unit", "cargo test", 600)],
        Vec::new(),
    ));
    // The director's accepting review already refuses unrecorded checks.
    let err = validate(
        &state,
        &new_ev(
            "director",
            review(Verdict::Accepted, vec![low("F1", "src/a.rs")], "done"),
        ),
    )
    .expect_err("director must not accept over a missing check");
    assert!(err.to_string().contains("unit"), "{err}");
    // The user may accept ahead of the stage, but follow-ups still need
    // every declared check recorded.
    let err = validate(
        &state,
        &new_ev(
            "user",
            review(Verdict::Accepted, vec![low("F1", "src/a.rs")], "done"),
        ),
    )
    .expect_err("user bypass must not bypass the follow-up gate");
    let msg = err.to_string();
    assert!(matches!(err, Refusal::InvalidFollowUps(_)), "{msg}");
    assert!(msg.contains("unit"), "{msg}");
}

#[test]
fn gate1_failed_or_timed_out_check_is_refused_even_when_named() {
    for (exit, timed_out) in [(Some(1), false), (Some(0), true)] {
        let state = replay(&delivery_events(
            vec![check_decl("lint", "cargo clippy", 60)],
            vec![("lint", exit, timed_out)],
        ));
        let err = validate(
            &state,
            &new_ev(
                "director",
                review(
                    Verdict::Accepted,
                    vec![low("F1", "src/a.rs")],
                    "lint has a known failure but accepted",
                ),
            ),
        )
        .expect_err("failing check must refuse follow-ups");
        assert!(
            matches!(err, Refusal::InvalidFollowUps(ref msg) if msg.contains("lint")),
            "{err}"
        );
    }
}

#[test]
fn gate1_supervision_uses_the_build_task_and_its_delivery() {
    let passed = supervision_state(
        vec![check_decl("unit", "cargo test", 600)],
        vec![("unit", Some(0), false)],
    );
    assert_eq!(
        validate(
            &passed,
            &audit_verdict(AuditVerdict::Pass, vec![low("F1", "src/a.rs")])
        ),
        Ok(())
    );

    let missing = supervision_state(vec![check_decl("unit", "cargo test", 600)], Vec::new());
    let err = validate(
        &missing,
        &audit_verdict(AuditVerdict::Pass, vec![low("F1", "src/a.rs")]),
    )
    .expect_err("missing check on the build task must refuse");
    assert!(
        matches!(err, Refusal::InvalidFollowUps(ref msg) if msg.contains("unit")),
        "{err}"
    );

    let failed = supervision_state(
        vec![check_decl("unit", "cargo test", 600)],
        vec![("unit", Some(1), false)],
    );
    let err = validate(
        &failed,
        &audit_verdict(AuditVerdict::Pass, vec![low("F1", "src/a.rs")]),
    )
    .expect_err("failed check on the build task must refuse");
    assert!(
        matches!(err, Refusal::InvalidFollowUps(ref msg) if msg.contains("unit")),
        "{err}"
    );
}
