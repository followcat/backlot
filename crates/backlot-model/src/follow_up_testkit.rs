//! Shared builders for the follow-up gate tests.

use crate::event::*;
use crate::follow_up::{FollowUpCategory, FollowUpSpec};
use crate::state::{StudioState, replay};
use crate::supervise::ReviewMode;
use crate::testkit::*;
use crate::validate::{Refusal, validate};

pub fn spec(
    id: &str,
    category: FollowUpCategory,
    severity: Severity,
    location: &str,
) -> FollowUpSpec {
    FollowUpSpec {
        id: id.into(),
        title: format!("polish {id}"),
        location: location.into(),
        category,
        severity,
        criterion: format!("criterion {id}"),
    }
}

pub fn low(id: &str, location: &str) -> FollowUpSpec {
    spec(id, FollowUpCategory::Docs, Severity::Low, location)
}

pub fn studio_with(checks: Vec<CheckDecl>, supervisor: bool) -> EventKind {
    let mut kind = studio_kind();
    let EventKind::StudioCreated {
        checks: field,
        roles,
        ..
    } = &mut kind
    else {
        unreachable!()
    };
    *field = checks;
    if supervisor {
        roles.supervisor = Some(SupervisorConfig {
            actor: actor("sup"),
            consult_cap: 2,
            review: ReviewMode::All,
        });
    }
    kind
}

/// `name: (exit_code, timed_out)` on t1 delivery 1.
pub fn checked(name: &str, exit: Option<i32>, timed_out: bool) -> EventKind {
    EventKind::TaskChecked {
        task: "t1".into(),
        delivery: 1,
        name: name.into(),
        exit_code: exit,
        timed_out,
        expect_failed: None,
        output: format!("checks/{name}.log"),
        duration_ms: 1,
    }
}

pub fn delivery_events(
    checks: Vec<CheckDecl>,
    records: Vec<(&str, Option<i32>, bool)>,
) -> Vec<Event> {
    let mut events = vec![
        ev(1, "user", studio_with(checks, false)),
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
    ];
    for (seq, (name, exit, timed_out)) in (6..).zip(records) {
        events.push(ev(seq, "stage", checked(name, exit, timed_out)));
    }
    events
}

pub fn review(verdict: Verdict, follow_ups: Vec<FollowUpSpec>, conclusion: &str) -> EventKind {
    EventKind::TaskReviewed {
        task: "t1".into(),
        delivery: 1,
        reviewer: "director".into(),
        verdict,
        conclusion: conclusion.into(),
        findings: Vec::new(),
        upstream_changes: Vec::new(),
        follow_ups,
        supervised: false,
    }
}

pub fn review_verdict(state: &StudioState, verdict: Verdict, items: Vec<FollowUpSpec>) -> Refusal {
    validate(
        &state.clone(),
        &new_ev("director", review(verdict, items, "done")),
    )
    .expect_err("review must be refused")
}

/// A pending supervision of t1 delivery 1 by audit task t2.
pub fn supervision_state(
    checks: Vec<CheckDecl>,
    records: Vec<(&str, Option<i32>, bool)>,
) -> StudioState {
    let mut events = delivery_events(checks, records);
    let seq = events.len() as u64;
    events.push(ev(
        seq + 1,
        "director",
        reviewed_supervised("t1", 1, Verdict::Accepted, Vec::new()),
    ));
    events.push(ev(
        seq + 2,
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
    ));
    let mut sup = actor("sup");
    sup.permission_profile = "readonly".into();
    events.push(ev(
        seq + 3,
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
    events.push(ev(
        seq + 4,
        "stage",
        EventKind::SupervisionStarted {
            task: "t1".into(),
            delivery: 1,
            audit_task: "t2".into(),
            review_seq: seq + 1,
        },
    ));
    replay(&events)
}

pub fn audit_verdict(verdict: AuditVerdict, items: Vec<FollowUpSpec>) -> NewEvent {
    new_ev(
        "actor-t2-c1",
        EventKind::SupervisionVerdict {
            task: "t2".into(),
            verdict,
            report: "reports/t2-verdict.md".into(),
            findings: Vec::new(),
            follow_ups: items,
            usage: None,
        },
    )
}

pub fn audit_err(state: &StudioState, verdict: AuditVerdict, items: Vec<FollowUpSpec>) -> Refusal {
    validate(&state.clone(), &audit_verdict(verdict, items)).expect_err("verdict must be refused")
}
