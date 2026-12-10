//! AD-2 supervision-aware first-pass replay tests over neutral ledgers.

use crate::event::{AuditVerdict, DisputeDecision, Event, EventKind, Verdict};
use crate::metrics::scorecard::{ScorecardInput, compute_scorecard};
use crate::metrics::{MetricsInput, StudioEventsInput, compute_metrics};
use crate::testkit::{
    base_events, cast, delivered, ev, reviewed, reviewed_supervised, task_created,
};

const AUDIT: &str = "audit-t1-d1";

fn audit_task() -> EventKind {
    task_created(AUDIT, "audit", 1)
}

fn started() -> EventKind {
    EventKind::SupervisionStarted {
        task: "t1".into(),
        delivery: 1,
        review_seq: 6,
        audit_task: AUDIT.into(),
    }
}

fn verdict(verdict: AuditVerdict) -> EventKind {
    EventKind::SupervisionVerdict {
        task: AUDIT.into(),
        verdict,
        report: "audit report".into(),
        findings: Vec::new(),
        follow_ups: Vec::new(),
        usage: None,
    }
}

fn disputed() -> EventKind {
    EventKind::TaskDisputed {
        task: "t1".into(),
        delivery: 1,
        audit_task: AUDIT.into(),
        reason: "scope outside acceptance".into(),
    }
}

fn decided(decision: DisputeDecision) -> EventKind {
    EventKind::DisputeDecided {
        task: "t1".into(),
        delivery: 1,
        audit_task: AUDIT.into(),
        decision,
        reason: None,
    }
}

/// t1 delivered and accepted by the director under supervision, then
/// whatever supervision `tail` records.
fn ledger(tail: Vec<(&str, EventKind)>) -> Vec<Event> {
    let mut events = base_events();
    events.push(ev(4, "director", cast("t1", "actor-a", "a")));
    events.push(ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)));
    events.push(ev(
        6,
        "director",
        reviewed_supervised("t1", 1, Verdict::Accepted, Vec::new()),
    ));
    let mut seq = 6;
    for (role, kind) in tail {
        seq += 1;
        events.push(ev(seq, role, kind));
    }
    events
}

fn report(events: Vec<Event>) -> crate::metrics::MetricsReport {
    compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events,
            signals: Some(Vec::new()),
            usage: None,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 100_000,
    })
}

fn scorecard(events: Vec<Event>) -> crate::metrics::Scorecard {
    compute_scorecard(&ScorecardInput {
        studio: "acme-shop".into(),
        events,
    })
}

#[test]
fn a_passing_audit_still_first_passes() {
    let events = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::Pass)),
    ]);
    let m = &report(events.clone()).studios[0].supervision;
    assert_eq!(m.delivered_tasks, 1);
    assert_eq!(m.director_first_pass_accepted, 1);
    assert_eq!(m.first_pass_accepted, 1);
    assert_eq!(m.send_back_tasks, 0);
    assert_eq!(m.first_pass_rate, Some(1.0));
    assert_eq!(m.director_first_pass_rate, Some(1.0));
    assert_eq!(m.send_back_rate, Some(0.0));
    assert_eq!(m.skipped, 0);
    assert_eq!(m.overruled_disputes, 0);

    // Today's key and value survive beside the new AD-2 measure.
    let sc = scorecard(events);
    assert_eq!(sc.first_pass.first_pass_accept_rate, Some(1.0));
    assert_eq!(sc.first_pass.first_pass_rate, Some(1.0));
    assert_eq!(sc.first_pass.director_first_pass_rate, Some(1.0));
}

#[test]
fn a_standing_send_back_fails_first_pass_but_not_the_director_rate() {
    let events = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::ChangesRequested)),
    ]);
    let m = &report(events.clone()).studios[0].supervision;
    assert_eq!(m.director_first_pass_accepted, 1);
    assert_eq!(m.director_first_pass_rate, Some(1.0));
    assert_eq!(m.first_pass_accepted, 0);
    assert_eq!(m.first_pass_rate, Some(0.0));
    assert_eq!(m.send_back_tasks, 1);
    assert_eq!(m.send_back_rate, Some(1.0));
    assert_eq!(m.overruled_disputes, 0);

    let sc = scorecard(events);
    // AD-1: the old key keeps its old (director-only) value.
    assert_eq!(sc.first_pass.first_pass_accept_rate, Some(1.0));
    assert_eq!(sc.first_pass.first_pass_rate, Some(0.0));
    assert_eq!(sc.first_pass.send_back_tasks, 1);
    assert_eq!(sc.first_pass.rework_rounds_mean, Some(1.0));
}

#[test]
fn a_skipped_audit_is_counted_and_still_first_passes() {
    let events = ledger(vec![(
        "stage",
        EventKind::SupervisionSkipped {
            task: "t1".into(),
            delivery: 1,
            audit_task: Some(AUDIT.into()),
            reason: "audit failed twice".into(),
        },
    )]);
    let m = &report(events.clone()).studios[0].supervision;
    assert_eq!(m.skipped, 1);
    assert_eq!(m.first_pass_accepted, 1);
    assert_eq!(m.send_back_tasks, 0);
    assert_eq!(scorecard(events).first_pass.supervision_skipped, 1);
}

#[test]
fn an_overruled_dispute_does_not_count_against_first_pass() {
    let events = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::ChangesRequested)),
        ("director", disputed()),
        ("user", decided(DisputeDecision::Overrule)),
    ]);
    let m = &report(events.clone()).studios[0].supervision;
    assert_eq!(m.first_pass_accepted, 1);
    assert_eq!(m.first_pass_rate, Some(1.0));
    assert_eq!(m.send_back_tasks, 0);
    assert_eq!(m.overruled_disputes, 1);

    let sc = scorecard(events);
    assert_eq!(sc.first_pass.first_pass_rate, Some(1.0));
    assert_eq!(sc.first_pass.overruled_disputes, 1);
    // The overrule rolls the rework round back.
    assert_eq!(sc.first_pass.rework_rounds_mean, Some(0.0));
}

#[test]
fn an_upheld_dispute_counts_as_a_standing_send_back() {
    let events = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::ChangesRequested)),
        ("director", disputed()),
        ("user", decided(DisputeDecision::Uphold)),
    ]);
    let m = &report(events.clone()).studios[0].supervision;
    assert_eq!(m.first_pass_accepted, 0);
    assert_eq!(m.send_back_tasks, 1);
    assert_eq!(m.overruled_disputes, 0);
}

#[test]
fn a_rec_cast_after_a_send_back_keeps_the_task_in_the_denominator() {
    // Delivery 2 from a re-cast actor still counts against delivery 1.
    let events = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::ChangesRequested)),
        ("director", cast("t1", "actor-b", "b")),
        ("actor-t1-c2", delivered("t1", 2, "b", 1)),
        ("director", reviewed("t1", 2, Verdict::Accepted, Vec::new())),
    ]);
    let sc = scorecard(events.clone());
    assert_eq!(sc.first_pass.delivered_tasks, 1);
    assert_eq!(sc.first_pass.first_pass_accepted, 0);
    assert_eq!(sc.first_pass.send_back_tasks, 1);
    // Rework is the task's total across casts, never reset by the re-cast.
    assert_eq!(sc.first_pass.rework_rounds_mean, Some(1.0));

    let m = &report(events).studios[0].supervision;
    assert_eq!(m.delivered_tasks, 1);
    assert_eq!(m.send_back_tasks, 1);
}

#[test]
fn aggregate_pools_counts_and_recomputes_rates() {
    // Two studios: one clean pass, one standing send-back.
    let clean = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::Pass)),
    ]);
    let sent_back = ledger(vec![
        ("stage", audit_task()),
        ("stage", started()),
        ("stage", verdict(AuditVerdict::ChangesRequested)),
    ]);
    let report = compute_metrics(&MetricsInput {
        studios: vec![
            StudioEventsInput {
                studio: "acme-shop".into(),
                events: clean,
                signals: Some(Vec::new()),
                usage: None,
            },
            StudioEventsInput {
                studio: "beta-api".into(),
                events: sent_back,
                signals: Some(Vec::new()),
                usage: None,
            },
        ],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 100_000,
    });
    let all = &report.all.supervision;
    assert_eq!(all.delivered_tasks, 2);
    assert_eq!(all.director_first_pass_accepted, 2);
    assert_eq!(all.first_pass_accepted, 1);
    assert_eq!(all.send_back_tasks, 1);
    assert_eq!(all.first_pass_rate, Some(0.5));
    assert_eq!(all.send_back_rate, Some(0.5));
}
