//! End-to-end fake-core test for `hdeliver` + `hcoach` + `[hollywood].open_producer_ask_timeout_s`.

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use backlot_model::EventBy;
use backlot_model::event::*;
use backlot_model::hollywood::{HOLLYWOOD_TERMINAL, HollywoodKind, NewHollywoodEvent, RoleMotion};
use backlot_model::state::{apply, replay};
use backlot_model::summary::Work;
use backlot_model::testkit as tk;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::daemon::Stage;
use crate::deliver::Screen;
use crate::hstage::hkey;
use crate::reconcile::LiveTerminal;
use crate::store;
use crate::test_support::TestDir;

fn write_hev(hdir: &Path, seq: u64, ts_ms: u64, role: &str, kind: HollywoodKind) {
    fs::create_dir_all(hdir).unwrap();
    let ev = NewHollywoodEvent::new(EventBy::role(role), kind).stamp(seq, ts_ms);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(hdir.join("events.jsonl"))
        .unwrap();
    writeln!(f, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
}

async fn serve_fake_send(sent: Arc<Mutex<Vec<String>>>) -> Client {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let _: Value = serde_json::from_slice(&hello).unwrap();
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
            let req: Value = serde_json::from_slice(&frame.payload).unwrap();
            if req["method"].as_str() == Some("terminal.send") {
                sent.lock()
                    .unwrap()
                    .push(req["params"]["text"].as_str().unwrap_or_default().into());
                let reply = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0", "id": req["id"], "result": { "sent": true }
                }))
                .unwrap();
                write
                    .write_all(&Frame::data(0, reply).encode())
                    .await
                    .unwrap();
            }
        }
    });
    let (read, write) = tokio::io::split(client_side);
    Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap()
}

#[tokio::test]
async fn hdeliver_reads_core_config_timeout_and_delivers_coach_notice_on_fake_core() {
    let tmp = TestDir::new("backlot-hcoach-deliver");
    let hdir = store::hollywood_dir(tmp.path());
    fs::create_dir_all(&hdir).unwrap();
    fs::write(
        tmp.path().join("config.toml"),
        "[hollywood]\nopen_producer_ask_timeout_s = 10\n",
    )
    .unwrap();
    write_hev(
        &hdir,
        1,
        1_000,
        "stage",
        HollywoodKind::RoleState {
            state: RoleMotion::Started,
            terminal: Some("t-hw".into()),
            actor: Some(tk::actor("hw")),
            session_id: None,
            reason: None,
        },
    );

    let sent = Arc::new(Mutex::new(Vec::new()));
    let client = serve_fake_send(sent.clone()).await;
    let mut stage = Stage::for_test(client);
    stage.base = tmp.path().to_path_buf();
    stage.state_dir = tmp.path().to_string_lossy().into_owned();

    let mut studio_cfg = tk::studio_kind();
    if let EventKind::StudioCreated { rework_cap, .. } = &mut studio_cfg {
        *rework_cap = 2;
    }
    let wall = crate::live::now_ms();
    let mut studio = replay(&[
        tk::ev(1, "user", studio_cfg),
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
    ]);
    apply(
        &mut studio,
        &backlot_model::NewEvent::new(
            tk::by("producer"),
            EventKind::MessageQueued {
                to: "user".into(),
                file: Some("messages/ask.md".into()),
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        )
        .stamp(3, wall),
    );
    stage.cached.insert("acme".into(), studio);

    let pair = hkey();
    let terminals = vec![LiveTerminal {
        name: HOLLYWOOD_TERMINAL.into(),
        address: "t-hw".into(),
        ..Default::default()
    }];
    let set_gate = |since: u64, now: u64| {
        stage.work.borrow_mut().insert(pair.clone(), Work::Waiting);
        stage.screens.borrow_mut().insert(
            pair.clone(),
            Screen {
                text: "> ".into(),
                same_since_ms: since,
                at_ms: now,
            },
        );
    };

    // At wall + 9s (age < 10s): nothing queued or delivered.
    set_gate(wall, wall + 9_000);
    stage
        .hdeliver(&hdir, &terminals, wall + 9_000)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(sent.lock().unwrap().is_empty());

    // At wall + 12s (age >= 10s): queues notice, holds across 5s defer.
    set_gate(wall, wall + 12_000);
    stage
        .hdeliver(&hdir, &terminals, wall + 12_000)
        .await
        .unwrap();
    // Next pass after 5s defer sends the queued coach notice to the fake core.
    set_gate(wall, wall + 18_000);
    stage
        .hdeliver(&hdir, &terminals, wall + 18_000)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let delivered = sent.lock().unwrap();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert!(
        delivered[0].contains("open_producer_ask"),
        "{}",
        delivered[0]
    );
    assert!(delivered[0].contains("(coach)"), "{}", delivered[0]);
}
