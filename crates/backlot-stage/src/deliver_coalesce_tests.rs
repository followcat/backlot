//! The S7-4a wake coalesce: an `8 s` window for `Waiting` roles with a
//! `0 ms` bypass for urgent mail, the expiry tick that flushes a quiet
//! studio, and the immutable archived notice files the pre-send wrapper
//! and the digest leave untouched.

use std::path::Path;
use std::sync::{Arc, Mutex};

use backlot_model::event::EventKind;
use backlot_model::state::StudioState;
use backlot_model::summary::Work;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::deliver::{
    Gate, STAGE_COALESCE_MS, Screen, coalesce_bypass, coalesce_wait_ms, gate_open,
};
use crate::digest::OutItem;
use crate::reconcile::LiveTerminal;
use crate::store::{self, Pending};
use crate::test_support::TestDir;
use crate::wake_digest::HEADER_PREFIX;

fn tmp(label: &str) -> TestDir {
    TestDir::new(&format!("backlot-coalesce-{label}"))
}

fn note(seq: u64, to: &str, ts_ms: u64, purpose: Option<&str>, file: Option<&str>) -> OutItem {
    OutItem::Message(backlot_model::state::Message {
        seq,
        from: "stage".into(),
        to: to.into(),
        file: file.map(str::to_string),
        purpose: purpose.map(str::to_string),
        source_seq: None,
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms,
        via: None,
        delivered_ms: None,
        prompt: None,
    })
}

fn halted(state: &mut StudioState, since_ms: u64) {
    state.halted = Some(backlot_model::state::HaltRecord {
        seq: 1,
        by: "user".into(),
        reason: "hold".into(),
        since_ms,
    });
}

/// The window holds a plain stage wake; each urgent trigger bypasses it
/// with no wait at all.
#[test]
fn urgent_mail_and_a_halted_studio_never_wait() {
    let mut state = StudioState::default();
    let plain = [note(1, "writer", 10_000, None, None)];
    assert_eq!(coalesce_wait_ms(&state, &plain, 10_000), Some(8_000));

    let user = [note(1, "writer", 10_000, None, None)];
    let mut from_user = StudioState::default();
    match &user[0] {
        OutItem::Message(m) => {
            let mut m = m.clone();
            m.from = "user".into();
            from_user.messages.push(m);
        }
        _ => unreachable!(),
    }
    assert!(coalesce_bypass(
        &from_user,
        &[OutItem::Message(from_user.messages[0].clone())]
    ));
    assert_eq!(
        coalesce_wait_ms(
            &from_user,
            &[OutItem::Message(from_user.messages[0].clone())],
            10_000
        ),
        None
    );

    for purpose in ["prompt", "consult-answer"] {
        let item = [note(1, "writer", 10_000, Some(purpose), None)];
        assert!(coalesce_bypass(&state, &item), "{purpose}");
        assert_eq!(coalesce_wait_ms(&state, &item, 10_000), None, "{purpose}");
    }

    halted(&mut state, 9_000);
    assert!(coalesce_bypass(&state, &plain));
    assert_eq!(coalesce_wait_ms(&state, &plain, 10_000), None);

    // Nothing queued means nothing to wait for.
    assert_eq!(coalesce_wait_ms(&StudioState::default(), &[], 10_000), None);
}

/// The wait is measured from the oldest item: a second notice inside the
/// window never restarts the clock, and the batch flushes at
/// `oldest + STAGE_COALESCE_MS`.
#[test]
fn the_oldest_item_bounds_the_window() {
    let state = StudioState::default();
    let batch = [
        note(1, "writer", 100, None, None),
        note(2, "writer", 5_500, None, None),
    ];
    assert_eq!(coalesce_wait_ms(&state, &batch, 6_000), Some(2_100));
    assert_eq!(coalesce_wait_ms(&state, &batch, 8_099), Some(1));
    assert_eq!(
        coalesce_wait_ms(&state, &batch, 100 + STAGE_COALESCE_MS),
        None
    );
}

/// The `8 s` gate sits beside the existing send gate: `gate_open` keeps
/// its `MIN_UP_MS`/`SEND_GAP_MS`/`SCREEN_STABLE_MS` rules untouched.
#[test]
fn the_send_gate_is_unchanged_beside_the_coalesce_window() {
    let gate = Gate {
        live: true,
        work: Some(Work::Waiting),
        screen: Some(Screen {
            text: "…".into(),
            same_since_ms: 0,
            at_ms: crate::deliver::SCREEN_STABLE_MS,
        }),
        role_since_ms: 0,
        in_flight: false,
        sent_ms: None,
    };
    assert!(gate_open(&gate, crate::deliver::MIN_UP_MS));
    assert!(!gate_open(&gate, crate::deliver::MIN_UP_MS - 1));
    let sent = Gate {
        sent_ms: Some(0),
        ..gate
    };
    assert!(!gate_open(&sent, crate::deliver::SEND_GAP_MS - 1));
}

fn actor() -> backlot_model::event::ActorIdentity {
    backlot_model::event::ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn studio(dir: &Path) {
    store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::StudioCreated {
                    studio_kind: None,
                    title: "acme-shop".into(),
                    repo: dir.to_string_lossy().into_owned(),
                    members: Vec::new(),
                    no_git: false,
                    mode: backlot_model::event::StudioMode::Standard,
                    roles: Box::new(backlot_model::event::RoleConfigs {
                        producer: actor(),
                        director: actor(),
                        writer: actor(),
                        supervisor: None,
                    }),
                    candidates: Vec::new(),
                    rework_cap: 2,
                    stall_limit_s: 600,
                    nudge_after_s: 180,
                    escalate_after_s: 600,
                    check_env: Vec::new(),
                    checks: Vec::new(),
                    task_budget_s: None,
                    check_timeout_s: None,
                    verify_auto_allow: false,
                    limits: Default::default(),
                    max_actors: backlot_model::event::default_max_actors(),
                    push: Default::default(),
                    design_gate: backlot_model::event::DesignGate::Off,
                    machine: None,
                    compaction: Default::default(),
                    park_after_s: backlot_model::park::default_park_after_s(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn queue(
    dir: &Path,
    to: &str,
    file: Option<&str>,
    purpose: Option<&str>,
    ts: u64,
    source_seq: Option<u64>,
) {
    store::append_at(dir, Some(ts), move |_, _, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::MessageQueued {
                    to: to.into(),
                    file: file.map(str::to_string),
                    purpose: purpose.map(str::to_string),
                    source_seq,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn started(dir: &Path, role: &str, ts: u64) {
    store::append_at(dir, Some(ts), move |_, _, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: role.into(),
                    terminal: Some(format!("bl-acme-shop-{role}")),
                    actor: Some(actor()),
                    session_id: None,
                    reason: None,
                    prompt_hash: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

const METHODS: &[&str] = &["terminal.list", "terminal.send"];

async fn serve_ok(stream: DuplexStream, sends: Arc<Mutex<Vec<String>>>) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write
        .write_all(
            serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": 0,
                "result": {
                    "generation": 1, "version": "fake-core 0.0", "framed": true,
                    "core": { "id": "core-fake-1", "name": "fake-core" },
                    "methods": METHODS, "features": [],
                }
            }))
            .unwrap()
            .as_bytes(),
        )
        .await
        .unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let request: Value = serde_json::from_slice(&frame.payload).unwrap();
        let body = match request["method"].as_str().unwrap_or("") {
            "terminal.send" => {
                let text = request["params"]["text"].as_str().unwrap_or("").to_owned();
                sends.lock().unwrap().push(text);
                json!({
                    "jsonrpc": "2.0", "id": request["id"],
                    "result": { "status": "working", "turn": 1, "started": true }
                })
            }
            other => json!({
                "jsonrpc": "2.0", "id": request["id"],
                "error": { "code": -32000, "message": format!("{other} refused") }
            }),
        };
        write
            .write_all(&Frame::data(0, serde_json::to_vec(&body).unwrap()).encode())
            .await
            .unwrap();
    }
}

async fn stage_and_sends() -> (crate::daemon::Stage, Arc<Mutex<Vec<String>>>) {
    let sends = Arc::new(Mutex::new(Vec::new()));
    let fake = Arc::clone(&sends);
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move { serve_ok(core_side, fake).await });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    (crate::daemon::Stage::for_test(client), sends)
}

fn waiting(stage: &crate::daemon::Stage, role: &str, since_ms: u64) {
    stage
        .work
        .borrow_mut()
        .insert(("acme-shop".into(), role.into()), Work::Waiting);
    stage.screens.borrow_mut().insert(
        ("acme-shop".into(), role.into()),
        Screen {
            text: "…".into(),
            same_since_ms: since_ms,
            at_ms: since_ms + crate::deliver::SCREEN_STABLE_MS,
        },
    );
}

fn live_writer() -> Vec<LiveTerminal> {
    vec![LiveTerminal {
        name: crate::reconcile::terminal_name("acme-shop", "writer").unwrap(),
        address: "t1".into(),
        ..Default::default()
    }]
}

async fn settle_sends(sends: &Arc<Mutex<Vec<String>>>) {
    for _ in 0..100 {
        if !sends.lock().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Two archived notices inside the window are held together and flush
/// once, at the oldest item's deadline, into a single digest that carries
/// the studio delta; the source files keep their exact bytes.
#[tokio::test]
async fn two_notices_flush_once_at_the_oldest_deadline() {
    let dir = tmp("digest");
    let started_ms = crate::live::now_ms();
    studio(&dir);
    started(&dir, "writer", started_ms);
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/3-first.md"), "first notice body\n").unwrap();
    std::fs::write(dir.join("messages/4-second.md"), "second notice body\n").unwrap();
    queue(
        &dir,
        "writer",
        Some("messages/3-first.md"),
        None,
        started_ms,
        None,
    );
    queue(
        &dir,
        "writer",
        Some("messages/4-second.md"),
        None,
        started_ms + 1,
        None,
    );
    let first_before = std::fs::read(dir.join("messages/3-first.md")).unwrap();
    let second_before = std::fs::read(dir.join("messages/4-second.md")).unwrap();
    let state = store::load_state(&dir).unwrap();
    let oldest = state.messages.iter().map(|m| m.ts_ms).min().unwrap();
    let (stage, sends) = stage_and_sends().await;
    waiting(&stage, "writer", oldest);
    let live = live_writer();

    // An item has to be able to leave the outbox before the window: the
    // gate is open, but the batch is held and a deadline is recorded.
    stage
        .deliver("acme-shop", &dir, &state, &live, oldest + 7_000)
        .await
        .unwrap();
    assert!(sends.lock().unwrap().is_empty(), "held inside the window");
    assert_eq!(
        stage
            .coalesce_deadlines
            .borrow()
            .get(&("acme-shop".to_string(), "writer".to_string()))
            .copied(),
        Some(oldest + STAGE_COALESCE_MS),
        "the second notice never restarts the clock"
    );

    // At the deadline the whole batch goes in one digest wake.
    let fresh = store::load_state(&dir).unwrap();
    stage
        .deliver("acme-shop", &dir, &fresh, &live, oldest + STAGE_COALESCE_MS)
        .await
        .unwrap();
    settle_sends(&sends).await;
    let text = sends.lock().unwrap()[0].clone();
    let top = fresh.messages.iter().map(|m| m.seq).max().unwrap();
    assert!(
        text.contains(&format!("messages/digest-{top}.md")),
        "one digest wake: {text}"
    );
    let body = std::fs::read_to_string(dir.join(format!("messages/digest-{top}.md"))).unwrap();
    assert!(body.contains(HEADER_PREFIX), "{body}");
    assert!(
        body.contains("messages/3-first.md") && body.contains("messages/4-second.md"),
        "the digest names both archived notices: {body}"
    );
    assert_eq!(
        first_before,
        std::fs::read(dir.join("messages/3-first.md")).unwrap(),
        "the first archived notice is byte-identical"
    );
    assert_eq!(
        second_before,
        std::fs::read(dir.join("messages/4-second.md")).unwrap(),
        "the second archived notice is byte-identical"
    );
    assert!(
        stage.coalesce_deadlines.borrow().is_empty(),
        "the deadline is released once the batch goes"
    );
}

/// A single stage notice wakes through a separate `messages/wake-<seq>.md`
/// wrapper that carries the delta; the archived source file keeps its
/// exact bytes. A `prompt` notice stays verbatim with no wrapper at all.
#[tokio::test]
async fn a_single_notice_wakes_through_an_immutable_wrapper() {
    let dir = tmp("wrapper");
    let started_ms = crate::live::now_ms();
    studio(&dir);
    started(&dir, "writer", started_ms);
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/3-note.md"), "note body\n").unwrap();
    queue(
        &dir,
        "writer",
        Some("messages/3-note.md"),
        None,
        started_ms,
        None,
    );
    let state = store::load_state(&dir).unwrap();
    let seq = state.messages[0].seq;
    let oldest = state.messages[0].ts_ms;
    let before = std::fs::read(dir.join("messages/3-note.md")).unwrap();
    let (stage, sends) = stage_and_sends().await;
    waiting(&stage, "writer", oldest);
    let live = live_writer();

    stage
        .deliver("acme-shop", &dir, &state, &live, oldest + STAGE_COALESCE_MS)
        .await
        .unwrap();
    settle_sends(&sends).await;
    let text = sends.lock().unwrap()[0].clone();
    assert!(
        text.contains(&format!("messages/wake-{seq}.md")),
        "the wake names the wrapper: {text}"
    );
    let wrapper = std::fs::read_to_string(dir.join(format!("messages/wake-{seq}.md"))).unwrap();
    assert!(wrapper.contains(HEADER_PREFIX), "{wrapper}");
    assert!(wrapper.contains("messages/3-note.md"), "{wrapper}");
    assert_eq!(
        before,
        std::fs::read(dir.join("messages/3-note.md")).unwrap(),
        "the archived notice is byte-identical"
    );

    // A prompt notice is the stage's own words: sent verbatim, unwrapped.
    let dir = tmp("prompt");
    let started_ms = crate::live::now_ms();
    studio(&dir);
    started(&dir, "writer", started_ms);
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/4-prompt.md"), "new prompt line\n").unwrap();
    queue(
        &dir,
        "writer",
        Some("messages/4-prompt.md"),
        Some("prompt"),
        started_ms,
        None,
    );
    let state = store::load_state(&dir).unwrap();
    let seq = state.messages[0].seq;
    let oldest = state.messages[0].ts_ms;
    let (stage, sends) = stage_and_sends().await;
    waiting(&stage, "writer", oldest);
    stage
        .deliver("acme-shop", &dir, &state, &live, oldest + STAGE_COALESCE_MS)
        .await
        .unwrap();
    settle_sends(&sends).await;
    let text = sends.lock().unwrap()[0].clone();
    assert_eq!(text, "new prompt line", "verbatim prompt body");
    assert!(
        !dir.join(format!("messages/wake-{seq}.md")).exists(),
        "a prompt notice keeps no wrapper"
    );
    assert!(
        !text.contains(HEADER_PREFIX),
        "a prompt notice is never given the delta"
    );
}

/// The expiry tick helper is the shortest remaining deadline, clamped
/// against the daemon's own tick — a quiet studio with a longer tick
/// still wakes at the deadline.
#[tokio::test]
async fn the_tick_is_clamped_to_the_next_coalesce_deadline() {
    let (stage, _sends) = stage_and_sends().await;
    let now = crate::live::now_ms();
    assert_eq!(stage.next_coalesce_wait(now), None);
    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(("acme-shop".into(), "writer".into()), now + 2_000);
    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(("acme-shop".into(), "director".into()), now + 5_000);
    let tick = std::time::Duration::from_secs(30);
    let wait = stage.next_coalesce_wait(now).unwrap();
    assert!(wait <= std::time::Duration::from_millis(2_000), "{wait:?}");
    assert!(
        stage.tick_wait(tick, now) < tick,
        "the daemon sleep is clamped to the deadline"
    );
    // An already expired deadline asks for an immediate tick.
    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(("acme-shop".into(), "writer".into()), now);
    assert_eq!(
        stage.next_coalesce_wait(now),
        Some(std::time::Duration::ZERO)
    );
}

/// A nudge file written with its own footer keeps that one; the delivery
/// wrapper inlines the nudge body and never adds a second delta. The
/// queued file itself is byte-identical after the send.
#[tokio::test]
async fn a_nudge_wakes_with_exactly_one_delta_footer() {
    let dir = tmp("nudge");
    let started_ms = crate::live::now_ms();
    studio(&dir);
    started(&dir, "writer", started_ms);
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    // The writer owes the plan step, so a production-shaped nudge keyed on
    // its seq is neither wanted-out nor dropped at send time.
    queue(&dir, "writer", None, Some("plan"), started_ms, None);
    let plan_seq = store::load_state(&dir)
        .unwrap()
        .messages
        .last()
        .unwrap()
        .seq;
    store::append(&dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::MessageDelivered { target: plan_seq },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let body = format!("# owed\n\nDo the thing.\n\n{HEADER_PREFIX}0)\nstate: req v1\n");
    std::fs::write(dir.join("messages/3-nudge.md"), &body).unwrap();
    queue(
        &dir,
        "writer",
        Some("messages/3-nudge.md"),
        Some("nudge"),
        started_ms,
        // A production nudge carries the owed step's seq; without one the
        // digest would only point at the file and never inline its footer.
        Some(plan_seq),
    );
    let state = store::load_state(&dir).unwrap();
    let seq = state
        .messages
        .iter()
        .find(|m| m.purpose.as_deref() == Some("nudge"))
        .unwrap()
        .seq;
    let oldest = state.messages.iter().find(|m| m.seq == seq).unwrap().ts_ms;
    let before = std::fs::read(dir.join("messages/3-nudge.md")).unwrap();
    let (stage, sends) = stage_and_sends().await;
    waiting(&stage, "writer", oldest);
    let live = live_writer();

    stage
        .deliver("acme-shop", &dir, &state, &live, oldest + STAGE_COALESCE_MS)
        .await
        .unwrap();
    settle_sends(&sends).await;
    let wrapper = std::fs::read_to_string(dir.join(format!("messages/wake-{seq}.md"))).unwrap();
    assert!(
        wrapper.contains("Do the thing."),
        "the nudge body was inlined: {wrapper}"
    );
    assert!(
        wrapper.contains("#0)"),
        "the inlined footer is the nudge's own: {wrapper}"
    );
    assert_eq!(
        wrapper.matches(HEADER_PREFIX).count(),
        1,
        "one footer only: {wrapper}"
    );
    assert_eq!(
        before,
        std::fs::read(dir.join("messages/3-nudge.md")).unwrap(),
        "the queued nudge file is byte-identical"
    );
}

const CORE_METHODS: &[&str] = &["terminal.list", "doc.get", "doc.set", "machine.list"];

/// A fake core that lists no terminals and accepts every doc write.
async fn serve_inert(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write
        .write_all(
            serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": 0,
                "result": {
                    "generation": 1, "version": "fake-core 0.0", "framed": true,
                    "core": { "id": "core-fake-1", "name": "fake-core" },
                    "methods": CORE_METHODS, "features": [],
                }
            }))
            .unwrap()
            .as_bytes(),
        )
        .await
        .unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let request: Value = serde_json::from_slice(&frame.payload).unwrap();
        let result = match request["method"].as_str().unwrap_or("") {
            "terminal.list" => json!({ "terminals": [], "hidden_finished": 0, "machines": [] }),
            "machine.list" => json!({ "machines": [] }),
            "doc.get" => json!({ "value": null, "version": 0 }),
            "doc.set" => json!({ "version": 1 }),
            _ => json!(null),
        };
        let body = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
        write
            .write_all(&Frame::data(0, serde_json::to_vec(&body).unwrap()).encode())
            .await
            .unwrap();
    }
}

/// An `events.subscribe` stream that negotiates and then stays silent —
/// no core event ever wakes the loop, so only its own tick can.
async fn quiet_sub()
-> Result<hc_proto::subscribe::Subscription, hc_proto::subscribe::SubscribeError> {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let _hello = reader.read_line().await.unwrap().unwrap();
        write
            .write_all(
                serde_json::to_string(&json!({
                    "jsonrpc": "2.0", "id": 0,
                    "result": {
                        "generation": 1, "version": "fake-core 0.0", "framed": false,
                        "core": { "id": "core-fake-1", "name": "fake-core" },
                        "methods": ["events.subscribe"], "features": [],
                    }
                }))
                .unwrap()
                .as_bytes(),
            )
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        let sub = reader.read_line().await.unwrap().unwrap();
        let request: Value = serde_json::from_slice(&sub).unwrap();
        let reply = json!({
            "jsonrpc": "2.0", "id": request["id"],
            "result": { "seq": 1, "terminals": [] },
        });
        write
            .write_all(serde_json::to_string(&reply).unwrap().as_bytes())
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        // Silent for the test's whole window: no event, no heartbeat.
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    });
    let (read, write) = tokio::io::split(client_side);
    hc_proto::subscribe::Subscription::open(
        Box::pin(read),
        Box::pin(write),
        None,
        &hc_proto::events::SubscribeParams::default(),
    )
    .await
}

/// A quiet studio — no incoming core event at all — wakes at the coalesce
/// deadline even though the daemon's own tick is far longer.
#[tokio::test]
async fn the_quiet_loop_wakes_at_the_coalesce_deadline() {
    use std::time::{Duration, Instant};

    let dir = tmp("loop");
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move { serve_inert(core_side).await });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = crate::daemon::Stage::for_test(client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    let env = crate::cli::Env {
        vars: std::collections::BTreeMap::new(),
    };
    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_secs(5),
        backoff_initial: Duration::from_secs(1),
        backoff_max: Duration::from_secs(2),
        slow_step_threshold: Duration::from_secs(30),
    };
    let deadline = crate::live::now_ms() + 200;
    // The tick's bulk prune keeps a vanished studio from holding a deadline,
    // so this seeds the one key the prune always preserves (Hollywood's own):
    // the loop below must still sleep to it rather than to its 5 s tick.
    stage.coalesce_deadlines.borrow_mut().insert(
        (
            backlot_model::hollywood::HOLLYWOOD.to_string(),
            "producer".into(),
        ),
        deadline,
    );

    let steps: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let steps_cb = Arc::clone(&steps);
    let run = crate::daemon::run_loop_with_timing(
        &mut stage,
        &client,
        "core-fake-1",
        &env,
        None,
        timing,
        move || steps_cb.lock().unwrap().push(Instant::now()),
        quiet_sub,
    );
    let _ = tokio::time::timeout(Duration::from_millis(900), run).await;

    let steps = steps.lock().unwrap().clone();
    assert!(
        steps.len() >= 2,
        "a quiet loop must tick at the coalesce deadline, not the 5 s tick: {steps:?}"
    );
    let gap = steps[1].duration_since(steps[0]);
    assert!(
        gap < Duration::from_secs(2),
        "the second step waits for the deadline, not the tick: {gap:?}"
    );
}

/// A studio evicted or skipped mid-tick must not leave a zero-length
/// deadline behind, or the daemon spins on `next_coalesce_wait` (S7-4a).
#[tokio::test]
async fn eviction_and_skipped_passes_drop_coalesce_deadlines() {
    let dir = tmp("stale");
    let (mut stage, _sends) = stage_and_sends().await;
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    let key = ("acme-shop".to_string(), "writer".to_string());
    let now = crate::live::now_ms();

    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(key.clone(), now + 1_000);
    stage.evict_studio("acme-shop");
    assert!(
        stage.next_coalesce_wait(now).is_none(),
        "an evicted studio drops its deadlines"
    );

    // A studio that loaded once and then broke is skipped on the next
    // tick; that skip releases the deadline too.
    let sdir = store::studio_dir(dir.path(), "acme-shop");
    std::fs::create_dir_all(&sdir).unwrap();
    store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("user"), backlot_model::testkit::studio_kind()),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage
        .tick_at(&crate::daemon::Inventory::default(), now)
        .await
        .unwrap();
    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(key, now + 1_000);
    std::fs::write(sdir.join("events.jsonl"), "{ broken\n").unwrap();
    stage
        .tick_at(&crate::daemon::Inventory::default(), now)
        .await
        .unwrap();
    assert!(
        stage.next_coalesce_wait(now).is_none(),
        "a broken skip drops its deadlines"
    );
}

/// A studio that vanishes from disk is dropped by the tick's bulk prune;
/// its held deadline must go with it, or the expiry tick spins forever.
#[tokio::test]
async fn a_vanished_studio_loses_its_deadline_in_the_bulk_prune() {
    let dir = tmp("prune");
    let (mut stage, _sends) = stage_and_sends().await;
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    let now = crate::live::now_ms();
    stage
        .coalesce_deadlines
        .borrow_mut()
        .insert(("acme-shop".to_string(), "writer".to_string()), now + 1_000);
    // No studio directory exists, so `present` is empty and the prune runs.
    stage
        .tick_at(&crate::daemon::Inventory::default(), now)
        .await
        .unwrap();
    assert!(
        stage.next_coalesce_wait(now).is_none(),
        "a vanished studio drops its deadlines"
    );
}
