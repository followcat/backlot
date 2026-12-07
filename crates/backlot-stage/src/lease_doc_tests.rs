use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use backlot_model::lease_wire::{LEASE_DOC_NAME, LEASE_SCHEMA, ServerLeaseDoc};
use hc_proto::codec::Reader;
use hc_proto::doc::{DocGetParams, DocGetResult, DocSetParams, DocSetResult};
use hc_proto::endpoint::{Endpoint, Local};
use hc_proto::frame::{Frame, Kind};
use hc_proto::jsonrpc::error_kind;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;

use super::{Publisher, publish_lease};
use crate::doc_req_fake_core::FakeCore;
use crate::server_lock::{LEASE_TTL_MS, ServerLockGuard, running_server_session_matches};
use crate::shutdown_signal::ShutdownSignal;
use crate::test_support::TestDir;

#[tokio::test]
async fn publisher_writes_startup_skips_idle_ticks_renews_on_true_and_expires_zero() {
    let dir = TestDir::new("lease-pub");
    let core = FakeCore::spawn(dir.join("hc.sock")).await;
    let client = core.client().await;
    let mut guard = ServerLockGuard::acquire(&dir.join("srv"), "alpha").expect("acquire lock");
    let mut pub_ = Publisher::default();

    pub_.sync_if_due(&client, &guard, false).await;
    assert_eq!(core.doc_writes(LEASE_DOC_NAME), 1);
    let (_, val) = core.doc(LEASE_DOC_NAME).expect("initial doc");
    let doc: ServerLeaseDoc = serde_json::from_value(val).expect("parse initial");
    assert_eq!(doc.v, LEASE_SCHEMA);
    assert_eq!(doc.session, "alpha");
    assert_eq!(doc.pid, std::process::id());
    assert_eq!(doc.ttl_ms, LEASE_TTL_MS);

    // Subsequent 1s ticks without a 5s lock renewal must NOT republish.
    pub_.sync_if_due(&client, &guard, false).await;
    pub_.sync_if_due(&client, &guard, false).await;
    assert_eq!(core.doc_writes(LEASE_DOC_NAME), 1);

    // Renewal triggers a second write cleanly.
    guard.force_renew_due_for_test();
    assert!(guard.refresh_if_due());
    pub_.sync_if_due(&client, &guard, true).await;
    assert_eq!(core.doc_writes(LEASE_DOC_NAME), 2);

    // Clean expiry publishes ttl_ms = 0.
    guard.expire();
    pub_.expire(&client, &guard).await;
    assert_eq!(core.doc_writes(LEASE_DOC_NAME), 3);
    let (_, val) = core.doc(LEASE_DOC_NAME).expect("expired doc");
    let expired: ServerLeaseDoc = serde_json::from_value(val).expect("parse expired");
    assert_eq!(expired.ttl_ms, 0);
}

#[tokio::test]
async fn publish_lease_retries_cas_conflict_and_succeeds() {
    let dir = TestDir::new("lease-cas");
    let sock = dir.join("cas.sock");
    let listener = UnixListener::bind(&sock).expect("bind");
    let stored: Arc<Mutex<(u64, Value)>> = Arc::new(Mutex::new((1, json!(null))));
    let inject_conflict = Arc::new(Mutex::new(true));
    let stored_srv = Arc::clone(&stored);
    let conflict_srv = Arc::clone(&inject_conflict);

    tokio::spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let (read, mut write) = tokio::io::split(stream);
        let mut reader = Reader::new(read);
        let Ok(Some(hello)) = reader.read_line().await else {
            return;
        };
        let hello_req: Value = serde_json::from_slice(&hello).expect("hello");
        let framed = hello_req["params"]["framed"].as_bool().unwrap_or(false);
        let ack = json!({
            "jsonrpc": "2.0",
            "id": hello_req["id"],
            "result": {
                "generation": 1,
                "version": "fake-core 0.0",
                "framed": framed,
                "core": {"id": "core-fake-1", "name": "fake-core"},
                "methods": ["doc.get", "doc.set"],
                "features": [],
            }
        });
        let mut line = serde_json::to_vec(&ack).expect("ser");
        line.push(b'\n');
        let _ = write.write_all(&line).await;
        loop {
            let payload = if framed {
                let Ok(Some(f)) = reader.read_frame().await else {
                    break;
                };
                if f.kind != Kind::Data || f.channel != 0 {
                    continue;
                }
                f.payload
            } else {
                let Ok(Some(l)) = reader.read_line().await else {
                    break;
                };
                l
            };
            let req: Value = serde_json::from_slice(&payload).expect("req");
            let id = req.get("id").cloned().unwrap_or(json!(null));
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let reply = match method {
                "doc.get" => {
                    let _: DocGetParams = serde_json::from_value(params).expect("get");
                    let (version, value) = stored_srv.lock().unwrap().clone();
                    json!({"jsonrpc":"2.0","id":id,"result":DocGetResult{value, version}})
                }
                "doc.set" => {
                    let p: DocSetParams = serde_json::from_value(params).expect("set");
                    let mut conflict = conflict_srv.lock().unwrap();
                    let mut g = stored_srv.lock().unwrap();
                    if *conflict {
                        *conflict = false;
                        g.0 += 1;
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"conflict","data":{"kind":error_kind::CONFLICT}}})
                    } else if p.version != g.0 {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"conflict","data":{"kind":error_kind::CONFLICT}}})
                    } else {
                        g.0 += 1;
                        g.1 = p.value;
                        json!({"jsonrpc":"2.0","id":id,"result":DocSetResult{version: g.0}})
                    }
                }
                _ => json!({"jsonrpc":"2.0","id":id,"result":{}}),
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            let out = if framed {
                Frame::data(0, bytes).encode()
            } else {
                let mut v = bytes;
                v.push(b'\n');
                v
            };
            if write.write_all(&out).await.is_err() {
                break;
            }
        }
    });

    let ep = Endpoint::Local(Local {
        session: "cas".into(),
        socket: sock,
        holder_socket: dir.join("cas.holder"),
        state: dir.path().to_path_buf(),
        config: dir.join("cas.toml"),
    });
    let client = hc_proto::client::Client::connect(&ep, None)
        .await
        .expect("connect");
    let lease = ServerLeaseDoc {
        v: LEASE_SCHEMA,
        session: "cas".into(),
        pid: 99,
        renewed_ms: 500,
        ttl_ms: LEASE_TTL_MS,
    };
    publish_lease(&client, &lease).await.expect("cas retry");
    let (ver, val) = stored.lock().unwrap().clone();
    assert_eq!(ver, 3);
    assert_eq!(
        serde_json::from_value::<ServerLeaseDoc>(val).unwrap(),
        lease
    );
}

#[tokio::test]
async fn shutdown_signal_handle_wakes_wait_immediately() {
    let mut sig = ShutdownSignal::mock().expect("mock signal");
    assert!(!sig.is_triggered());
    let handle = sig.handle();
    handle.trigger();
    assert!(sig.is_triggered());
    tokio::time::timeout(Duration::from_millis(200), sig.wait())
        .await
        .expect("wait completes immediately after trigger");
}

#[test]
fn pinned_state_dir_lock_takes_priority_over_default_server_and_falls_back_when_unlocked() {
    let dir = TestDir::new("lease-pinned");
    let state = dir.join("state");
    let pinned = dir.join("pinned");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&pinned).unwrap();

    let base_vars = BTreeMap::from([
        ("HOME".into(), dir.join("home").display().to_string()),
        ("XDG_STATE_HOME".into(), state.display().to_string()),
        (
            "XDG_RUNTIME_DIR".into(),
            dir.join("runtime").display().to_string(),
        ),
    ]);
    let mut pinned_vars = base_vars.clone();
    pinned_vars.insert("BACKLOT_STATE_DIR".into(), pinned.display().to_string());

    let _default_guard =
        ServerLockGuard::acquire_for_env(&base_vars, "backlot").expect("acquire default lock");
    let pinned_guard =
        ServerLockGuard::acquire_for_env(&pinned_vars, "custom").expect("acquire pinned lock");
    assert!(pinned.join("server.lock").is_file());
    assert!(running_server_session_matches(&pinned_vars, "custom"));
    assert!(!running_server_session_matches(&pinned_vars, "backlot"));

    // Unlocked pinned server.lock falls back to <root>/server.
    drop(pinned_guard);
    assert!(!running_server_session_matches(&pinned_vars, "custom"));
    assert!(running_server_session_matches(&pinned_vars, "backlot"));

    // Absent pinned server.lock also falls back to <root>/server.
    std::fs::remove_file(pinned.join("server.lock")).unwrap();
    assert!(running_server_session_matches(&pinned_vars, "backlot"));
}
