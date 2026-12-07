//! Core lease liveness (`backlot-lease`), fail-closed handling, local `flock`
//! fast-fail, Call Sheet consistency, and idle expiry wakeup tests.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use backlot_model::lease_wire::{LEASE_DOC_NAME, LEASE_SCHEMA};
use backlot_model::req_wire::CAT_DOC_NAME;
use hc_proto::watch::{DocKey, Watcher};
use ratatui::{Terminal, backend::TestBackend};
use serde_json::json;

use super::server_doc_fake::{MemDocs, catalog_json, spawn_doc_core_with, summary_json};
use super::*;
use crate::hollywood::LayerMode;
use crate::testcore;

fn maybe_dump_frame(label: &str, text: &str) {
    if std::env::var_os("PRINT_LEASE_FRAMES").is_some() {
        eprintln!("=== FRAME {label} ===\n{text}\n=== END ===");
    }
}

fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn fresh_lease_keeps_server_live_and_arms_expiry_wake() {
    let store = Arc::new(Mutex::new(MemDocs::default()));
    let now_ms = system_now_ms();
    {
        let mut st = store.lock().unwrap();
        st.docs.insert("backlot".into(), (1, summary_json()));
        st.docs.insert(CAT_DOC_NAME.into(), (1, catalog_json(true)));
        st.docs.insert(
            LEASE_DOC_NAME.into(),
            (
                1,
                json!({"v": LEASE_SCHEMA, "session": "backlot", "pid": 1234, "renewed_ms": now_ms, "ttl_ms": 20_000}),
            ),
        );
    }
    let (rpc, sub) = spawn_doc_core_with(store, None);
    let watcher = Watcher::with_openers(rpc, sub, crate::cli::watch_params_for(true));
    let ready = |v: &hc_proto::watch::View, name: &str| {
        v.documents
            .get(&DocKey {
                machine: None,
                name: name.into(),
            })
            .is_some_and(|d| !d.fetching && !d.value.is_null())
    };
    tokio::time::timeout(
        Duration::from_secs(2),
        testcore::await_view(&watcher, |v| {
            ready(v, LEASE_DOC_NAME) && ready(v, CAT_DOC_NAME)
        }),
    )
    .await
    .expect("watcher must subscribe to and receive backlot-lease");

    let mut app = app_over(watcher, false);
    app.use_tokio_clock();
    app.stub_cli_probes();
    app.area = (160, 44);
    app.hollywood.mode = LayerMode::Expanded;
    app.has_hollywood_cfg = true;
    app.on_view();

    let out = screen_lines(&draw_to(&mut app, 160, 44)).join("\n");
    maybe_dump_frame("healthy_160x44", &out);
    assert!(!out.contains("SERVER STOPPED Local"), "{out}");
    assert!(!out.contains("server stopped"), "{out}");

    // Must schedule an expiry wakeup (~20_050 ms) even when completely idle.
    let due = app
        .wake_deadline()
        .expect("idle TUI must schedule lease expiry wake");
    let wait = due.saturating_duration_since(app.now());
    assert!(
        wait >= Duration::from_millis(19_900) && wait <= Duration::from_millis(20_100),
        "unexpected wait {wait:?}"
    );
}

fn put_doc(app: &mut App, name: &str, value: serde_json::Value, error: Option<&str>) {
    use hc_proto::watch::Document;
    let doc = Document {
        value,
        error: error.map(str::to_owned),
        ..Document::default()
    };
    let key = DocKey {
        machine: None,
        name: name.into(),
    };
    app.view.documents_mut().insert(key, doc.into());
}

fn insert_lease_docs(app: &mut App, session: &str, renewed_ms: u64, ttl_ms: u64) {
    put_doc(app, "backlot", summary_json(), None);
    let cat = json!({"v": 1, "session": session, "studios": []});
    put_doc(app, CAT_DOC_NAME, cat, None);
    let lease = json!({
        "v": LEASE_SCHEMA, "session": session, "pid": 4242,
        "renewed_ms": renewed_ms, "ttl_ms": ttl_ms,
    });
    put_doc(app, LEASE_DOC_NAME, lease, None);
}

fn seed_lease_app(session: &str, renewed_ms: u64, ttl_ms: u64, now_ms: u64) -> App {
    let mut app = app_with_plain(false);
    app.dismiss_opening();
    app.stub_cli_probes();
    app.set_lease_now_ms(now_ms);
    insert_lease_docs(&mut app, session, renewed_ms, ttl_ms);
    app.reconcile_published_view();
    app
}

fn assert_stage_liveness(app: &mut App, live: bool) {
    assert_eq!(app.machine_stage_running(None), live);
    assert_eq!(app.hollywood_status()(None).1, live);
    assert_eq!(app.opening_opts().stage_running, live);
    assert_eq!(app.machine_server_stopped(None), !live);
    assert_eq!(app.server_stopped_command(None).is_none(), live);
}

fn assert_sheet_stopped(app: &mut App) {
    app.hollywood.mode = LayerMode::Expanded;
    app.area = (160, 24);
    app.hollywood.selected = Some(crate::hollywood::Target::Stage(None, false));
    let sheet_text = screen_lines(&draw_to(app, 160, 24)).join("\n");
    assert!(sheet_text.contains("server stopped"), "{sheet_text}");
}

#[tokio::test]
async fn sigkill_local_flock_release_flips_liveness_and_rejects_foreign_session_lock() {
    use backlot_stage::server_lock::ServerLockGuard;
    use std::collections::BTreeMap;

    let tmp = crate::test_support::TestDir::new("tui-lease-flock");
    let state_dir = tmp.join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let (home, xdg, rt) = (
        tmp.display().to_string(),
        state_dir.display().to_string(),
        tmp.join("runtime").display().to_string(),
    );
    let env = BTreeMap::from([
        ("HOME".into(), home),
        ("XDG_STATE_HOME".into(), xdg),
        ("XDG_RUNTIME_DIR".into(), rt),
    ]);

    let now_ms = 500_000u64;
    let mut app = seed_lease_app("studio-a", now_ms, 20_000, now_ms);
    app.set_server_env(env.clone());
    app.reconcile_published_view();

    // Without server.lock held locally, local direct client fails closed immediately.
    assert_stage_liveness(&mut app, false);

    // Acquiring server.lock for matching session turns liveness true with zero hc events.
    let guard = ServerLockGuard::acquire_for_env(&env, "studio-a").expect("acquire studio-a lock");
    app.sync_studio();
    assert_stage_liveness(&mut app, true);

    // Dropping the guard (kernel releasing flock on SIGKILL) flips immediately to stopped.
    drop(guard);
    app.sync_studio();
    assert_stage_liveness(&mut app, false);
    assert_sheet_stopped(&mut app);

    // Holding server.lock for a different session never satisfies `studio-a`'s lease.
    let _other =
        ServerLockGuard::acquire_for_env(&env, "other-session").expect("acquire foreign lock");
    assert!(!app.machine_stage_running(None));
    assert!(!app.hollywood_status()(None).1);
}

#[tokio::test]
async fn ttl_zero_and_error_leases_report_stopped_across_panel_sheet_and_opening() {
    let now_ms = 500_000u64;
    let mut app = seed_lease_app("backlot", now_ms, 0, now_ms);
    assert_stage_liveness(&mut app, false);
    assert_sheet_stopped(&mut app);

    // Document read errors also fail closed across Panel & Call Sheet.
    let mut err_app = seed_lease_app("backlot", now_ms, 20_000, now_ms);
    put_doc(
        &mut err_app,
        LEASE_DOC_NAME,
        json!({"v": LEASE_SCHEMA, "session": "backlot", "pid": 1, "renewed_ms": now_ms, "ttl_ms": 20_000}),
        Some("read error"),
    );
    err_app.reconcile_published_view();
    assert_stage_liveness(&mut err_app, false);
}

fn lease_rpc_and_sub_openers(now_ms: u64) -> (hc_proto::watch::OpenRpc, hc_proto::watch::OpenSub) {
    use hc_proto::codec::Reader;
    use hc_proto::frame::{Frame, Kind};
    use hc_proto::subscribe::Subscription;
    use hc_proto::watch::{OpenRpc, OpenSub, SubAttempt};
    use tokio::io::{AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};

    fn json_line(value: serde_json::Value) -> Vec<u8> {
        let mut line = serde_json::to_vec(&value).unwrap();
        line.push(b'\n');
        line
    }

    type DuplexPair = (
        Reader<ReadHalf<DuplexStream>>,
        WriteHalf<DuplexStream>,
        hc_proto::transport::ReadHalf,
        hc_proto::transport::WriteHalf,
    );
    fn open_duplex() -> DuplexPair {
        let (core, client) = tokio::io::duplex(64 * 1024);
        let ((cr, cw), (r, w)) = (tokio::io::split(core), tokio::io::split(client));
        (Reader::new(cr), cw, Box::pin(r), Box::pin(w))
    }

    async fn handshake(
        reader: &mut Reader<ReadHalf<DuplexStream>>,
        cw: &mut WriteHalf<DuplexStream>,
        framed: bool,
    ) -> bool {
        let Ok(Some(line)) = reader.read_line().await else {
            return false;
        };
        let hello: serde_json::Value = serde_json::from_slice(&line).unwrap();
        let reply = json_line(json!({
            "jsonrpc": "2.0", "id": hello["id"],
            "result": {
                "generation": 1, "version": "0.6.34", "framed": framed,
                "core": {"id": "core-lease-1", "name": "backlot"},
                "methods": testcore::METHODS, "features": [],
            }
        }));
        cw.write_all(&reply).await.is_ok()
    }

    let rpc: OpenRpc = Arc::new(move || {
        Box::pin(async move {
            let (mut reader, mut cw, read, write) = open_duplex();
            tokio::spawn(async move {
                if !handshake(&mut reader, &mut cw, true).await {
                    return;
                }
                while let Ok(Some(f)) = reader.read_frame().await {
                    if f.channel != 0 || f.kind != Kind::Data {
                        continue;
                    }
                    let req: serde_json::Value = serde_json::from_slice(&f.payload).unwrap();
                    let result = match req["method"].as_str().unwrap_or("") {
                        "machine.list" => json!({"machines": []}),
                        "terminal.list" => json!({"terminals": []}),
                        "doc.get" => match req["params"]["name"].as_str().unwrap_or("") {
                            "backlot" => json!({"value": summary_json(), "version": 1}),
                            n if n == CAT_DOC_NAME => {
                                json!({"value": {"v": 1, "session": "backlot", "studios": []}, "version": 1})
                            }
                            n if n == LEASE_DOC_NAME => {
                                json!({"value": {"v": LEASE_SCHEMA, "session": "backlot", "pid": 4242, "renewed_ms": now_ms, "ttl_ms": 20_000}, "version": 1})
                            }
                            _ => json!({"value": null, "version": 0}),
                        },
                        _ => serde_json::Value::Null,
                    };
                    let payload = json!({"jsonrpc": "2.0", "id": req["id"], "result": result});
                    let frame = Frame::data(0, serde_json::to_vec(&payload).unwrap()).encode();
                    if cw.write_all(&frame).await.is_err() {
                        break;
                    }
                }
            });
            hc_proto::client::Client::open(read, write, None).await
        })
    });
    let sub: OpenSub = Arc::new(|params| {
        Box::pin(async move {
            let (mut reader, mut cw, read, write) = open_duplex();
            tokio::spawn(async move {
                if !handshake(&mut reader, &mut cw, false).await {
                    return;
                }
                if let Ok(Some(sub_line)) = reader.read_line().await {
                    let sub_req: serde_json::Value = serde_json::from_slice(&sub_line).unwrap();
                    let reply = json_line(
                        json!({"jsonrpc": "2.0", "id": sub_req["id"], "result": {"seq": 1, "terminals": []}}),
                    );
                    if cw.write_all(&reply).await.is_ok() {
                        let _hold = (reader, cw);
                        std::future::pending::<()>().await;
                    }
                }
            });
            match Subscription::open(read, write, None, &params).await {
                Ok(s) => SubAttempt::Subscribed(Box::new(s)),
                Err(e) => SubAttempt::Failed(e),
            }
        })
    });
    (rpc, sub)
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn idle_server_client_redraws_on_lease_expiry_wake_without_core_events() {
    use std::sync::atomic::Ordering;

    let now_ms = 1_000_000u64;
    let (rpc, sub) = lease_rpc_and_sub_openers(now_ms);
    let watcher = Watcher::with_openers(rpc, sub, crate::cli::watch_params_for(true));
    let config = crate::config::Config::default();
    let shell = ClientShellConfig::from_config(&config, None, None, std::path::PathBuf::new());
    let counters = Arc::new(Probe::default());
    let mut app = App::new(
        watcher,
        Arc::new(|_| Box::pin(std::future::pending())),
        config.live_keybinds(),
        shell,
        counters.clone(),
    );
    app.use_tokio_clock();
    app.dismiss_opening();
    app.stub_cli_probes();
    app.set_lease_clock_base(now_ms);

    tokio::time::timeout(Duration::from_secs(5), async {
        while !app.machine_stage_running(None) || !app.server_mode() {
            app.watcher.changed_since(app.seen).await;
            app.on_view();
            app.seen = app.watcher.version();
        }
    })
    .await
    .expect("watcher should deliver initial backlot-cat and backlot-lease");

    app.hollywood.mode = crate::hollywood::LayerMode::Expanded;
    app.area = (160, 24);
    app.hollywood.selected = Some(crate::hollywood::Target::Stage(None, false));
    app.sync_studio();
    assert!(app.machine_stage_running(None));
    assert!(app.lease_expiry_deadline.is_some());
    assert!(app.server_mode());

    let mut pre = Terminal::new(TestBackend::new(160, 24)).unwrap();
    let now = app.now();
    pre.draw(|f| draw::draw(&mut app, f, now)).unwrap();
    let healthy = screen_lines(pre.backend()).join("\n");
    assert!(
        !healthy.contains("server stopped") && !healthy.contains("SERVER STOPPED"),
        "{healthy}"
    );
    maybe_dump_frame("healthy_160x24", &healthy);

    let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();
    let (ui_tx, mut ui) = mpsc::channel(1);
    let (_reply_tx, mut replies) = mpsc::channel(1);
    let driver = tokio::spawn(async move {
        while counters.draws.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        let draws_before = counters.draws.load(Ordering::Relaxed);
        tokio::time::advance(Duration::from_millis(20_100)).await;
        while counters.draws.load(Ordering::Relaxed) == draws_before {
            tokio::task::yield_now().await;
        }
        drop(ui_tx);
    });
    let fut = app.run(&mut terminal, &mut ui, &mut replies);
    tokio::time::timeout(Duration::from_secs(60), fut)
        .await
        .unwrap()
        .unwrap();
    driver.await.unwrap();

    assert!(!app.machine_stage_running(None));
    assert!(!app.hollywood_status()(None).1);
    assert!(app.machine_server_stopped(None));
    assert!(app.server_mode());
    let text = screen_lines(terminal.backend()).join("\n");
    maybe_dump_frame("expired_160x24", &text);
    assert!(text.contains("server stopped"), "{text}");
}
