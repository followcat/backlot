//! Integration tests for daemon `backlot-lease` lifecycle and clean signal shutdown.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use backlot_model::lease_wire::{LEASE_DOC_NAME, LEASE_SCHEMA, ServerLeaseDoc};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::doc::{DocGetParams, DocSetParams};
use hc_proto::frame::{Frame, Kind};
use hc_proto::jsonrpc::error_kind;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

use crate::cli::Env;
use crate::daemon::Stage;
use crate::server_lock::{LEASE_TTL_MS, ServerLockGuard};
use crate::shutdown_signal::{ShutdownSignal, with_test_shutdown};
use crate::sub_thread::SubTiming;
use crate::test_support::TestDir;

fn env_for(dir: &Path) -> Env {
    let mut vars = BTreeMap::new();
    vars.insert(
        "HOME".into(),
        dir.join("home").to_string_lossy().into_owned(),
    );
    vars.insert(
        "BACKLOT_CONFIG".into(),
        dir.join("config.toml").to_string_lossy().into_owned(),
    );
    vars.insert(
        "BACKLOT_STATE_DIR".into(),
        dir.join("state").to_string_lossy().into_owned(),
    );
    Env { vars }
}

struct FakeLeaseRpc {
    client: Client,
    docs: Arc<Mutex<BTreeMap<String, (u64, Value)>>>,
    lease_writes: Arc<AtomicUsize>,
    close: Arc<Notify>,
}

async fn spawn_rpc() -> FakeLeaseRpc {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    let docs: Arc<Mutex<BTreeMap<String, (u64, Value)>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let lease_writes = Arc::new(AtomicUsize::new(0));
    let close = Arc::new(Notify::new());

    let docs_srv = Arc::clone(&docs);
    let writes_srv = Arc::clone(&lease_writes);
    let close_srv = Arc::clone(&close);

    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let hreq: Value = serde_json::from_slice(&hello).unwrap();
        let framed = hreq["params"]["framed"].as_bool().unwrap_or(true);
        let mut ack = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": hreq["id"],
            "result": {
                "generation": 1,
                "version": "fake-core 0.0",
                "framed": framed,
                "core": {"id": "core-fake-1", "name": "fake-core"},
                "methods": ["terminal.list", "machine.list", "doc.get", "doc.set", "events.subscribe"],
                "features": [],
            }
        }))
        .unwrap();
        ack.push(b'\n');
        write.write_all(&ack).await.unwrap();

        loop {
            let next = tokio::select! {
                _ = close_srv.notified() => break,
                res = reader.read_frame() => match res {
                    Ok(Some(f)) => f,
                    _ => break,
                }
            };
            if next.channel != 0 || next.kind != Kind::Data {
                continue;
            }
            let req: Value = serde_json::from_slice(&next.payload).unwrap();
            let method = req["method"].as_str().unwrap_or("");
            let id = req["id"].clone();
            let reply = match method {
                "terminal.list" => {
                    json!({"jsonrpc":"2.0","id":id,"result":{"terminals":[],"hidden_finished":0,"machines":[]}})
                }
                "machine.list" => json!({"jsonrpc":"2.0","id":id,"result":{"machines":[]}}),
                "doc.get" => {
                    let p: DocGetParams = serde_json::from_value(req["params"].clone()).unwrap();
                    let g = docs_srv.lock().unwrap();
                    let (version, value) = g.get(&p.name).cloned().unwrap_or((0, Value::Null));
                    json!({"jsonrpc":"2.0","id":id,"result":{"value":value,"version":version}})
                }
                "doc.set" => {
                    let p: DocSetParams = serde_json::from_value(req["params"].clone()).unwrap();
                    let mut g = docs_srv.lock().unwrap();
                    let cur = g.get(&p.name).map(|(v, _)| *v).unwrap_or(0);
                    if p.version != cur {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"conflict","data":{"kind":error_kind::CONFLICT}}})
                    } else {
                        let next_v = cur + 1;
                        g.insert(p.name.clone(), (next_v, p.value));
                        if p.name == LEASE_DOC_NAME {
                            writes_srv.fetch_add(1, Ordering::SeqCst);
                        }
                        json!({"jsonrpc":"2.0","id":id,"result":{"version":next_v}})
                    }
                }
                _ => json!({"jsonrpc":"2.0","id":id,"result":null}),
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            if write
                .write_all(&Frame::data(0, bytes).encode())
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    FakeLeaseRpc {
        client,
        docs,
        lease_writes,
        close,
    }
}

async fn open_idle_sub(
    close: Arc<Notify>,
) -> Result<hc_proto::subscribe::Subscription, hc_proto::subscribe::SubscribeError> {
    let (core_side, client_side) = tokio::io::duplex(16 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let req: Value = serde_json::from_slice(&hello).unwrap();
        let mut ack = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": req["id"],
            "result": {
                "generation": 1,
                "version": "fake-core 0.0",
                "framed": false,
                "core": {"id": "core-fake-1", "name": "fake-core"},
                "methods": ["events.subscribe"],
                "features": [],
            }
        }))
        .unwrap();
        ack.push(b'\n');
        write.write_all(&ack).await.unwrap();
        let sub = reader.read_line().await.unwrap().unwrap();
        let sreq: Value = serde_json::from_slice(&sub).unwrap();
        let mut srep = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": sreq["id"],
            "result": { "seq": 1, "terminals": [] },
        }))
        .unwrap();
        srep.push(b'\n');
        write.write_all(&srep).await.unwrap();
        close.notified().await;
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

#[tokio::test(flavor = "current_thread")]
async fn server_daemon_publishes_lease_skips_ticks_and_expires_cleanly_on_shutdown() {
    let dir = TestDir::new("daemon-lease");
    let env = env_for(dir.path());
    let srv_dir = dir.join("srv");
    let rpc = spawn_rpc().await;
    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.join("state").to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let mut guard = ServerLockGuard::acquire(&srv_dir, "alpha").expect("acquire lock");
    let sig = ShutdownSignal::mock().expect("mock sig");
    let handle = sig.handle();
    let sub_close = Arc::new(Notify::new());
    let steps = Arc::new(AtomicUsize::new(0));
    let steps_cb = Arc::clone(&steps);
    let writes_cb = Arc::clone(&rpc.lease_writes);
    let docs_cb = Arc::clone(&rpc.docs);

    let timing = SubTiming {
        tick: Duration::from_millis(15),
        backoff_initial: Duration::from_millis(40),
        backoff_max: Duration::from_millis(160),
        slow_step_threshold: Duration::from_secs(10),
    };

    let res = with_test_shutdown(sig, || {
        let sub_close = Arc::clone(&sub_close);
        let client_ref = &rpc.client;
        crate::daemon::run_loop_with_timing(
            &mut stage,
            client_ref,
            "core-fake-1",
            &env,
            Some(&mut guard),
            timing,
            move || {
                let n = steps_cb.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    assert_eq!(writes_cb.load(Ordering::SeqCst), 1);
                    let doc: ServerLeaseDoc = serde_json::from_value(
                        docs_cb
                            .lock()
                            .unwrap()
                            .get(LEASE_DOC_NAME)
                            .unwrap()
                            .1
                            .clone(),
                    )
                    .unwrap();
                    assert_eq!(doc.v, LEASE_SCHEMA);
                    assert_eq!(doc.session, "alpha");
                    assert_eq!(doc.ttl_ms, LEASE_TTL_MS);
                } else if n >= 4 {
                    assert_eq!(writes_cb.load(Ordering::SeqCst), 1);
                    handle.trigger();
                }
            },
            move || open_idle_sub(Arc::clone(&sub_close)),
        )
    })
    .await;

    assert!(
        res.is_ok(),
        "clean shutdown must return Ok(()), got {res:?}"
    );
    sub_close.notify_waiters();
    assert_eq!(rpc.lease_writes.load(Ordering::SeqCst), 2);
    let expired: ServerLeaseDoc = serde_json::from_value(
        rpc.docs
            .lock()
            .unwrap()
            .get(LEASE_DOC_NAME)
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert_eq!(expired.ttl_ms, 0);
    assert_eq!(expired.session, "alpha");
    assert_eq!(guard.ttl_ms(), 0);
    let file_raw = fs::read_to_string(srv_dir.join("server-lease.json")).unwrap();
    assert!(file_raw.contains("\"ttl_ms\":0") || file_raw.contains("\"ttl_ms\": 0"));

    drop(guard);
    assert!(!srv_dir.join("server-lease.json").exists());
    assert!(ServerLockGuard::acquire(&srv_dir, "alpha").is_ok());
}

#[tokio::test(flavor = "current_thread")]
async fn stage_daemon_without_lease_never_publishes_backlot_lease() {
    let dir = TestDir::new("stage-no-lease");
    let env = env_for(dir.path());
    let rpc = spawn_rpc().await;
    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.join("state").to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let sub_close = Arc::new(Notify::new());
    let close_rpc = Arc::clone(&rpc.close);
    let steps = Arc::new(AtomicUsize::new(0));
    let steps_cb = Arc::clone(&steps);

    let timing = SubTiming {
        tick: Duration::from_millis(15),
        backoff_initial: Duration::from_millis(40),
        backoff_max: Duration::from_millis(160),
        slow_step_threshold: Duration::from_secs(10),
    };

    let sub_close_cb = Arc::clone(&sub_close);
    let _res = crate::daemon::run_loop_with_timing(
        &mut stage,
        &rpc.client,
        "core-fake-1",
        &env,
        None,
        timing,
        move || {
            if steps_cb.fetch_add(1, Ordering::SeqCst) >= 3 {
                close_rpc.notify_one();
            }
        },
        move || open_idle_sub(Arc::clone(&sub_close_cb)),
    )
    .await;

    sub_close.notify_waiters();
    assert_eq!(rpc.lease_writes.load(Ordering::SeqCst), 0);
    assert!(!rpc.docs.lock().unwrap().contains_key(LEASE_DOC_NAME));
}
