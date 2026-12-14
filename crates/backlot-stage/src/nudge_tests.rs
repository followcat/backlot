//! The nudge pass: once-ever queueing against the idle clocks and
//! the escalation path — driven against a real ledger so a stage
//! restart's replay is covered too. Neutral data, never a real
//! agent: `Stage::nudge` only reads the maps and appends events.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use backlot_model::event::*;
use backlot_model::state::{RoleLastEvent, apply, replay};
use backlot_model::summary::Work;
use backlot_model::testkit::*;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::daemon::Stage;
use crate::nudge::{self, Move};
use crate::reasons;
use crate::reconcile::LiveTerminal;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-nudge-test")
}

/// `hello`, then silence: the nudge pass makes no terminal calls.
async fn serve(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    let reply = serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0",
            "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": [], "features": [],
        }
    }))
    .unwrap();
    write.write_all(reply.as_bytes()).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(_)) = reader.read_frame().await {}
}

async fn new_stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move { serve(core_side).await });
    let (read, write) = tokio::io::split(client_side);
    Stage::for_test(
        Client::open(Box::pin(read), Box::pin(write), None)
            .await
            .unwrap(),
    )
}

/// Append one event to `dir`'s ledger and return it stamped.
fn record(dir: &Path, role: &str, kind: EventKind) -> backlot_model::Event {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap()
}

fn role_started(role: &str, terminal: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(terminal.into()),
        actor: Some(actor("x")),
        session_id: None,
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

fn plan_request() -> EventKind {
    EventKind::MessageQueued {
        to: "writer".into(),
        file: None,
        purpose: Some("plan".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    }
}

fn publish(kind: PlanKind, seq: u64) -> EventKind {
    EventKind::PlanPublished {
        plan_kind: kind,
        file: format!("plan/{seq}-doc.md"),
        requirement_version: 1,
    }
}

fn req_v1() -> EventKind {
    EventKind::ReqVersion {
        version: 1,
        file: "req/v1.md".into(),
        summary: "first".into(),
    }
}

/// A `LiveTerminal` whose name is the studio's own for `role` — the
/// fixed-role name shape `terminal_name` builds.
fn term(studio: &str, role: &str) -> LiveTerminal {
    LiveTerminal {
        name: format!("bl-{studio}-{role}"),
        address: "t1".into(),
        argv: Vec::new(),
        cwd: String::new(),
        labels: BTreeMap::new(),
        ..Default::default()
    }
}

/// Mark `(studio, role)`'s latest work sample.
fn work(stage: &Stage, studio: &str, role: &str, w: Work) {
    stage
        .work
        .borrow_mut()
        .insert((studio.into(), role.into()), w);
}

/// The `message.queued` events the ledger holds for `purpose`.
fn queued(dir: &Path, purpose: &str) -> Vec<backlot_model::Event> {
    store::load_events(dir)
        .unwrap()
        .0
        .into_iter()
        .filter(|e| {
            matches!(&e.kind, EventKind::MessageQueued { purpose: p, .. } if p.as_deref() == Some(purpose))
        })
        .collect()
}

fn attentions(dir: &Path) -> Vec<backlot_model::state::Attention> {
    store::load_state(dir).unwrap().attention
}

fn open_attentions(dir: &Path) -> Vec<backlot_model::state::Attention> {
    store::load_state(dir)
        .unwrap()
        .open_attention()
        .cloned()
        .collect()
}

/// The ts `plan` sees for "now": the ledger's latest event time —
/// `store::append` stamps real time, so the tests count from it.
fn now(dir: &Path) -> u64 {
    store::load_events(dir)
        .unwrap()
        .0
        .iter()
        .map(|e| e.ts_ms)
        .max()
        .unwrap()
}

/// Plan published and answered — `dispatch` is the producer's step.
#[tokio::test]
async fn the_idle_producer_is_nudged_once() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    // The producer is up before the work it answers — a step owed it
    // ages from its latest start, so the start comes first here.
    record(
        &dir,
        "stage",
        role_started("producer", "bl-acme-shop-producer"),
    );
    record(&dir, "producer", plan_request());
    record(&dir, "writer", publish(PlanKind::Plan, 4));
    let last = record(&dir, "writer", publish(PlanKind::Acceptance, 5));
    let t0 = last.ts_ms;

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "producer")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "producer", Work::Waiting);

    // The stretch starts on the first idle sighting — nothing yet.
    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    assert!(queued(&dir, "nudge").is_empty());
    // Inside the limit: still nothing.
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 179_000)
        .unwrap();
    assert!(queued(&dir, "nudge").is_empty());
    // Past `nudge_after_s`: one nudge to the producer, keyed on the
    // step's seq — the acceptance publish that completed the pair.
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 180_000)
        .unwrap();
    let nudges = queued(&dir, "nudge");
    assert_eq!(nudges.len(), 1);
    match &nudges[0].kind {
        EventKind::MessageQueued {
            to,
            file,
            source_seq,
            ..
        } => {
            assert_eq!(to, "producer");
            assert_eq!(*source_seq, Some(last.seq));
            assert!(dir.join(file.as_ref().unwrap()).is_file());
        }
        other => panic!("wrong event: {other:?}"),
    }
    let body =
        fs::read_to_string(dir.join("messages").join(format!("{}-nudge.md", last.seq))).unwrap();
    assert!(body.contains("dispatch"), "{body}");
    assert!(body.contains("backlot dispatch"), "{body}");
    assert!(body.contains("backlot tell"), "{body}");
    assert!(
        !body.contains(crate::wake_digest::HEADER_PREFIX),
        "the queued nudge file stays free of stale queue-time deltas: {body}"
    );

    // The queued nudge keeps it off the idle list — and the dedup
    // says never again — so a later pass adds nothing.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 900_000)
        .unwrap();
    assert_eq!(queued(&dir, "nudge").len(), 1);
}

/// Working is not idle; queued mail is not idle. Each blocks the
/// nudge — and resets the stretch — until the owner is plainly
/// waiting again for the full limit.
#[tokio::test]
async fn working_or_busy_owners_are_never_nudged() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    // The producer is up before the work it answers — a step owed it
    // ages from its latest start, so the start comes first here.
    record(
        &dir,
        "stage",
        role_started("producer", "bl-acme-shop-producer"),
    );
    record(&dir, "producer", plan_request());
    record(&dir, "writer", publish(PlanKind::Plan, 4));
    let last = record(&dir, "writer", publish(PlanKind::Acceptance, 5));
    let t0 = last.ts_ms;

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "producer")];
    let state = store::load_state(&dir).unwrap();

    // Working: past the limit and still no nudge, and the stretch
    // does not start — the clock needs a fresh full run after.
    work(&stage, "acme-shop", "producer", Work::Working);
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 500_000)
        .unwrap();
    assert!(queued(&dir, "nudge").is_empty());
    work(&stage, "acme-shop", "producer", Work::Waiting);
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 600_000)
        .unwrap();
    assert!(queued(&dir, "nudge").is_empty(), "the stretch restarted");

    // An undelivered message queued to it: not idle — even with the
    // stretch long past the limit, no nudge.
    record(
        &dir,
        "stage",
        EventKind::MessageQueued {
            to: "producer".into(),
            file: Some("messages/9-note.md".into()),
            purpose: None,
            source_seq: Some(9),
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 990_000)
        .unwrap();
    assert!(queued(&dir, "nudge").is_empty());
}

/// A restart loses the in-memory stretches, so the idle clock starts
/// over — but a nudge already in the ledger can never repeat, and
/// its delivered clock keeps escalation honest.
#[tokio::test]
async fn a_restart_restarts_the_stretch_but_never_the_nudge() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    // The producer is up before the work it answers — a step owed it
    // ages from its latest start, so the start comes first here.
    record(
        &dir,
        "stage",
        role_started("producer", "bl-acme-shop-producer"),
    );
    record(&dir, "producer", plan_request());
    record(&dir, "writer", publish(PlanKind::Plan, 4));
    let last = record(&dir, "writer", publish(PlanKind::Acceptance, 5));
    let t0 = last.ts_ms;

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "producer")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "producer", Work::Waiting);
    // First sighting starts the stretch; the limit later, the nudge.
    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 190_000)
        .unwrap();
    assert_eq!(queued(&dir, "nudge").len(), 1);
    // Deliver it so the ledger's nudge is past.
    let nudge_seq = queued(&dir, "nudge")[0].seq;
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered { target: nudge_seq },
    );

    // A new stage on the same ledger: the delivered nudge is
    // replayed, so even a long-idle stretch queues nothing — and a
    // fresh stage's stretch starts at its first sighting.
    let stage = new_stage().await;
    work(&stage, "acme-shop", "producer", Work::Waiting);
    let state = store::load_state(&dir).unwrap();
    let delivered_at = state
        .messages
        .iter()
        .find(|m| m.seq == nudge_seq)
        .unwrap()
        .delivered_ms
        .unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 500_000)
        .unwrap();
    assert_eq!(queued(&dir, "nudge").len(), 1);
    // It escalates instead: still owed, still idle, past the limit.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 600_000)
        .unwrap();
    let open: Vec<_> = attentions(&dir)
        .into_iter()
        .filter(|a| a.open && a.reason == reasons::OWED)
        .collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].role, "producer");
    assert!(open[0].detail.contains("dispatch"), "{}", open[0].detail);
}

/// The director case (S9a): every task accepted, no node report —
/// the director is nudged, then the `owed` attention raises after
/// `escalate_after_s`, the producer gets its `owed` notice, and the
/// attention clears once the report lands.
#[tokio::test]
async fn the_still_idle_director_escalates_then_clears() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    record(
        &dir,
        "stage",
        role_started("director", "bl-acme-shop-director"),
    );
    record(&dir, "director", task_created("t1", "feature", 1));
    record(&dir, "director", cast("t1", "actor-a", "a"));
    record(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));
    let closed = record(
        &dir,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    );
    let t0 = closed.ts_ms;

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "director")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "director", Work::Waiting);

    // First sighting starts the stretch; the limit later, the nudge.
    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 190_000)
        .unwrap();
    let nudges = queued(&dir, "nudge");
    assert_eq!(nudges.len(), 1);
    match &nudges[0].kind {
        EventKind::MessageQueued { to, source_seq, .. } => {
            assert_eq!(to, "director");
            assert_eq!(*source_seq, Some(closed.seq), "keyed on the closing event");
        }
        other => panic!("wrong event: {other:?}"),
    }
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered {
            target: nudges[0].seq,
        },
    );
    let delivered_at = now(&dir);

    // Still inside the escalate window: no attention.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 599_000)
        .unwrap();
    assert!(attentions(&dir).iter().all(|a| a.reason != reasons::OWED));

    // Past it, still owed and still idle: the `owed` attention
    // raises on the director — and the producer's `owed` notice is
    // owed by that raise.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 600_000)
        .unwrap();
    let open: Vec<_> = attentions(&dir)
        .into_iter()
        .filter(|a| a.open && a.reason == reasons::OWED)
        .collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].role, "director");
    let state = store::load_state(&dir).unwrap();
    let owed = crate::notices::owed(&state, &dir);
    assert!(
        owed.iter().any(|n| n.label == "owed" && n.to == "producer"),
        "{owed:?}"
    );
    // A second pass while the attention stands raises nothing new.
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 900_000)
        .unwrap();
    assert_eq!(
        attentions(&dir)
            .iter()
            .filter(|a| a.reason == reasons::OWED)
            .count(),
        1
    );

    // The director's report lands: the step resolves, the attention
    // clears with `done`.
    record(
        &dir,
        "director",
        EventKind::ReportSent {
            to: "producer".into(),
            node: "integration".into(),
            file: "reports/d.md".into(),
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 901_000)
        .unwrap();
    assert!(attentions(&dir).iter().all(|a| !a.open));
    let events = store::load_events(&dir).unwrap();
    assert!(events.0.iter().any(|e| matches!(
        &e.kind,
        EventKind::AttentionCleared { reason, .. } if reason.as_deref() == Some("done")
    )));
}

/// The `owed` attention ties to the step it escalated, not the
/// role: once `tasks` is answered the attention clears even though
/// the director already owes `cast t1` — which then earns its own
/// nudge, its own escalation, a detail that names it.
#[tokio::test]
async fn the_owed_attention_follows_its_step_not_the_role() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    record(
        &dir,
        "stage",
        role_started("director", "bl-acme-shop-director"),
    );
    record(&dir, "producer", plan_request());
    record(&dir, "writer", publish(PlanKind::Plan, 4));
    record(&dir, "writer", publish(PlanKind::Acceptance, 5));
    let dispatched = record(
        &dir,
        "producer",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/6-dispatch.md".into()),
            purpose: Some("dispatch".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered {
            target: dispatched.seq,
        },
    );

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "director")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "director", Work::Waiting);
    let t0 = now(&dir);

    // `tasks` owed: past the idle limit the nudge queues, and the
    // escalate window runs from its delivery.
    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 190_000)
        .unwrap();
    let nudge_seq = queued(&dir, "nudge")[0].seq;
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered { target: nudge_seq },
    );
    let delivered_at = now(&dir);
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 600_000)
        .unwrap();
    let open: Vec<_> = attentions(&dir)
        .into_iter()
        .filter(|a| a.open && a.reason == reasons::OWED)
        .collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].detail.contains("tasks"), "{}", open[0].detail);

    // `task new` answers `tasks` — but leaves `cast t1` owed and
    // unnudged: the answered step's attention clears anyway.
    let created = record(&dir, "director", task_created("t1", "feature", 1));
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, created.ts_ms)
        .unwrap();
    let owed: Vec<_> = attentions(&dir)
        .into_iter()
        .filter(|a| a.reason == reasons::OWED)
        .collect();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert!(!owed[0].open, "the answered step's attention clears");

    // `cast t1` runs its own course: its own nudge after the limit,
    // keyed on the task creation, then its own escalation.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, created.ts_ms + 190_000)
        .unwrap();
    let nudges = queued(&dir, "nudge");
    assert_eq!(nudges.len(), 2, "{nudges:?}");
    match &nudges[1].kind {
        EventKind::MessageQueued { to, source_seq, .. } => {
            assert_eq!(to, "director");
            assert_eq!(*source_seq, Some(created.seq));
        }
        other => panic!("wrong event: {other:?}"),
    }
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered {
            target: nudges[1].seq,
        },
    );
    let delivered_at = now(&dir);
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, delivered_at + 600_000)
        .unwrap();
    let open: Vec<_> = attentions(&dir)
        .into_iter()
        .filter(|a| a.open && a.reason == reasons::OWED)
        .collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].role, "director");
    assert!(open[0].detail.contains("cast t1"), "{}", open[0].detail);
}

/// A dropped message is not pending for the idle rule: `queued_for`
/// reads only what the outbox would send, so a role whose queued
/// notice was dropped reads idle again.
#[test]
fn a_dropped_message_does_not_count_as_queued() {
    let mut state = base_state();
    apply(
        &mut state,
        &ev(
            4,
            "stage",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/3-attention.md".into()),
                purpose: None,
                source_seq: Some(3),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    assert!(
        nudge::queued_for(&state, "director"),
        "a queued item counts"
    );
    apply(
        &mut state,
        &ev(
            5,
            "stage",
            EventKind::MessageDropped {
                target: 4,
                reason: "attention cleared".into(),
            },
        ),
    );
    assert!(
        !nudge::queued_for(&state, "director"),
        "a dropped one does not"
    );
}

/// A nudge and an ordinary notice share a `source_seq` without
/// suppressing each other: the delivered-task step's key is the
/// delivery's seq — the same seq the delivery notice claims.
#[test]
fn a_nudge_and_a_notice_share_a_source_seq() {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
    ]);

    // The delivery notice queued first does not stop the nudge.
    let mut state = replay(&events);
    apply(
        &mut state,
        &ev(
            6,
            "stage",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/5-delivered.md".into()),
                purpose: None,
                source_seq: Some(5),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    let wanted = BTreeSet::new();
    let moves = nudge::plan(&state, &wanted, |_| Some(0), |_| None, |_| None, 10_000_000);
    assert!(
        matches!(moves.as_slice(), [Move::Nudge { step }] if step.key == 5),
        "{moves:?}"
    );

    // And the nudge queued first does not stop the delivery notice.
    let mut state = replay(&events);
    apply(
        &mut state,
        &ev(
            6,
            "stage",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/5-nudge.md".into()),
                purpose: Some("nudge".into()),
                source_seq: Some(5),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    let owed = crate::notices::owed(&state, Path::new("/state/acme-shop"));
    assert!(
        owed.iter()
            .any(|n| n.source_seq == 5 && n.label == "delivered"),
        "{owed:?}"
    );
}

/// A step the user owes is shown by `next_steps` and pushed to no
/// one — never nudged, never escalated, never attention-worthy.
#[test]
fn the_users_step_is_never_pushed() {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
        ev(6, "director", reviewed("t1", 1, Verdict::Accepted, vec![])),
        ev(
            7,
            "director",
            EventKind::ReportSent {
                to: "producer".into(),
                node: "integration".into(),
                file: "reports/r.md".into(),
            },
        ),
        ev(8, "stage", EventKind::MessageDelivered { target: 7 }),
        ev(
            9,
            "producer",
            EventKind::ReportSent {
                to: "user".into(),
                node: "integration".into(),
                file: "reports/r.md".into(),
            },
        ),
        // The producer already wrote its retro, so the only step left
        // is the person's finish.
        ev(
            10,
            "producer",
            EventKind::ReportSent {
                to: "user".into(),
                node: "retro".into(),
                file: "reports/retro.md".into(),
            },
        ),
    ]);
    let state = replay(&events);
    let wanted = BTreeSet::new();
    let moves = nudge::plan(&state, &wanted, |_| Some(0), |_| None, |_| None, 10_000_000);
    assert!(moves.is_empty(), "{moves:?}");
}

/// A running `t1` under `actor-t1-c1` — the actor owes `deliver t1`,
/// keyed on the cast at seq 4. `role_started` at seq 5 (live, no
/// terminal) floors the step's age at 5 000.
fn running_delivery() -> (backlot_model::state::StudioState, u64) {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "stage", role_started("actor-t1-c1", "bl-acme-shop-t1")),
    ]);
    (replay(&events), 4)
}

/// Queue a `nudge` for step `key` to `to` at the next seq, returning
/// that seq — the delivery target.
fn queue_nudge(
    state: &mut backlot_model::state::StudioState,
    to: &str,
    key: u64,
    file: &str,
) -> u64 {
    let seq = state.last_seq + 1;
    apply(
        state,
        &ev(
            seq,
            "stage",
            EventKind::MessageQueued {
                to: to.into(),
                file: Some(file.into()),
                purpose: Some("nudge".into()),
                source_seq: Some(key),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    seq
}

/// The actor's first nudge names the task and says keep working until
/// `deliver`; a `role.progress` reply alone does not postpone the
/// second nudge, which lands once the idle stretch passes
/// `nudge_after_s` again. The `owed` escalation still ignores a bare
/// progress write.
#[test]
fn a_progress_only_reply_earns_the_second_nudge_and_no_delay() {
    let (mut state, key) = running_delivery();
    let wanted: BTreeSet<String> = BTreeSet::from(["actor-t1-c1".to_string()]);

    // The first nudge lands once the idle limit passes (idle from
    // 5 000, the role's start).
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(5_000),
            |_| None,
            |_| None,
            184_999
        )
        .is_empty(),
        "inside the limit"
    );
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(5_000),
        |_| None,
        |_| None,
        185_000,
    );
    let Move::Nudge { step } = &moves[0] else {
        panic!("{moves:?}")
    };
    assert_eq!(step.key, key);
    let body = nudge::nudge_body(&state, step);
    assert!(body.contains("t1"), "{body}");
    assert!(body.contains("backlot deliver --task t1"), "{body}");
    assert!(body.contains("Keep working"), "{body}");
    assert!(body.contains("backlot progress"), "{body}");
    assert!(body.contains("backlot tell director --file"), "{body}");
    assert!(
        !body.contains(crate::wake_digest::HEADER_PREFIX),
        "the nudge body omits queue-time delta so deliver attaches a fresh one: {body}"
    );

    // The nudge is delivered, then the actor answers with one progress
    // line and sits idle again from 8 000.
    let nudge = queue_nudge(&mut state, "actor-t1-c1", key, "messages/4-nudge.md");
    apply(
        &mut state,
        &ev(7, "stage", EventKind::MessageDelivered { target: nudge }),
    );
    apply(
        &mut state,
        &ev(
            8,
            "actor-t1-c1",
            EventKind::RoleProgress {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                text: "checking the branch".into(),
                progress_kind: Default::default(),
            },
        ),
    );
    // No second nudge while the fresh idle stretch is under the limit.
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(8_000),
            |_| None,
            |_| None,
            187_999
        )
        .is_empty(),
        "inside the second limit"
    );
    // Past it: the firmer second nudge for the same step.
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(8_000),
        |_| None,
        |_| None,
        188_000,
    );
    let Move::NudgeAgain { step } = &moves[0] else {
        panic!("{moves:?}")
    };
    assert_eq!(step.key, key);
    let body = nudge::nudge_body_second(&state, step);
    assert!(body.contains("do not end the turn"), "{body}");
    assert!(!body.contains("<role>"), "names who to tell: {body}");
    assert!(
        !body.contains(crate::wake_digest::HEADER_PREFIX),
        "the second nudge body omits queue-time delta: {body}"
    );

    // Deliver the second nudge. Never a third: the idle stretch is
    // long past, and nothing but progress landed.
    let second = queue_nudge(&mut state, "actor-t1-c1", key, "messages/9-again.md");
    apply(
        &mut state,
        &ev(10, "stage", EventKind::MessageDelivered { target: second }),
    );
    assert!(
        !nudge::plan(
            &state,
            &wanted,
            |_| Some(8_000),
            |_| None,
            |_| None,
            5_000_000
        )
        .iter()
        .any(|m| matches!(m, Move::NudgeAgain { .. })),
        "no third nudge"
    );
    // And a progress write alone never postponed `owed`: a full
    // escalation window past the last delivery still escalates.
    let raised = nudge::plan(
        &state,
        &wanted,
        |_| Some(8_000),
        |_| None,
        |_| None,
        600_000 + 10_000,
    );
    assert!(
        raised.iter().any(|m| matches!(m, Move::Raise { .. })),
        "{raised:?}"
    );
}

/// A real ledger write — any non-progress event — or a work-area move
/// since the first delivery counts: no second nudge, and `owed` waits
/// its window from that activity.
#[test]
fn a_commit_or_a_work_area_move_is_activity() {
    let key = 4;
    let wanted: BTreeSet<String> = BTreeSet::from(["actor-t1-c1".to_string()]);
    // A tell to the director: the actor's own ledger write, not
    // progress, that leaves the deliver step owed.
    let tell = || EventKind::MessageQueued {
        to: "director".into(),
        file: Some("messages/7-ask.md".into()),
        purpose: None,
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    };

    for activity in ["ledger", "work-area"] {
        let (mut state, _) = running_delivery();
        let nudge = queue_nudge(&mut state, "actor-t1-c1", key, "messages/4-nudge.md");
        apply(
            &mut state,
            &ev(7, "stage", EventKind::MessageDelivered { target: nudge }),
        );
        if activity == "ledger" {
            apply(&mut state, &ev(8, "actor-t1-c1", tell()));
        }
        let moved =
            |role: &str| (activity == "work-area" && role == "actor-t1-c1").then_some(7_500);
        // Idle a long stretch: no second nudge, because work landed.
        let moves = nudge::plan(&state, &wanted, |_| Some(8_000), moved, |_| None, 900_000);
        assert!(
            !moves.iter().any(|m| matches!(m, Move::NudgeAgain { .. })),
            "{activity}: {moves:?}"
        );
        // And a full escalation window past the first delivery finds
        // the actor active, so no raise: for the ledger write the clock
        // runs from it, for the work-area move from the probe.
        let moves = nudge::plan(&state, &wanted, |_| Some(8_000), moved, |_| None, 607_000);
        assert!(
            !moves.iter().any(|m| matches!(m, Move::Raise { .. })),
            "{activity}: {moves:?}"
        );
    }
}

/// Every other step keeps one nudge ever — a delivered producer
/// nudge never earns a second, whatever the idle stretch.
#[test]
fn a_non_actor_step_still_gets_one_nudge() {
    let mut events = base_events();
    events.push(ev(3, "producer", plan_request()));
    events.extend([
        ev(4, "writer", publish(PlanKind::Plan, 4)),
        ev(5, "writer", publish(PlanKind::Acceptance, 5)),
    ]);
    let mut state = replay(&events);
    let wanted: BTreeSet<String> = BTreeSet::from(["producer".to_string()]);
    // The dispatch step, keyed on the closing publish at seq 5.
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(5_000),
        |_| None,
        |_| None,
        200_000,
    );
    assert!(
        moves.iter().any(
            |m| matches!(m, Move::Nudge { step } if step.owner == "producer" && step.key == 5)
        ),
        "{moves:?}"
    );
    let nudge = queue_nudge(&mut state, "producer", 5, "messages/5-nudge.md");
    apply(
        &mut state,
        &ev(7, "stage", EventKind::MessageDelivered { target: nudge }),
    );
    assert!(
        !nudge::plan(
            &state,
            &wanted,
            |_| Some(6_000),
            |_| None,
            |_| None,
            10_000_000
        )
        .iter()
        .any(|m| matches!(m, Move::NudgeAgain { .. })),
        "one nudge ever for a non-actor step"
    );
}

#[path = "nudge_stale_tests.rs"]
mod stale;

/// A blocked `t1` whose reviewer is the director: `unblock t1` is
/// owed from the blocked review at seq 6.
fn blocked_unblock_events() -> Vec<backlot_model::Event> {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
        ev(6, "director", reviewed("t1", 1, Verdict::Blocked, vec![])),
    ]);
    events
}

fn ask_user(seq: u64, role: &str) -> backlot_model::Event {
    ev(
        seq,
        role,
        EventKind::MessageQueued {
            to: "user".into(),
            file: Some(format!("messages/{seq}-ask.md")),
            purpose: Some("ask".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

fn push_moves(moves: &[Move]) -> Vec<&Move> {
    moves
        .iter()
        .filter(|m| {
            matches!(
                m,
                Move::Nudge { .. } | Move::NudgeAgain { .. } | Move::Raise { .. }
            )
        })
        .collect()
}

/// A producer's open ask holds the director's `unblock t1`: the
/// person owes the answer, so the stage sends no nudge and raises no
/// `owed` attention even past the escalation window.
#[test]
fn a_producers_open_ask_holds_the_directors_owed_step() {
    let mut events = blocked_unblock_events();
    events.push(ask_user(7, "producer"));
    let state = replay(&events);
    let wanted = BTreeSet::from(["director".to_string()]);
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        1_000_000,
    );
    assert!(push_moves(&moves).is_empty(), "{moves:?}");
}

/// The director's own open ask holds its owed step the same way.
#[test]
fn the_directors_own_open_ask_holds_its_owed_step() {
    let mut events = blocked_unblock_events();
    events.push(ask_user(7, "director"));
    let state = replay(&events);
    let wanted = BTreeSet::from(["director".to_string()]);
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        1_000_000,
    );
    assert!(push_moves(&moves).is_empty(), "{moves:?}");
}

/// An ask that was already open before a step came due does not hold
/// that later step: the director asked the person something, then a
/// delivery arrived, and the review it owes is still nudged.
#[test]
fn an_older_open_ask_does_not_hold_a_step_owed_later() {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ask_user(5, "director"),
        ev(6, "actor-t1-c1", delivered("t1", 1, "a", 1)),
    ]);
    let state = replay(&events);
    let wanted = BTreeSet::from(["director".to_string()]);
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        1_000_000,
    );
    assert!(
        moves.iter().any(
            |m| matches!(m, Move::Nudge { step } if step.owner == "director" && step.key == 6)
        ),
        "{moves:?}"
    );
}

/// An `owed` attention that already stands when the producer's ask
/// opens clears as `waiting on the user`, not as role activity.
#[test]
fn an_open_owed_attention_clears_when_the_producers_ask_opens() {
    let mut state = replay(&blocked_unblock_events());
    let nudge = queue_nudge(&mut state, "director", 6, "messages/6-nudge.md");
    apply(
        &mut state,
        &ev(8, "stage", EventKind::MessageDelivered { target: nudge }),
    );
    apply(
        &mut state,
        &ev(
            9,
            "stage",
            EventKind::AttentionRaised {
                role: "director".into(),
                reason: reasons::OWED.into(),
                detail: "unblock t1 still owed: backlot task resume --task t1 --reason <r>".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        ),
    );
    apply(&mut state, &ask_user(10, "producer"));
    let wanted = BTreeSet::from(["director".to_string()]);
    let moves = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        1_000_000,
    );
    assert!(
        moves.iter().any(
            |m| matches!(m, Move::Clear { seq: 9, reason } if *reason == "waiting on the user")
        ),
        "{moves:?}"
    );
}

/// Once the person answers the producer's ask, the first nudge's
/// clock starts at that answer — not at the blocked review that made
/// the step owed.
#[test]
fn the_first_nudge_after_an_answer_waits_nudge_after_from_the_answer() {
    let mut events = blocked_unblock_events();
    events.push(ask_user(7, "producer"));
    events.push(ev(
        8,
        "user",
        EventKind::MessageQueued {
            to: "producer".into(),
            file: Some("messages/8-answer.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    let state = replay(&events);
    let wanted = BTreeSet::from(["director".to_string()]);
    let before = nudge::plan(&state, &wanted, |_| Some(0), |_| None, |_| None, 187_999);
    assert!(push_moves(&before).is_empty(), "before: {before:?}");
    let at = nudge::plan(&state, &wanted, |_| Some(0), |_| None, |_| None, 188_000);
    assert!(
        at.iter()
            .any(|m| matches!(m, Move::Nudge { step } if step.label == "unblock t1")),
        "at: {at:?}"
    );
}

/// Guard: with no ask at all the same step keeps the existing first
/// nudge and escalation behavior.
#[test]
fn without_an_ask_the_owed_step_still_nudges_and_escalates() {
    let mut state = replay(&blocked_unblock_events());
    let wanted = BTreeSet::from(["director".to_string()]);
    let first = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        186_000,
    );
    assert!(
        first
            .iter()
            .any(|m| matches!(m, Move::Nudge { step } if step.label == "unblock t1")),
        "{first:?}"
    );
    let nudge = queue_nudge(&mut state, "director", 6, "messages/6-nudge.md");
    apply(
        &mut state,
        &ev(8, "stage", EventKind::MessageDelivered { target: nudge }),
    );
    let later = nudge::plan(
        &state,
        &wanted,
        |_| Some(6_000),
        |_| None,
        |_| None,
        608_000,
    );
    assert!(
        later
            .iter()
            .any(|m| matches!(m, Move::Raise { role, .. } if role == "director")),
        "{later:?}"
    );
}

/// A studio ready to finish: every task accepted, the director's node
/// report and the producer's ready report both recorded. With
/// `retro`, the producer's node-`retro` report comes first. Answers
/// the ready report event (so its seq/ts anchor the reminder).
fn ready_studio(dir: &Path, retro: bool) -> backlot_model::Event {
    record(dir, "user", studio_kind());
    record(dir, "producer", req_v1());
    record(
        dir,
        "stage",
        role_started("producer", "bl-acme-shop-producer"),
    );
    record(
        dir,
        "stage",
        role_started("director", "bl-acme-shop-director"),
    );
    record(dir, "director", task_created("t1", "feature", 1));
    record(dir, "director", cast("t1", "actor-a", "a"));
    record(dir, "actor-t1-c1", delivered("t1", 1, "a", 1));
    record(
        dir,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    );
    let integration = record(
        dir,
        "director",
        EventKind::ReportSent {
            to: "producer".into(),
            node: "integration".into(),
            file: "reports/integration.md".into(),
        },
    );
    record(
        dir,
        "stage",
        EventKind::MessageDelivered {
            target: integration.seq,
        },
    );
    if retro {
        record(
            dir,
            "producer",
            EventKind::ReportSent {
                to: "user".into(),
                node: "retro".into(),
                file: "reports/retro.md".into(),
            },
        );
    }
    record(
        dir,
        "producer",
        EventKind::ReportSent {
            to: "user".into(),
            node: "ready".into(),
            file: "reports/ready.md".into(),
        },
    )
}

/// A ready studio with no retro report earns the producer exactly one
/// gentle nudge naming `report --node retro`; it never gates the
/// person's finish.
#[tokio::test]
async fn a_ready_studio_without_a_retro_reminds_the_producer_once() {
    let dir = tmp();
    let ready = ready_studio(&dir, false);
    let stage = new_stage().await;
    let live = vec![term("acme-shop", "producer")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "producer", Work::Waiting);
    let t0 = ready.ts_ms;

    // First sighting starts the stretch; past the limit, one nudge.
    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 190_000)
        .unwrap();
    let nudges = queued(&dir, "nudge");
    assert_eq!(nudges.len(), 1, "{nudges:?}");
    match &nudges[0].kind {
        EventKind::MessageQueued { to, source_seq, .. } => {
            assert_eq!(to, "producer");
            assert_eq!(*source_seq, Some(ready.seq), "keyed on the ready report");
        }
        other => panic!("wrong event: {other:?}"),
    }
    let body =
        fs::read_to_string(dir.join("messages").join(format!("{}-nudge.md", ready.seq))).unwrap();
    assert!(body.contains("retro"), "{body}");
    assert!(body.contains("backlot report --node retro"), "{body}");

    // Never a second one.
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 900_000)
        .unwrap();
    assert_eq!(queued(&dir, "nudge").len(), 1);
}

/// Once a node-`retro` report exists, the ready studio owes the
/// producer no reminder.
#[tokio::test]
async fn a_retro_report_silences_the_reminder() {
    let dir = tmp();
    ready_studio(&dir, true);
    let stage = new_stage().await;
    let live = vec![term("acme-shop", "producer")];
    let state = store::load_state(&dir).unwrap();
    work(&stage, "acme-shop", "producer", Work::Waiting);
    let t0 = now(&dir);

    stage.nudge("acme-shop", &dir, &state, &live, t0).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, t0 + 190_000)
        .unwrap();
    assert!(queued(&dir, "nudge").is_empty());
}

fn ev_at(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> backlot_model::Event {
    let mut e = ev(seq, role, kind);
    e.ts_ms = ts_ms;
    e
}

#[tokio::test]
async fn job_progress_clears_owed_and_delays_delivery_nudge_and_raise() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    record(&dir, "director", task_created("t1", "feature", 1));
    let cast_ev = record(&dir, "director", cast("t1", "actor-a", "a"));
    record(
        &dir,
        "stage",
        role_started("actor-t1-c1", "bl-acme-shop-t1"),
    );
    let nq = record(
        &dir,
        "stage",
        EventKind::MessageQueued {
            to: "actor-t1-c1".into(),
            file: Some("messages/4-nudge.md".into()),
            purpose: Some("nudge".into()),
            source_seq: Some(cast_ev.seq),
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered { target: nq.seq },
    );
    record(
        &dir,
        "stage",
        EventKind::AttentionRaised {
            role: "actor-t1-c1".into(),
            reason: reasons::OWED.into(),
            detail: "deliver task t1 (feature)".into(),
            needs_user: true,
            account: None,
            reset_at_ms: None,
        },
    );

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "actor-t1-c1")];
    work(&stage, "acme-shop", "actor-t1-c1", Work::Waiting);

    // Bare progress from an idle actor does not clear `owed`.
    record(
        &dir,
        "actor-t1-c1",
        EventKind::RoleProgress {
            role: "actor-t1-c1".into(),
            task: Some("t1".into()),
            text: "waiting on runner".into(),
            progress_kind: Default::default(),
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, now(&dir) + 1_000)
        .unwrap();
    assert_eq!(open_attentions(&dir).len(), 1);

    // A `job:` progress line clears `owed` with `ROLE_ACTIVE`.
    record(
        &dir,
        "actor-t1-c1",
        EventKind::RoleProgress {
            role: "actor-t1-c1".into(),
            task: Some("t1".into()),
            text: "job: full parity suite, 120/400".into(),
            progress_kind: Default::default(),
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, now(&dir) + 2_000)
        .unwrap();
    assert!(
        open_attentions(&dir).is_empty(),
        "job: progress clears owed attention"
    );
    let cleared = store::load_events(&dir)
        .unwrap()
        .0
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::AttentionCleared { reason, .. } => reason,
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cleared.last().map(String::as_str), Some(nudge::ROLE_ACTIVE));

    // `job:` progress resets first `Nudge`, cancels `NudgeAgain`,
    // and delays `Raise` until a full escalation window of silence.
    let (mut state, key) = running_delivery();
    let wanted: BTreeSet<String> = BTreeSet::from(["actor-t1-c1".to_string()]);
    apply(
        &mut state,
        &ev_at(
            6,
            100_000,
            "actor-t1-c1",
            EventKind::RoleProgress {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                text: "job: running test suite".into(),
                progress_kind: Default::default(),
            },
        ),
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(5_000),
            |_| None,
            |_| None,
            185_000
        )
        .is_empty(),
        "job: at 100s delays first nudge past 185s"
    );
    assert!(
        matches!(
            nudge::plan(
                &state,
                &wanted,
                |_| Some(5_000),
                |_| None,
                |_| None,
                280_000
            )
            .as_slice(),
            [Move::Nudge { .. }]
        ),
        "nudge fires once 180s pass after job:"
    );

    let n_seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            n_seq,
            280_000,
            "stage",
            EventKind::MessageQueued {
                to: "actor-t1-c1".into(),
                file: Some("messages/4-nudge.md".into()),
                purpose: Some("nudge".into()),
                source_seq: Some(key),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    apply(
        &mut state,
        &ev_at(
            n_seq + 1,
            280_000,
            "stage",
            EventKind::MessageDelivered { target: n_seq },
        ),
    );
    apply(
        &mut state,
        &ev_at(
            n_seq + 2,
            400_000,
            "actor-t1-c1",
            EventKind::RoleProgress {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                text: "job: suite 200/400".into(),
                progress_kind: Default::default(),
            },
        ),
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(281_000),
            |_| None,
            |_| None,
            999_999
        )
        .is_empty(),
        "job: at 400s cancels NudgeAgain and delays Raise until 1_000_000"
    );
    assert!(
        matches!(
            nudge::plan(
                &state,
                &wanted,
                |_| Some(281_000),
                |_| None,
                |_| None,
                1_000_000
            )
            .as_slice(),
            [Move::Raise { role, .. }] if role == "actor-t1-c1"
        ),
        "escalates once job: goes silent for escalate_after_s"
    );
}

#[tokio::test]
async fn working_progress_clears_owed_while_idle_progress_does_not() {
    let dir = tmp();
    record(&dir, "user", studio_kind());
    record(&dir, "producer", req_v1());
    record(&dir, "director", task_created("t1", "feature", 1));
    let cast_ev = record(&dir, "director", cast("t1", "actor-a", "a"));
    record(
        &dir,
        "stage",
        role_started("actor-t1-c1", "bl-acme-shop-t1"),
    );
    let nq = record(
        &dir,
        "stage",
        EventKind::MessageQueued {
            to: "actor-t1-c1".into(),
            file: Some("messages/4-nudge.md".into()),
            purpose: Some("nudge".into()),
            source_seq: Some(cast_ev.seq),
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    record(
        &dir,
        "stage",
        EventKind::MessageDelivered { target: nq.seq },
    );
    record(
        &dir,
        "stage",
        EventKind::AttentionRaised {
            role: "actor-t1-c1".into(),
            reason: reasons::OWED.into(),
            detail: "deliver task t1 (feature)".into(),
            needs_user: true,
            account: None,
            reset_at_ms: None,
        },
    );

    let stage = new_stage().await;
    let live = vec![term("acme-shop", "actor-t1-c1")];

    work(&stage, "acme-shop", "actor-t1-c1", Work::Waiting);
    record(
        &dir,
        "actor-t1-c1",
        EventKind::RoleProgress {
            role: "actor-t1-c1".into(),
            task: Some("t1".into()),
            text: "still waiting".into(),
            progress_kind: Default::default(),
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, now(&dir) + 1_000)
        .unwrap();
    assert_eq!(open_attentions(&dir).len(), 1);

    // Transitioning to `Working` without writing a new line must not
    // promote the stale idle progress line either.
    work(&stage, "acme-shop", "actor-t1-c1", Work::Working);
    stage
        .nudge("acme-shop", &dir, &state, &live, now(&dir) + 2_000)
        .unwrap();
    assert_eq!(open_attentions(&dir).len(), 1);

    // Writing a new bare progress line while `Working` clears `owed`.
    record(
        &dir,
        "actor-t1-c1",
        EventKind::RoleProgress {
            role: "actor-t1-c1".into(),
            task: Some("t1".into()),
            text: "running integration tests".into(),
            progress_kind: Default::default(),
        },
    );
    let state = store::load_state(&dir).unwrap();
    stage
        .nudge("acme-shop", &dir, &state, &live, now(&dir) + 3_000)
        .unwrap();
    assert!(
        open_attentions(&dir).is_empty(),
        "progress written while Working clears owed"
    );
}

#[test]
fn working_progress_closure_controls_nudge_raise_and_clear() {
    let (mut state, key) = running_delivery();
    let wanted: BTreeSet<String> = BTreeSet::from(["actor-t1-c1".to_string()]);
    let wp = |seq: u64, ts_ms: u64| {
        move |role: &str| {
            (role == "actor-t1-c1").then(|| RoleLastEvent {
                seq,
                ts_ms,
                kind: "role.progress".into(),
            })
        }
    };

    // A progress line written while `Working` at 100s postpones first nudge.
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(5_000),
            |_| None,
            wp(6, 100_000),
            185_000
        )
        .is_empty()
    );
    assert!(matches!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(5_000),
            |_| None,
            wp(6, 100_000),
            280_000
        )
        .as_slice(),
        [Move::Nudge { .. }]
    ));

    // After nudge delivered at 280s, a Working progress at 350s cancels
    // `NudgeAgain` and postpones `Raise` until 950s.
    let n_seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            n_seq,
            280_000,
            "stage",
            EventKind::MessageQueued {
                to: "actor-t1-c1".into(),
                file: Some("messages/4-nudge.md".into()),
                purpose: Some("nudge".into()),
                source_seq: Some(key),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    apply(
        &mut state,
        &ev_at(
            n_seq + 1,
            280_000,
            "stage",
            EventKind::MessageDelivered { target: n_seq },
        ),
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(281_000),
            |_| None,
            wp(8, 350_000),
            949_999
        )
        .is_empty()
    );

    // Raise `owed` at seq 9; an older `working_progress` (seq <= 9) does
    // not clear, while a newer one (seq 10) clears `ROLE_ACTIVE`.
    let raise_seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            raise_seq,
            950_000,
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: reasons::OWED.into(),
                detail: "deliver task t1 (feature)".into(),
                needs_user: true,
                account: None,
                reset_at_ms: None,
            },
        ),
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(281_000),
            |_| None,
            wp(raise_seq, 350_000),
            960_000
        )
        .is_empty()
    );
    let cleared = nudge::plan(
        &state,
        &wanted,
        |_| Some(955_000),
        |_| None,
        wp(raise_seq + 1, 955_000),
        960_000,
    );
    assert!(
        matches!(
            cleared.as_slice(),
            [Move::Clear { seq, reason }] if *seq == raise_seq && *reason == nudge::ROLE_ACTIVE
        ),
        "{cleared:?}"
    );
}

#[test]
fn long_job_candidate_nudges_and_escalates_at_10x_floors() {
    let mut events = base_events();
    let mut c_long = candidate("actor-long", "a");
    c_long.long_job = true;
    let c_short = candidate("actor-short", "b");
    if let EventKind::StudioCreated { candidates, .. } = &mut events[0].kind {
        *candidates = vec![c_long, c_short];
    }
    events.extend([
        ev(4, "director", cast("t1", "actor-long", "a")),
        ev(5, "stage", role_started("actor-t1-c1", "bl-acme-shop-t1")),
        ev(6, "director", task_created("t2", "feature", 1)),
        ev(7, "director", cast("t2", "actor-short", "b")),
        ev(8, "stage", role_started("actor-t2-c1", "bl-acme-shop-t2")),
    ]);
    let mut state = replay(&events);
    let wanted = BTreeSet::from(["actor-t1-c1".to_string(), "actor-t2-c1".to_string()]);

    // Base defaults: `nudge_after_s = 180`, `escalate_after_s = 600`.
    // At 185s: only `actor-t2-c1` (`long_job = false`) gets `Nudge`.
    let m1 = nudge::plan(
        &state,
        &wanted,
        |_| Some(8_000),
        |_| None,
        |_| None,
        188_000,
    );
    assert!(
        matches!(
            m1.as_slice(),
            [Move::Nudge { step }] if step.owner == "actor-t2-c1"
        ),
        "{m1:?}"
    );

    // Deliver nudges to both at 1_800_000ms for clean 10x comparison:
    // before delivery, verify `actor-t1-c1` nudges at 1_808_000ms (10 * 180s),
    // never at 1_807_999ms.
    let q2 = queue_nudge(&mut state, "actor-t2-c1", 7, "messages/7-nudge.md");
    let seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            seq,
            188_000,
            "stage",
            EventKind::MessageDelivered { target: q2 },
        ),
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |r| Some(if r == "actor-t1-c1" { 5_000 } else { 190_000 }),
            |_| None,
            |_| None,
            1_804_999
        )
        .iter()
        .all(|m| match m {
            Move::Nudge { step } => step.owner != "actor-t1-c1",
            _ => true,
        })
    );
    // At 370s: `actor-t2-c1` gets `NudgeAgain` (`190s + 180s`), while
    // `actor-t1-c1` has not even reached first `Nudge`.
    let m2 = nudge::plan(
        &state,
        &wanted,
        |r| Some(if r == "actor-t1-c1" { 5_000 } else { 190_000 }),
        |_| None,
        |_| None,
        370_000,
    );
    assert!(
        matches!(
            m2.as_slice(),
            [Move::NudgeAgain { step }] if step.owner == "actor-t2-c1"
        ),
        "{m2:?}"
    );
    // Mark NudgeAgain sent and raise at 788s (`188s + 600s`) for `actor-t2-c1`.
    let q2_again = queue_nudge(&mut state, "actor-t2-c1", 7, "messages/7-again.md");
    let seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            seq,
            370_000,
            "stage",
            EventKind::MessageDelivered { target: q2_again },
        ),
    );
    // Deliver first nudge for `actor-t1-c1` at 1_805_000ms (10 * 180s past 5s):
    // first verify `Move::Nudge` fires at 1_805_000ms.
    let m_long_nudge = nudge::plan(
        &state,
        &wanted,
        |r| Some(if r == "actor-t1-c1" { 5_000 } else { 190_000 }),
        |_| None,
        |_| None,
        1_805_000,
    );
    assert!(
        m_long_nudge
            .iter()
            .any(|m| matches!(m, Move::Nudge { step } if step.owner == "actor-t1-c1")),
        "{m_long_nudge:?}"
    );
    assert!(
        m_long_nudge
            .iter()
            .any(|m| matches!(m, Move::Raise { role, .. } if role == "actor-t2-c1")),
        "{m_long_nudge:?}"
    );
    let q1 = queue_nudge(&mut state, "actor-t1-c1", 4, "messages/4-nudge.md");
    let seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            seq,
            1_805_000,
            "stage",
            EventKind::MessageDelivered { target: q1 },
        ),
    );

    // No `NudgeAgain` for `actor-t1-c1` at +180s or +1_799s; fires at +1_800s (`3_605_000ms`).
    assert!(
        !nudge::plan(
            &state,
            &wanted,
            |_| Some(1_805_000),
            |_| None,
            |_| None,
            3_604_999
        )
        .iter()
        .any(|m| matches!(m, Move::NudgeAgain { step } if step.owner == "actor-t1-c1"))
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(1_805_000),
            |_| None,
            |_| None,
            3_605_000
        )
        .iter()
        .any(|m| matches!(m, Move::NudgeAgain { step } if step.owner == "actor-t1-c1"))
    );
    let q1_again = queue_nudge(&mut state, "actor-t1-c1", 4, "messages/4-again.md");
    let seq = state.last_seq + 1;
    apply(
        &mut state,
        &ev_at(
            seq,
            3_605_000,
            "stage",
            EventKind::MessageDelivered { target: q1_again },
        ),
    );

    // Escalation (`Raise`) for `actor-t1-c1` waits 10 * 600s = 6_000s past
    // the second nudge delivery (`3_605_000 + 6_000_000 = 9_605_000ms`).
    assert!(
        !nudge::plan(
            &state,
            &wanted,
            |_| Some(3_605_000),
            |_| None,
            |_| None,
            9_604_999
        )
        .iter()
        .any(|m| matches!(m, Move::Raise { role, .. } if role == "actor-t1-c1"))
    );
    assert!(
        nudge::plan(
            &state,
            &wanted,
            |_| Some(3_605_000),
            |_| None,
            |_| None,
            9_605_000
        )
        .iter()
        .any(|m| matches!(m, Move::Raise { role, .. } if role == "actor-t1-c1"))
    );
}
