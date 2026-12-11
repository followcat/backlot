//! Relative reset windows must not slide minute by minute: repeated
//! reads inside the tolerance are one episode, while a genuinely later
//! reset or a different account starts the next one. A struck `HH:MM`
//! clock re-read as tomorrow is still the held window.

use std::path::Path;
use std::sync::{Arc, Mutex};

use backlot_model::event::EventKind;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use hc_proto::terminal::Status;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use super::*;
use crate::daemon::Stage;
use crate::reconcile::LiveTerminal;
use crate::sample::Watched;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

const T0: u64 = 86_400_000 * 20_000 + 12 * 3_600_000;
const MIN: u64 = 60_000;

#[test]
fn relative_reset_rereads_within_tolerance_are_same_and_later_is_next() {
    let old = T0 + 30 * MIN;
    for minutes in [1, 5, 10] {
        let now = T0 + minutes * MIN;
        let reread = now + 30 * MIN;
        assert_eq!(
            classify_hit_window(Some(reread), Some(old), false, now),
            WindowMatch::Same,
            "re-read after {minutes}m"
        );
    }

    let now = T0 + 11 * MIN;
    let later = now + 36 * MIN;
    assert_eq!(
        classify_hit_window(Some(later), Some(old), false, now),
        WindowMatch::Next
    );
}

#[test]
fn a_struck_clock_reread_as_tomorrow_is_the_held_window() {
    let old = T0 + 21 * MIN;
    let tomorrow = old + DAY_MS;
    assert_eq!(
        classify_hit_window(Some(tomorrow), Some(old), true, old + 1_000),
        WindowMatch::Passed
    );
    // Before the clock strikes, or a reset that is not the same clock
    // a day on, it is a genuinely later window.
    assert_eq!(
        classify_hit_window(Some(tomorrow), Some(old), true, old - MIN),
        WindowMatch::Next
    );
    assert_eq!(
        classify_hit_window(Some(old + 60 * MIN), Some(old), true, old + 1_000),
        WindowMatch::Next
    );
}

#[derive(Default)]
struct FakeCore {
    sends: Vec<String>,
}

async fn serve(stream: DuplexStream, fake: Arc<Mutex<FakeCore>>) {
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
                    "generation": 1, "version": "fake-core 0.0",
                    "framed": true,
                    "core": {"id": "core-fake-1", "name": "fake-core"},
                    "methods": ["terminal.send"],
                    "features": [],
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
            "terminal.send" => {
                let text = request["params"]["text"].as_str().unwrap_or("").to_string();
                fake.lock().unwrap().sends.push(text);
                json!({})
            }
            other => panic!("the stage called an unexpected method: {other}"),
        };
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": request["id"], "result": result,
        }))
        .unwrap();
        write
            .write_all(&Frame::data(0, reply).encode())
            .await
            .unwrap();
    }
}

async fn stage() -> (Stage, Arc<Mutex<FakeCore>>) {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    let fake = Arc::new(Mutex::new(FakeCore::default()));
    tokio::spawn(serve(core_side, Arc::clone(&fake)));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    (Stage::for_test(client), fake)
}

fn studio(dir: &Path) {
    store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::StudioCreated {
                    studio_kind: None,
                    title: "acme-shop".into(),
                    repo: "/home/user/acme-shop".into(),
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
                    readonly_roots: Vec::new(),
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

fn actor() -> backlot_model::event::ActorIdentity {
    backlot_model::event::ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn term() -> LiveTerminal {
    LiveTerminal {
        address: "t1".into(),
        status: Some(Status {
            state: "waiting".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

async fn rate_pass(stage: &Stage, dir: &Path, term: &LiveTerminal, text: &str, now_ms: u64) {
    let state = store::load_state(dir).unwrap();
    let w = Watched {
        dir,
        state: &state,
        role: "actor-t1-c1",
        runner: "fake",
        term,
    };
    stage
        .rate_limit("acme-shop", &w, text, Work::Waiting, now_ms)
        .await
        .unwrap();
}

fn events(dir: &Path, kind: &str) -> Vec<backlot_model::event::Event> {
    store::load_events(dir)
        .unwrap()
        .0
        .into_iter()
        .filter(|e| e.kind.name() == kind)
        .collect()
}

fn attention_screens(dir: &Path) -> usize {
    let attention = dir.join("attention");
    std::fs::read_dir(attention)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().ends_with(".txt"))
                .count()
        })
        .unwrap_or(0)
}

#[tokio::test]
async fn relative_reset_rereads_keep_one_episode_until_a_real_next_window() {
    let dir = TestDir::new("backlot-ratelimit-window-test");
    studio(&dir);
    let term = term();
    let (stage, _fake) = stage().await;
    let screen = "usage limit, resets in 30m";

    rate_pass(&stage, &dir, &term, screen, T0).await;
    for minutes in [1, 5, 10] {
        rate_pass(&stage, &dir, &term, screen, T0 + minutes * MIN).await;
    }
    assert_eq!(events(&dir, "attention.raised").len(), 1);
    assert!(events(&dir, "attention.cleared").is_empty());
    assert_eq!(attention_screens(&dir), 1);

    rate_pass(
        &stage,
        &dir,
        &term,
        "usage limit, resets in 36m",
        T0 + 11 * MIN,
    )
    .await;
    assert_eq!(events(&dir, "attention.raised").len(), 2);
    let cleared = events(&dir, "attention.cleared");
    assert_eq!(cleared.len(), 1);
    match &cleared[0].kind {
        EventKind::AttentionCleared { reason, .. } => {
            assert_eq!(reason.as_deref(), Some("superseded by next reset window"));
        }
        _ => unreachable!(),
    }
    assert_eq!(attention_screens(&dir), 2);
}

#[tokio::test]
async fn a_changed_account_supersedes_even_inside_the_reset_tolerance() {
    let dir = TestDir::new("backlot-ratelimit-account-test");
    studio(&dir);
    let term = term();
    let (stage, _fake) = stage().await;
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: "actor-t1-c1".into(),
                    reason: RATE_LIMITED.into(),
                    detail: "waiting until later".into(),
                    needs_user: false,
                    account: Some("other:default".into()),
                    reset_at_ms: Some(T0 + 30 * MIN),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    rate_pass(&stage, &dir, &term, "usage limit, resets in 30m", T0 + MIN).await;
    assert_eq!(events(&dir, "attention.raised").len(), 2);
    assert_eq!(events(&dir, "attention.cleared").len(), 1);
}

#[tokio::test]
async fn a_devin_clock_banner_left_on_screen_past_its_reset_gets_continue() {
    let dir = TestDir::new("backlot-ratelimit-struck-clock-test");
    studio(&dir);
    let term = term();
    let (stage, fake) = stage().await;
    // T0 is 12:00 UTC. Devin names the reset both ways and waits for a
    // message; the banner stays on screen untouched past the reset.
    let screen = "Reached free model rate limit. Upgrade to Max for higher limits, or switch to a \
                  different model. Your limit will reset\n   in 21 minutes (at 12:21 UTC). Send a \
                  message to retry";

    rate_pass(&stage, &dir, &term, screen, T0).await;
    assert_eq!(events(&dir, "attention.raised").len(), 1);

    rate_pass(&stage, &dir, &term, screen, T0 + 21 * MIN + 1_000).await;
    rate_pass(&stage, &dir, &term, screen, T0 + 21 * MIN + 10_000).await;

    assert_eq!(
        events(&dir, "attention.raised").len(),
        1,
        "the struck clock is not tomorrow's window"
    );
    assert!(events(&dir, "attention.cleared").is_empty());
    assert_eq!(fake.lock().unwrap().sends, vec![CONTINUE.to_string()]);
}
