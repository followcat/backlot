//! Round-1 verdict notice tests: review notices dedup by their own
//! label, and the upgrade horizon keeps historic reviews from
//! flooding the producer.

use std::fs;

use backlot_model::event::Verdict;
use backlot_model::state::{Message, StudioState, apply};
use backlot_model::testkit::*;

use crate::notices;
use crate::test_support::TestDir;

/// A queued stage notice, for dedup checks.
fn queued_notice(seq: u64, source_seq: u64, label: &str, to: &str) -> Message {
    Message {
        seq,
        from: "stage".into(),
        to: to.into(),
        file: Some(format!("messages/{source_seq}-{label}.md")),
        purpose: None,
        source_seq: Some(source_seq),
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    }
}

/// t1's first changes-requested review is seq 6.
fn changes_state() -> StudioState {
    state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
            ),
        ],
    )
}

/// A fresh studio's horizon, written before its first review.
fn fresh_horizon(dir: &TestDir) {
    fs::write(dir.join("verdict-horizon"), "0\n").unwrap();
}

/// A sent `rework` suppresses only the rework. The producer's
/// `verdict` on the same review seq is still owed.
#[test]
fn a_sent_rework_does_not_suppress_the_verdict() {
    let dir = TestDir::new("backlot-verdict-dedup");
    fresh_horizon(&dir);
    let mut state = changes_state();
    state
        .messages
        .push(queued_notice(20, 6, "rework", "actor-t1-c1"));
    let owed = notices::owed(&state, dir.path());
    assert!(
        owed.iter()
            .any(|n| n.label == "verdict" && n.source_seq == 6),
        "a sent rework suppressed the verdict: {owed:?}"
    );
    assert!(
        owed.iter()
            .all(|n| !(n.label == "rework" && n.source_seq == 6)),
        "the sent rework was owed again: {owed:?}"
    );
}

/// A sent `verdict` suppresses only the verdict. The actor's
/// `rework` on the same review seq is still owed.
#[test]
fn a_sent_verdict_does_not_suppress_the_rework() {
    let dir = TestDir::new("backlot-verdict-dedup");
    fresh_horizon(&dir);
    let mut state = changes_state();
    state
        .messages
        .push(queued_notice(20, 6, "verdict", "producer"));
    let owed = notices::owed(&state, dir.path());
    assert!(
        owed.iter()
            .any(|n| n.label == "rework" && n.source_seq == 6),
        "a sent verdict suppressed the rework: {owed:?}"
    );
    assert!(
        owed.iter()
            .all(|n| !(n.label == "verdict" && n.source_seq == 6)),
        "the sent verdict was owed again: {owed:?}"
    );
}

/// An existing ledger: three past reviews, an open fourth delivery,
/// and head seq 17.
fn existing_ledger() -> StudioState {
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "fix", 1)));
    base.push(ev(5, "director", task_created("t3", "fix", 1)));
    base.push(ev(6, "director", task_created("t4", "fix", 1)));
    state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),    // seq 7
            ("actor-t1-c1", delivered("t1", 1, "a", 1)), // seq 8
            (
                "director",
                reviewed("t1", 1, Verdict::Accepted, vec![]), // seq 9
            ),
            ("director", cast("t2", "actor-b", "b")), // seq 10
            ("actor-t2-c1", delivered("t2", 1, "b", 1)), // seq 11
            (
                "director",
                reviewed("t2", 1, Verdict::Accepted, vec![]), // seq 12
            ),
            ("director", cast("t3", "actor-a", "a")), // seq 13
            ("actor-t3-c1", delivered("t3", 1, "a", 1)), // seq 14
            (
                "director",
                reviewed("t3", 1, Verdict::Accepted, vec![]), // seq 15
            ),
            ("director", cast("t4", "actor-b", "b")), // seq 16
            ("actor-t4-c1", delivered("t4", 1, "b", 1)), // seq 17
        ],
    )
}

/// First contact with an existing ledger writes the head as the
/// horizon: the three past reviews owe no verdict, while a review
/// landing after the horizon does.
#[test]
fn an_existing_ledgers_horizon_covers_the_past_but_not_a_new_review() {
    let dir = TestDir::new("backlot-verdict-horizon");
    fs::write(dir.join("events.jsonl"), "").unwrap();
    let mut state = existing_ledger();
    let owed = notices::owed(&state, dir.path());
    assert!(
        owed.iter().all(|n| n.label != "verdict"),
        "historic reviews owed verdicts: {owed:?}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("verdict-horizon")).unwrap(),
        "17\n"
    );

    apply(
        &mut state,
        &ev(18, "director", reviewed("t4", 1, Verdict::Accepted, vec![])),
    );
    let owed = notices::owed(&state, dir.path());
    assert!(
        owed.iter()
            .any(|n| n.label == "verdict" && n.source_seq == 18),
        "the post-horizon review owes no verdict: {owed:?}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("verdict-horizon")).unwrap(),
        "17\n",
        "the horizon moved"
    );
}

/// A fresh studio writes horizon 0 before its first review, so that
/// first review owes its verdict.
#[test]
fn a_fresh_studio_owes_the_verdict_for_its_first_review() {
    let dir = TestDir::new("backlot-verdict-fresh");
    fs::write(dir.join("events.jsonl"), "").unwrap();
    let mut state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
        ],
    );
    let _ = notices::owed(&state, dir.path());
    assert_eq!(
        fs::read_to_string(dir.join("verdict-horizon")).unwrap(),
        "0\n"
    );
    apply(
        &mut state,
        &ev(6, "director", reviewed("t1", 1, Verdict::Accepted, vec![])),
    );
    let owed = notices::owed(&state, dir.path());
    assert!(
        owed.iter()
            .any(|n| n.label == "verdict" && n.source_seq == 6),
        "the first review owes no verdict: {owed:?}"
    );
}

/// A restart reads the horizon it finds and never rewrites it to the
/// current head: seqs at or below it stay quiet, later ones count.
#[test]
fn an_existing_horizon_is_read_and_never_moved() {
    let dir = TestDir::new("backlot-verdict-restart");
    fs::write(dir.join("verdict-horizon"), "12\n").unwrap();
    let state = existing_ledger();
    let owed = notices::owed(&state, dir.path());
    for seq in [9, 12] {
        assert!(
            owed.iter()
                .all(|n| !(n.label == "verdict" && n.source_seq == seq)),
            "review seq {seq} crossed the horizon: {owed:?}"
        );
    }
    assert!(
        owed.iter()
            .any(|n| n.label == "verdict" && n.source_seq == 15),
        "the post-horizon historic review owes no verdict: {owed:?}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("verdict-horizon")).unwrap(),
        "12\n",
        "the horizon moved"
    );
}

#[test]
fn superseded_changes_requested_verdict_is_skipped_by_producer_inbox() {
    let dir = TestDir::new("backlot-verdict-superseded-cr");
    fresh_horizon(&dir);
    let mut state = changes_state();
    // Delivery 2 + Accepted review supersedes delivery 1's ChangesRequested (seq 6).
    apply(
        &mut state,
        &ev(7, "actor-t1-c1", delivered("t1", 2, "b", 1)),
    );
    apply(
        &mut state,
        &ev(8, "director", reviewed("t1", 2, Verdict::Accepted, vec![])),
    );
    let owed = notices::owed(&state, dir.path());
    let selected = crate::producer_inbox::select(&state, dir.path(), owed);
    let verdicts: Vec<u64> = selected
        .queue
        .iter()
        .filter(|n| n.label == "verdict" && n.to == "producer")
        .map(|n| n.source_seq)
        .collect();
    assert_eq!(
        verdicts,
        vec![8],
        "obsolete CR verdict 6 must not be queued: {selected:?}"
    );
}
