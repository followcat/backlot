//! Scorecard measures against a hand-built neutral ledger.

use crate::event::{
    ApprovalDecision, Cause, Event, EventBy, EventKind, Finding, LEDGER_VERSION, PERMISSION_PROMPT,
    RefusalDisposition, Severity, StudioKind, TaskStateChange, Usage, Verdict,
};
use crate::metrics::ScorecardInput;
use crate::metrics::scorecard::compute_scorecard;
use crate::testkit::{actor, studio_kind};

fn evt(seq: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms: seq * 1000,
        by: EventBy::role(role),
        kind,
    }
}

fn req() -> EventKind {
    EventKind::ReqVersion {
        version: 1,
        file: "req/v1.md".into(),
        summary: "ask".into(),
    }
}

fn dispatch() -> EventKind {
    EventKind::MessageQueued {
        to: "director".into(),
        file: Some("messages/3-dispatch.md".into()),
        purpose: Some("dispatch".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    }
}

fn task(id: &str) -> EventKind {
    EventKind::TaskCreated {
        task: id.into(),
        title: format!("task {id}"),
        task_kind: "feature".into(),
        requirement_version: 1,
        acceptance: format!("tasks/{id}/acceptance.md"),
        dependencies: vec![],
        follow_up_for: None,
    }
}

fn cast(id: &str, name: &str, tag: &str) -> EventKind {
    EventKind::TaskCast {
        task: id.into(),
        candidate: name.into(),
        actor: actor(tag),
        reason: "picked".into(),
        tier_override: false,
        priority: None,
    }
}

fn delivered(id: &str, n: u32, tag: &str, usage: Option<Usage>) -> EventKind {
    EventKind::TaskDelivered {
        task: id.into(),
        delivery: n,
        actor: actor(tag),
        commits: "a..b".into(),
        report: format!("reports/{id}-d{n}.md"),
        requirement_version: 1,
        checks: vec![],
        usage,
    }
}

fn reviewed(id: &str, n: u32, verdict: Verdict) -> EventKind {
    EventKind::TaskReviewed {
        task: id.into(),
        delivery: n,
        reviewer: "director".into(),
        verdict,
        conclusion: format!("{id} d{n}"),
        findings: vec![],
        upstream_changes: vec![],
        follow_ups: vec![],
        supervised: false,
    }
}

fn passed(id: &str, n: u32) -> EventKind {
    EventKind::TaskChecked {
        task: id.into(),
        delivery: n,
        name: "test".into(),
        exit_code: Some(0),
        timed_out: false,
        expect_failed: None,
        output: format!("checks/{id}-d{n}.log"),
        duration_ms: 100,
    }
}

fn the_finding() -> Finding {
    Finding {
        id: "f1".into(),
        summary: "edge case".into(),
        severity: Severity::Medium,
        cause: Cause::DeliveryDefect,
        evidence: None,
    }
}

/// 3 tasks: t1 accepted first time, t2 through 2 rework rounds,
/// t3 accepted then a defect reported. One usage, one ask, one
/// approval, one takeover, one person-only command, one refusal.
fn ledger(usage: Option<Usage>) -> Vec<Event> {
    vec![
        evt(1, "user", studio_kind()),
        evt(2, "producer", req()),
        evt(3, "producer", dispatch()),
        evt(4, "director", task("t1")),
        evt(5, "director", cast("t1", "actor-a", "a")),
        evt(6, "actor-t1-c1", delivered("t1", 1, "a", None)),
        evt(7, "director", reviewed("t1", 1, Verdict::Accepted)),
        evt(8, "director", task("t2")),
        evt(9, "director", cast("t2", "actor-b", "b")),
        evt(10, "actor-t2-c1", delivered("t2", 1, "b", None)),
        evt(11, "director", reviewed("t2", 1, Verdict::ChangesRequested)),
        evt(
            12,
            "director",
            EventKind::TaskState {
                task: "t2".into(),
                state: TaskStateChange::TakenOver,
                reason: "director finishes".into(),
            },
        ),
        evt(13, "actor-t2-c1", delivered("t2", 2, "b", None)),
        evt(14, "director", reviewed("t2", 2, Verdict::ChangesRequested)),
        evt(15, "actor-t2-c1", delivered("t2", 3, "b", None)),
        evt(16, "director", reviewed("t2", 3, Verdict::Accepted)),
        evt(17, "director", task("t3")),
        evt(18, "director", cast("t3", "actor-a", "a")),
        evt(19, "actor-t3-c1", delivered("t3", 1, "a", usage)),
        evt(20, "stage", passed("t3", 1)),
        evt(21, "director", reviewed("t3", 1, Verdict::Accepted)),
        evt(
            22,
            "director",
            crate::testkit::task_finding("t3", 1, vec![the_finding()]),
        ),
        evt(
            23,
            "stage",
            EventKind::AttentionRaised {
                role: "director".into(),
                reason: PERMISSION_PROMPT.into(),
                detail: "allow read".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        ),
        evt(
            24,
            "user",
            EventKind::RoleApproval {
                role: "director".into(),
                decision: ApprovalDecision::Allow,
            },
        ),
        evt(
            25,
            "producer",
            EventKind::MessageQueued {
                to: "user".into(),
                file: Some("messages/25-ask.md".into()),
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        evt(
            26,
            "actor-t1-c1",
            EventKind::RoleRefused {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                command: "git push".into(),
                cwd: "/home/user/acme-shop".into(),
                argv: vec!["git".into(), "push".into()],
                rule: Some("outward".into()),
                disposition: RefusalDisposition::Refused,
                hosts: Vec::new(),
            },
        ),
        evt(
            27,
            "user",
            EventKind::StudioKindSet {
                studio_kind: StudioKind::Feature,
                reason: "person chose feature".into(),
            },
        ),
    ]
}

fn score(events: Vec<Event>) -> crate::metrics::Scorecard {
    compute_scorecard(&ScorecardInput {
        studio: "acme-shop".into(),
        events,
    })
}

const USAGE: Usage = Usage {
    input_tokens: Some(1000),
    output_tokens: Some(500),
    cache_read_tokens: None,
    cost_micros_usd: Some(2000),
};

#[test]
fn measures_are_known_for_a_three_task_ledger() {
    let s = score(ledger(Some(USAGE)));
    assert_eq!(s.events_total, 27);
    assert_eq!(s.unknown_events_skipped, 0);

    assert_eq!(s.first_pass.delivered_tasks, 3);
    assert_eq!(s.first_pass.first_delivery_accepted, 2);
    assert_eq!(s.first_pass.first_pass_accept_rate, Some(2.0 / 3.0));
    assert_eq!(s.first_pass.rework_rounds_mean, Some(2.0 / 3.0));
    assert_eq!(s.first_pass.rework_rounds_max, Some(2));

    let i = &s.interventions;
    assert_eq!(i.asks_to_user, 1, "{i:?}");
    assert_eq!(i.person_approvals, 1, "{i:?}");
    assert_eq!(i.takeovers, 1, "{i:?}");
    assert_eq!(i.person_only_commands, 1, "{i:?}");

    let e = &s.time_to_first_evidence;
    assert_eq!(e.dispatch_to_first_delivery_samples, 3);
    assert_eq!(e.dispatch_to_first_delivery_p50_ms, Some(7000));
    assert_eq!(e.dispatch_to_first_passing_check_samples, 1);
    assert_eq!(e.dispatch_to_first_passing_check_p50_ms, Some(17000));

    assert_eq!(s.refusals_and_prompts.guard_refusals, 1);
    assert_eq!(s.refusals_and_prompts.permission_prompts, 1);

    let c = &s.cost;
    assert_eq!(c.deliveries_with_usage, 1);
    assert_eq!(c.input_tokens, 1000);
    assert_eq!(c.output_tokens, 500);
    assert_eq!(c.total_tokens, 1500);
    assert_eq!(c.cost_micros_usd, Some(2000));
    assert_eq!(c.accepted_tasks, 3);
    assert_eq!(c.tokens_per_accepted_task, Some(500.0));
    assert_eq!(c.cost_micros_per_accepted_task, Some(2000.0 / 3.0));

    assert_eq!(s.defects_after_accept.findings_after_accept, 1);
    assert_eq!(s.defects_after_accept.reopened_tasks, 0);
}

#[test]
fn no_usage_leaves_cost_measures_empty() {
    let s = score(ledger(None));
    let c = &s.cost;
    assert_eq!(c.deliveries_with_usage, 0);
    assert_eq!(c.total_tokens, 0);
    assert_eq!(c.cost_micros_usd, None);
    assert_eq!(c.tokens_per_accepted_task, None);
    assert_eq!(c.cost_micros_per_accepted_task, None);
    // The accepted-task denominator is still counted.
    assert_eq!(c.accepted_tasks, 3);
}

#[test]
fn unknown_events_are_skipped_and_counted() {
    let mut events = ledger(Some(USAGE));
    events.push(evt(
        28,
        "stage",
        EventKind::Unknown {
            raw_kind: "future.event".into(),
        },
    ));
    let s = score(events);
    assert_eq!(s.unknown_events_skipped, 1);
    assert_eq!(s.events_total, 27);
}

#[test]
fn json_round_trips() {
    let s = score(ledger(Some(USAGE)));
    let text = serde_json::to_string(&s).unwrap();
    let back: crate::metrics::Scorecard = serde_json::from_str(&text).unwrap();
    assert_eq!(s, back);
}
