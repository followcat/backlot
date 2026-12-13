//! Stage integration tests for turn-end usage capture (AD-3).

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::testkit::studio_kind;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::daemon::Stage;
use crate::reconcile::LiveTerminal;
use crate::sample::Watched;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

async fn serve(stream: DuplexStream, screen: Arc<Mutex<String>>) {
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
                    "core": {"id": "core-fake-1", "name": "fake-core"},
                    "methods": ["terminal.read"], "features": [],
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
        assert_eq!(request["method"], "terminal.read");
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": request["id"],
            "result": {"text": screen.lock().unwrap().clone(), "complete": true, "how": "screen"},
        }))
        .unwrap();
        write
            .write_all(&Frame::data(0, reply).encode())
            .await
            .unwrap();
    }
}

async fn stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(serve(core_side, Arc::new(Mutex::new(String::new()))));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    Stage::for_test(client)
}

fn identity() -> ActorIdentity {
    ActorIdentity {
        runner: "devin".into(),
        runner_version: None,
        model: "model-a".into(),
        effort: None,
        permission_profile: "standard".into(),
    }
}

fn write_devin_fixture(home: &std::path::Path) {
    let path = home.join(".local/share/devin/cli/transcripts/sess-1.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        json!({
            "session_id": "sess-1",
            "steps": [
                {"source": "user", "content": "private prompt"},
                {"source": "agent", "model_name": "model-a", "metrics": {"prompt_tokens": 100, "completion_tokens": 20, "cached_tokens": 7}, "private": "text"}
            ]
        })
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn stop_hook_appends_usage_once_at_turn_end() {
    let tmp = TestDir::new("usage-stage");
    let dir = tmp.path().join("studio");
    let home = tmp.path().join("home");
    write_devin_fixture(&home);
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("user"), studio_kind()),
            files: Vec::new(),
        })
    })
    .unwrap();
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "director".into(),
                    terminal: Some("bl-acme-shop-director".into()),
                    actor: Some(identity()),
                    session_id: Some("sess-1".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let role_dir = dir.join("roles/director");
    fs::create_dir_all(&role_dir).unwrap();
    fs::write(
        role_dir.join("signals.jsonl"),
        "{\"ts_ms\":4000,\"session_id\":\"sess-1\",\"event\":\"Stop\"}\n\
         {\"ts_ms\":4100,\"session_id\":\"sess-1\",\"event\":\"Notification\",\"notification_type\":\"idle_prompt\"}\n",
    )
    .unwrap();

    let mut stage = stage().await;
    stage
        .env_vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let state = store::load_state(&dir).unwrap();
    let term = LiveTerminal {
        name: "bl-acme-shop-director".into(),
        address: "director".into(),
        argv: Vec::new(),
        cwd: "/home/user/repo".into(),
        labels: BTreeMap::new(),
        ..Default::default()
    };
    let watched = Watched {
        dir: &dir,
        state: &state,
        role: "director",
        runner: "devin",
        term: &term,
    };
    // The first sample sees the transcript mid-flush. Nothing is written;
    // once numeric usage lands the unchanged Stop (despite the trailing
    // idle notification) is retried and then deduplicated.
    let transcript = home.join(".local/share/devin/cli/transcripts/sess-1.json");
    fs::write(&transcript, "{\"session_id\":\"sess-1\",\"steps\":[").unwrap();
    stage
        .sample_work("acme-shop", &watched, 5_000)
        .await
        .unwrap();
    assert!(!role_dir.join("usage.jsonl").exists());
    write_devin_fixture(&home);
    for now in [6_000, 7_000] {
        stage.sample_work("acme-shop", &watched, now).await.unwrap();
    }

    let text = fs::read_to_string(role_dir.join("usage.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 1);
    let line: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(line["ts_ms"], 4000);
    assert_eq!(line["session"], "sess-1");
    assert_eq!(line["model"], "model-a");
    assert_eq!(line["input_tokens"], 93);
    assert_eq!(line["output_tokens"], 20);
    assert_eq!(line["cache_read_tokens"], 7);
    assert!(!text.contains("private"));
}

fn agy_identity() -> ActorIdentity {
    ActorIdentity {
        runner: "agy".into(),
        runner_version: None,
        model: "model-a".into(),
        effort: None,
        permission_profile: "standard".into(),
    }
}

fn write_agy_fixture(home: &std::path::Path) {
    let path =
        home.join(".gemini/antigravity-cli/brain/sess-agy/.system_generated/logs/transcript.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        concat!(
            "{\"type\":\"USER_INPUT\",\"step_index\":0,\"created_at\":\"2026-01-02T03:04:00Z\",\"content\":\"private prompt\"}\n",
            "{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"step_index\":1,\"created_at\":\"2026-01-02T03:04:05Z\",\"model\":\"model-a\",\"input_tokens\":100,\"output_tokens\":20,\"cache_read_tokens\":7,\"content\":\"private\"}\n",
            "{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"step_index\":2,\"created_at\":\"2026-01-02T03:04:06Z\",\"model\":\"model-a\",\"input_tokens\":30,\"output_tokens\":5,\"cache_read_tokens\":2,\"content\":\"private\"}\n"
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn agy_duplicate_stops_capture_one_full_turn_record() {
    let tmp = TestDir::new("usage-agy-stage");
    let dir = tmp.path().join("studio");
    let home = tmp.path().join("home");
    write_agy_fixture(&home);
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("user"), studio_kind()),
            files: Vec::new(),
        })
    })
    .unwrap();
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some("bl-acme-shop-producer".into()),
                    actor: Some(agy_identity()),
                    session_id: Some("sess-agy".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let role_dir = dir.join("roles/producer");
    fs::create_dir_all(&role_dir).unwrap();
    // The two Stop-like signals agy sends for one turn: PostInvocation then Stop,
    // with different timestamps. Both must resolve to one usage record.
    fs::write(
        role_dir.join("signals.jsonl"),
        "{\"ts_ms\":3500,\"session_id\":\"sess-agy\",\"event\":\"UserPromptSubmit\"}\n\
         {\"ts_ms\":4000,\"session_id\":\"sess-agy\",\"event\":\"Stop\"}\n\
         {\"ts_ms\":4003,\"session_id\":\"sess-agy\",\"event\":\"Stop\"}\n",
    )
    .unwrap();

    let mut stage = stage().await;
    stage
        .env_vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let state = store::load_state(&dir).unwrap();
    let term = LiveTerminal {
        name: "bl-acme-shop-producer".into(),
        address: "producer".into(),
        argv: Vec::new(),
        cwd: "/home/user/repo".into(),
        labels: BTreeMap::new(),
        ..Default::default()
    };
    let watched = Watched {
        dir: &dir,
        state: &state,
        role: "producer",
        runner: "agy",
        term: &term,
    };
    for now in [5_000, 6_000] {
        stage.sample_work("acme-shop", &watched, now).await.unwrap();
    }

    let text = fs::read_to_string(role_dir.join("usage.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    let line: Value = serde_json::from_str(text.trim()).unwrap();
    // The record uses the turn's first planner-row timestamp, not either stop.
    assert_eq!(line["ts_ms"], 1_767_323_045_000u64);
    assert_eq!(line["session"], "sess-agy");
    assert_eq!(line["model"], "model-a");
    assert_eq!(line["input_tokens"], 130);
    assert_eq!(line["output_tokens"], 25);
    assert_eq!(line["cache_read_tokens"], 9);
    assert_eq!(line["cache_write_tokens"], Value::Null);
    assert!(!text.contains("private"));
}
