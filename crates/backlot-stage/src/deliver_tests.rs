//! The outbox's pure pieces: per-role oldest-first order, the
//! `[backlot]` line, the screen-stability window, each send gate
//! on its own, and the notices a state owes — once per source
//! event, stable across a stage restart.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::event::{ActorIdentity, Check, Severity, TaskStateChange, Verdict};
use backlot_model::state::{
    CastRecord, DeliveryRecord, Message, ReportRecord, ReqRecord, ReviewRecord, StateChangeRecord,
    StudioState, Task, TaskStatus,
};
use backlot_model::summary::Work;

use crate::deliver::{
    Gate, InFlight, MIN_UP_MS, SCREEN_STABLE_MS, SEND_GAP_MS, Screen, gate_open, outbox,
    send_outcome, take_finished,
};
use crate::notices;

const DIR: &str = "/state/studios/acme-shop";

fn dir() -> &'static Path {
    Path::new(DIR)
}

fn message(seq: u64, to: &str, delivered: bool) -> Message {
    Message {
        seq,
        from: "producer".into(),
        to: to.into(),
        file: Some(format!("messages/{seq}-note.md")),
        purpose: None,
        source_seq: None,
        for_role: None,
        delivered,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    }
}

/// Each role's pending items gather into one send — two or more
/// merge into a `messages/digest-<top>.md` line naming the count,
/// a single item keeps its own `[backlot]` line, messages and
/// reports share the queue, a `to: user` report is never sent,
/// and what is already delivered is skipped.
#[test]
fn outbox_gathers_each_roles_pending_items() {
    let mut state = StudioState::default();
    state.messages.push(message(5, "writer", false));
    state.messages.push(message(3, "writer", false));
    state.messages.push(message(2, "writer", true));
    state.messages.push(message(4, "director", false));
    state.messages.push(message(8, "user", false));
    state.reports.push(ReportRecord {
        seq: 6,
        from: "director".into(),
        to: "producer".into(),
        node: "review".into(),
        file: "reports/6-review.md".into(),
        delivered: false,
        ts_ms: 0,
        delivered_ms: None,
    });
    state.reports.push(ReportRecord {
        seq: 7,
        from: "producer".into(),
        to: "user".into(),
        node: "done".into(),
        file: "reports/7-done.md".into(),
        delivered: false,
        ts_ms: 0,
        delivered_ms: None,
    });
    let out = outbox(&state, dir());
    assert_eq!(out.len(), 3, "{out:?}");
    let for_role = |r: &str| out.iter().find(|o| o.role == r).unwrap();

    // Two pending items merge: one send names the digest file
    // and the count, and covers both items oldest first.
    let w = for_role("writer");
    assert_eq!(w.digest.as_deref(), Some("messages/digest-5.md"));
    assert_eq!(w.items.len(), 2);
    assert_eq!(w.items[0].seq(), 3);
    assert_eq!(w.items[1].seq(), 5);
    assert_eq!(
        w.text,
        format!("[backlot] stage → writer: read {DIR}/messages/digest-5.md (2 items)")
    );

    // A single item keeps today's line.
    let d = for_role("director");
    assert_eq!(d.digest, None);
    assert_eq!(d.items[0].seq(), 4);
    assert_eq!(
        d.text,
        format!("[backlot] producer → director: read {DIR}/messages/4-note.md")
    );

    let p = for_role("producer");
    assert_eq!(p.items[0].seq(), 6, "reports join the queue");
    assert_eq!(
        p.text,
        format!("[backlot] director → producer: read {DIR}/reports/6-review.md")
    );
}

/// The digest's order — `blocked`, `at-cap`, `delivered`, `rework`,
/// then `attention`, `denied`, `stalled`, `lost`, `owed`, then what
/// roles wrote each other and reports by seq, then `req`, `nudge`,
/// `resumed`, `recovered` — deliberately queued so the seq order
/// fights it. Ties inside a rank go by seq.
#[test]
fn the_digest_orders_by_label_then_seq() {
    let notice = |seq: u64, src: u64, label: &str| Message {
        seq,
        from: "stage".into(),
        to: "director".into(),
        file: Some(format!("messages/{src}-{label}.md")),
        purpose: None,
        source_seq: Some(src),
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    };
    let mut state = StudioState::default();
    // Ranks 1–14 queued so a seq sort alone inverts them.
    for (seq, src, label) in [
        (20, 1, "blocked"),
        (19, 2, "at-cap"),
        (18, 3, "delivered"),
        (17, 4, "rework"),
        (16, 5, "attention"),
        (15, 6, "denied"),
        (14, 7, "stalled"),
        (13, 8, "lost"),
        (12, 9, "owed"),
        (9, 11, "req"),
        (8, 12, "nudge"),
        (7, 13, "resumed"),
        (6, 14, "recovered"),
    ] {
        state.messages.push(notice(seq, src, label));
    }
    // Rank 10: a report and a tell share it, in seq order.
    state.messages.push(message(11, "director", false));
    state.reports.push(ReportRecord {
        seq: 10,
        from: "writer".into(),
        to: "director".into(),
        node: "revise".into(),
        file: "reports/10-revise.md".into(),
        delivered: false,
        ts_ms: 0,
        delivered_ms: None,
    });
    let out = outbox(&state, dir());
    assert_eq!(out.len(), 1);
    let order: Vec<u64> = out[0].items.iter().map(|i| i.seq()).collect();
    assert_eq!(
        order,
        vec![20, 19, 18, 17, 16, 15, 14, 13, 12, 10, 11, 9, 8, 7, 6],
        "rank then seq: {order:?}"
    );
}

/// A dropped message is never pending: it skips the outbox entirely,
/// and a role with only drops left is sent nothing.
#[test]
fn the_outbox_skips_dropped_messages() {
    let mut state = StudioState::default();
    let mut m = message(3, "writer", false);
    m.dropped = true;
    state.messages.push(m);
    state.messages.push(message(4, "writer", false));
    let out = outbox(&state, dir());
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].items.len(), 1);
    assert_eq!(out[0].items[0].seq(), 4, "the live item still goes");

    state.messages[1].dropped = true;
    assert!(outbox(&state, dir()).is_empty());
}

/// A file-less `plan` message says what is wanted instead of
/// naming a file.
#[test]
fn the_plan_request_says_what_is_wanted() {
    let mut state = StudioState::default();
    state.messages.push(Message {
        seq: 9,
        from: "producer".into(),
        to: "writer".into(),
        file: None,
        purpose: Some("plan".into()),
        source_seq: None,
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    });
    let out = outbox(&state, dir());
    assert_eq!(out.len(), 1);
    assert!(out[0].text.contains("plan"), "{}", out[0].text);
    assert!(!out[0].text.contains("read /"), "{}", out[0].text);
}

/// A screen is stable once identical samples span two seconds;
/// a change resets the window and a clock going backwards never
/// opens it.
#[test]
fn screen_stability_needs_two_seconds_of_same() {
    let a = Screen::note(None, "idle".into(), 1_000);
    assert!(!a.stable());
    let b = Screen::note(Some(&a), "idle".into(), 1_000 + SCREEN_STABLE_MS - 1);
    assert!(!b.stable());
    let c = Screen::note(Some(&b), "idle".into(), 1_000 + SCREEN_STABLE_MS);
    assert!(c.stable(), "{c:?}");
    let d = Screen::note(Some(&c), "busy".into(), 5_000);
    assert!(!d.stable());
    let e = Screen::note(Some(&d), "busy".into(), 4_000);
    assert!(!e.stable(), "a backwards clock is never stable");
}

fn open_gate() -> Gate {
    Gate {
        live: true,
        work: Some(Work::Waiting),
        screen: Some(Screen {
            text: "idle".into(),
            same_since_ms: 0,
            at_ms: 10_000,
        }),
        role_since_ms: 0,
        in_flight: false,
        sent_ms: None,
    }
}

/// Each send gate on its own: not live, not waiting, screen still
/// changing, role too young, a send in flight, a send just done.
#[test]
fn every_gate_on_its_own() {
    let now = 60_000;
    assert!(gate_open(&open_gate(), now));

    let mut g = open_gate();
    g.live = false;
    assert!(!gate_open(&g, now), "a dead target gets nothing");

    for w in [Work::Working, Work::Blocked] {
        let mut g = open_gate();
        g.work = Some(w);
        assert!(!gate_open(&g, now), "{w:?} is not waiting");
    }
    let mut g = open_gate();
    g.work = None;
    assert!(!gate_open(&g, now), "no sample yet is not waiting");

    let mut g = open_gate();
    g.screen = Some(Screen {
        text: "new".into(),
        same_since_ms: 9_500,
        at_ms: 10_000,
    });
    assert!(!gate_open(&g, now), "a screen still changing waits");
    let mut g = open_gate();
    g.screen = None;
    assert!(!gate_open(&g, now), "no sample at all waits");

    let mut g = open_gate();
    g.role_since_ms = now - MIN_UP_MS + 1;
    assert!(!gate_open(&g, now), "a role too young waits");
    g.role_since_ms = now - MIN_UP_MS;
    assert!(gate_open(&g, now));

    let mut g = open_gate();
    g.in_flight = true;
    assert!(!gate_open(&g, now), "one at a time");

    let mut g = open_gate();
    g.sent_ms = Some(now - SEND_GAP_MS + 1);
    assert!(!gate_open(&g, now), "the send gap holds");
    g.sent_ms = Some(now - SEND_GAP_MS);
    assert!(gate_open(&g, now));
}

/// An explicit `sent: false` stays queued, its reason surfacing
/// for the stage's log; a successful call's answer — this core's
/// `SendResult` carries `status`/`turn`/`started`, no `sent` —
/// records the delivery.
#[test]
fn only_sent_false_stays_queued() {
    assert!(send_outcome(&serde_json::json!({"sent": true})).is_ok());
    let sent_result = serde_json::json!({
        "status": "waiting",
        "turn": 5,
        "started": null,
        "waited_for_person": false,
    });
    assert!(send_outcome(&sent_result).is_ok());
    assert!(send_outcome(&serde_json::json!({})).is_ok());
    assert_eq!(
        send_outcome(&serde_json::json!({"sent": false, "reason": "no person"})).unwrap_err(),
        Some("no person".to_string())
    );
    assert_eq!(
        send_outcome(&serde_json::json!({"sent": false})).unwrap_err(),
        None
    );
}

/// Collecting finished sends drains only the calling studio's —
/// another studio's stays in the map for its own tick, so its
/// `message.delivered` lands in its own ledger with its own seq.
#[tokio::test]
async fn only_this_studios_sends_are_collected() {
    let mut sending: BTreeMap<(String, String), InFlight> = BTreeMap::new();
    for (studio, seq) in [("shop-a", 3), ("shop-b", 7)] {
        sending.insert(
            (studio.to_string(), "director".to_string()),
            InFlight {
                seqs: vec![seq],
                handle: tokio::spawn(async move {
                    Ok::<_, hc_proto::client::CallError>(serde_json::json!({"sent": true}))
                }),
            },
        );
    }
    // One send that never finishes stays put for both studios.
    sending.insert(
        ("shop-a".to_string(), "writer".to_string()),
        InFlight {
            seqs: vec![9],
            handle: tokio::spawn(std::future::pending::<
                Result<serde_json::Value, hc_proto::client::CallError>,
            >()),
        },
    );
    while !sending
        .values()
        .filter(|f| f.seqs != vec![9])
        .all(|f| f.handle.is_finished())
    {
        tokio::task::yield_now().await;
    }
    let done = take_finished(&mut sending, "shop-a");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].0, ("shop-a".to_string(), "director".to_string()));
    assert_eq!(done[0].1.seqs, vec![3]);
    assert!(sending.contains_key(&("shop-b".to_string(), "director".to_string())));
    assert!(sending.contains_key(&("shop-a".to_string(), "writer".to_string())));
}

fn task(id: &str) -> Task {
    Task {
        id: id.into(),
        title: id.into(),
        task_kind: "feature".into(),
        requirement_version: 1,
        acceptance: "plan/1-acceptance.md".into(),
        dependencies: Vec::new(),
        status: TaskStatus::Running,
        paused_from: None,
        rework_rounds: 0,
        priority: backlot_model::event::Priority::Normal,
        tier: None,
        cast: Some(CastRecord {
            candidate: "alice".into(),
            actor: actor(),
            reason: "best".into(),
            tier_override: false,
            priority: None,
            by: "director".into(),
            seq: 2,
            ts_ms: 0,
        }),
        casts: vec![CastRecord {
            candidate: "alice".into(),
            actor: actor(),
            reason: "best".into(),
            tier_override: false,
            priority: None,
            by: "director".into(),
            seq: 2,
            ts_ms: 0,
        }],
        deliveries: Vec::new(),
        checked: Vec::new(),
        reviews: Vec::new(),
        finding_reports: Vec::new(),
        state_changes: Vec::new(),
        created_seq: 1,
        created_ts_ms: 0,
        created_by: "director".into(),
        last_ts_ms: 0,
        closed_ts_ms: None,
        closed_seq: None,
        actor_started_ms: None,
        supervised: false,
        audit_for: None,
        follow_up_for: None,
        pending_supervision: None,
        latest_supervision: None,
        supervision_events: Vec::new(),
        disputed_audits: Default::default(),
        audit_verdicts: Vec::new(),
        protect_paths: Vec::new(),
        evidence_policy: backlot_model::event::EvidencePolicy::None,
        preflight_check: None,
        required_artifacts: Vec::new(),
    }
}

fn actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// Every notice kind is owed exactly once per source event, the
/// delivery notice follows the caster, and a recorded message
/// clears the debt — across a restart, replaying the same state
/// owes nothing again.
#[test]
fn notices_are_owed_once_per_source_event() {
    let mut state = StudioState::default();
    let mut t = task("t1");
    t.deliveries.push(DeliveryRecord {
        n: 1,
        actor: actor(),
        commits: "a..b".into(),
        report: "reports/9-t1-d1-report.md".into(),
        requirement_version: 1,
        checks: vec![Check {
            name: "build".into(),
            passed: true,
        }],
        usage: None,
        by: "actor-t1-c1".into(),
        candidate: Some("alice".into()),
        evidence_artifacts: Vec::new(),
        evidence_paths: Vec::new(),
        seq: 9,
        ts_ms: 0,
    });
    t.reviews.push(ReviewRecord {
        delivery: 1,
        reviewer: "director".into(),
        verdict: Verdict::ChangesRequested,
        conclusion: "fix the nav".into(),
        findings: vec![backlot_model::event::Finding {
            id: "f1".into(),
            summary: "nav overlaps".into(),
            severity: Severity::High,
            cause: backlot_model::event::Cause::DeliveryDefect,
            evidence: None,
        }],
        upstream_changes: Vec::new(),
        follow_ups: Vec::new(),
        supervised: false,
        seq: 11,
        ts_ms: 0,
    });
    t.state_changes.push(StateChangeRecord {
        state: TaskStateChange::Blocked,
        reason: "needs an answer".into(),
        by: "actor".into(),
        resumed_to: None,
        seq: 13,
        ts_ms: 0,
    });
    state.tasks.insert("t1".into(), t);
    state.requirements.push(ReqRecord {
        version: 2,
        file: "req/v2.md".into(),
        summary: "dark mode".into(),
        seq: 15,
        ts_ms: 15_000,
    });
    state.requirement_version = 2;

    let owed = notices::owed(&state, dir());
    assert_eq!(owed.len(), 5, "{owed:?}");
    let by_label = |l: &str| owed.iter().find(|n| n.label == l).unwrap();
    assert_eq!(by_label("delivered").to, "director");
    assert_eq!(by_label("rework").to, "actor-t1-c1");
    assert_eq!(by_label("verdict").to, "producer");
    assert_eq!(by_label("verdict").source_seq, 11);
    assert_eq!(by_label("blocked").to, "director");
    assert_eq!(by_label("req").to, "director");
    assert!(
        by_label("req").body.contains("t1"),
        "{}",
        by_label("req").body
    );
    assert!(
        by_label("rework").body.contains("nav overlaps"),
        "{}",
        by_label("rework").body
    );

    // Every source event now has a message carrying its seq — the
    // state a restart replays owes nothing again.
    for n in &owed {
        state.messages.push(Message {
            seq: 100 + n.source_seq,
            from: "stage".into(),
            to: n.to.clone(),
            file: Some(format!("messages/{}-{}.md", n.source_seq, n.label)),
            purpose: None,
            source_seq: Some(n.source_seq),
            for_role: None,
            delivered: false,
            dropped: false,
            dropped_reason: None,
            ts_ms: 0,
            via: None,
            delivered_ms: None,
            prompt: None,
        });
    }
    assert!(notices::owed(&state, dir()).is_empty());
}

/// A task's notices go to the producer only when the producer cast
/// it — a `user` cast, an empty name or the director's own cast all
/// report to the director, and a task never cast reports too.
#[test]
fn reviewer_for_routes_task_notices() {
    let mut t = task("t1");
    t.cast.as_mut().unwrap().by = "producer".into();
    assert_eq!(notices::reviewer_for(&t), "producer");
    for by in ["director", "user", ""] {
        t.cast.as_mut().unwrap().by = by.into();
        assert_eq!(notices::reviewer_for(&t), "director", "{by}");
    }
    t.cast = None;
    assert_eq!(notices::reviewer_for(&t), "director");
}

/// A light-path task — cast by the producer — routes its delivery
/// notice to the producer.
#[test]
fn a_producer_cast_routes_the_delivery_notice() {
    let mut state = StudioState::default();
    let mut t = task("t1");
    t.cast.as_mut().unwrap().by = "producer".into();
    t.casts[0].by = "producer".into();
    t.deliveries.push(DeliveryRecord {
        n: 1,
        actor: actor(),
        commits: "a..b".into(),
        report: "reports/9-t1-d1-report.md".into(),
        requirement_version: 1,
        checks: Vec::new(),
        usage: None,
        by: "actor-t1-c1".into(),
        candidate: Some("alice".into()),
        evidence_artifacts: Vec::new(),
        evidence_paths: Vec::new(),
        seq: 9,
        ts_ms: 0,
    });
    t.state_changes.push(StateChangeRecord {
        state: TaskStateChange::Blocked,
        reason: "needs an answer".into(),
        by: "actor".into(),
        resumed_to: None,
        seq: 13,
        ts_ms: 0,
    });
    state.tasks.insert("t1".into(), t);
    let owed = notices::owed(&state, dir());
    assert_eq!(owed.len(), 2);
    assert!(owed.iter().all(|n| n.to == "producer"), "{owed:?}");
}
