//! Server-managed machines (`server-pointer.json`):
//! - Call Sheet shows `SERVER STOPPED <machine>`, lot shows `server down [s]`
//!   (and `server stopped · s start` on expanded blocks), toast shows `[s] start server`.
//! - `s` dispatches `backlot server start --session <session>` on that machine,
//!   never `stage start`, even when `backlot-cat` is present, with no failure modal.
//! - Plain machines remain unchanged (`STAGE STOPPED` / `stage down [s]` / `stage start`).

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use backlot_stage::config::HollywoodCfg;
use backlot_stage::server_lock::{POINTER_FILE, ServerPointer};
use hc_proto::endpoint::{Endpoint, Local, Remote};
use hc_proto::frame::Kind;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::server_doc_fake::catalog_json;
use super::studio_machines::two_machine_studio_app;
use super::*;
use crate::app::input::UiEvent;
use crate::hollywood::{LayerMode, Target as HTarget};
use crate::panel::{PanelMode, Target as PTarget};
use crate::studio::StudioKey;
use crate::test_support::TestDir;
use crate::testcore;

type Recorded = Arc<Mutex<Vec<(Option<String>, Vec<String>)>>>;

fn record_ns_runner() -> (Recorded, crate::app::new_studio::NsRun) {
    let sink = Arc::new(Mutex::new(Vec::<(Option<String>, Vec<String>)>::new()));
    let sink_cb = sink.clone();
    let runner: crate::app::new_studio::NsRun = Arc::new(move |machine, argv, _stdin| {
        sink_cb.lock().unwrap().push((machine, argv));
        Box::pin(async { Ok("started".to_owned()) })
    });
    (sink, runner)
}

fn action_calls(recorded: &Recorded) -> Vec<(Option<String>, Vec<String>)> {
    recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, argv)| !(argv.len() >= 2 && argv[0] == "studio" && argv[1] == "list"))
        .cloned()
        .collect()
}

fn press_key(app: &mut App, k: hc_vt::Key) {
    app.on_input(
        UiEvent::Key(term_key(k, hc_vt::Mods::NONE, hc_vt::Action::Press)),
        app.area.0,
    );
}

fn drop_terminal(app: &mut App, address: &str) {
    let terms: Vec<_> = app
        .view
        .inventory
        .terminals()
        .values()
        .filter(|t| t.address != address)
        .cloned()
        .collect();
    app.view.inventory_mut().replace(2, terms);
}

fn hw_cfg() -> HollywoodCfg {
    HollywoodCfg {
        runner: "fake".into(),
        model: "model-h".into(),
        effort: None,
        default_cast: None,
        key: None,
        compact_tokens: None,
    }
}

fn enable_hollywood(app: &mut App) {
    app.set_hollywood(Ok(Some(hw_cfg())), std::path::Path::new("config.toml"));
    app.hollywood.mode = LayerMode::Expanded;
    app.area = (160, 28);
}

async fn pump_action(app: &mut App) {
    let reply = tokio::time::timeout(std::time::Duration::from_secs(2), app.action_rx.recv())
        .await
        .expect("action reply arrives")
        .expect("action channel open");
    app.on_action_reply(reply);
}

fn write_server_pointer(state_root: &std::path::Path, core_id: &str, session: &str) {
    let dir = state_root
        .join("backlot")
        .join(backlot_stage::store::sanitize(core_id));
    fs::create_dir_all(&dir).unwrap();
    let ptr = ServerPointer {
        version: 1,
        core_id: core_id.to_owned(),
        session: session.to_owned(),
        server_dir: state_root
            .join("backlot/server")
            .to_string_lossy()
            .into_owned(),
        adopted_ms: 1,
    };
    fs::write(
        dir.join(POINTER_FILE),
        serde_json::to_string_pretty(&ptr).unwrap(),
    )
    .unwrap();
}

/// Real `server-pointer.json` on disk under the local core dir:
/// - Local shows `SERVER STOPPED` (Call Sheet) and `server down [s]` / `server stopped · s start` (lot);
/// - Plain `host-b` stays `STAGE STOPPED` / `stage down [s]`;
/// - `s` dispatches `["server", "start", "--session", "srv-local"]` on `Local` with zero failure modal.
#[tokio::test]
async fn local_server_pointer_file_renders_server_stopped_and_starts_server() {
    let state_dir = TestDir::new("hctui-srvptr-local");
    write_server_pointer(state_dir.path(), "id-local", "srv-local");

    let mut vars = BTreeMap::new();
    vars.insert(
        "XDG_STATE_HOME".to_owned(),
        state_dir.path().to_string_lossy().into_owned(),
    );
    vars.insert(
        "HOME".to_owned(),
        state_dir.path().to_string_lossy().into_owned(),
    );

    let mut app = two_machine_studio_app();
    let (recorded, runner) = record_ns_runner();
    app.set_ns_run(runner);
    enable_hollywood(&mut app);
    drop_terminal(&mut app, "t9");
    drop_terminal(&mut app, "host-b/t9");
    app.set_server_env(vars);
    app.reconcile_published_view();

    // Call Sheet: SERVER STOPPED for Local, STAGE STOPPED for plain host-b;
    // selecting a studio frame expands the frame grid showing `server stopped · s start`.
    app.area = (160, 44);
    app.hollywood.selected = Some(HTarget::Stage(None, false));
    let sheet_text = screen_lines(&draw_to(&mut app, 160, 44)).join("\n");
    assert!(sheet_text.contains("SERVER STOPPED Local"), "{sheet_text}");
    assert!(!sheet_text.contains("STAGE STOPPED Local"), "{sheet_text}");
    assert!(sheet_text.contains("STAGE STOPPED host-b"), "{sheet_text}");

    app.hollywood.selected = Some(HTarget::Studio(StudioKey {
        machine: None,
        id: "acme-shop".into(),
    }));
    let frame_text = screen_lines(&draw_to(&mut app, 160, 44)).join("\n");
    assert!(frame_text.contains("◌ server stopped"), "{frame_text}");
    assert!(frame_text.contains("◌ stage stopped"), "{frame_text}");
    // Wider frame room shows `server stopped · s start`.
    let machines = app.panel_summaries();
    let local_studio = crate::panel::data::studio(
        &machines,
        &StudioKey {
            machine: None,
            id: "acme-shop".into(),
        },
    )
    .unwrap();
    let (_, word, _) = crate::hollywood::studio_line(
        local_studio.studio,
        crate::hollywood::Conn::Online,
        false,
        true,
        40,
        &app.shell.palette,
    );
    assert_eq!(word, "server stopped · s start");

    // Compact lot: make both studios calm & non-current so both render compact rows.
    app.hollywood.mode = LayerMode::Collapsed;
    app.panel.mode = PanelMode::Expanded;
    app.studio.current = None;
    let key_local = hc_proto::watch::DocKey {
        machine: None,
        name: "backlot".into(),
    };
    if let Some(doc) = app.view.documents_mut().get_mut(&key_local) {
        let mut d = (**doc).clone();
        d.value = json!({
            "schema": "backlot/1",
            "updated_ms": 1,
            "studios": [{
                "id": "acme-shop", "title": "Acme shop", "state": "live",
                "requirement_version": 1, "mode": "standard",
                "open_reviews": 0, "waiting": 0,
                "roles": [{ "role": "producer", "name": "producer", "state": "closed" }]
            }]
        });
        *doc = std::sync::Arc::new(d);
    }
    let key_remote = hc_proto::watch::DocKey {
        machine: Some("host-b".into()),
        name: "backlot".into(),
    };
    if let Some(doc) = app.view.documents_mut().get_mut(&key_remote) {
        let mut d = (**doc).clone();
        d.value = json!({
            "schema": "backlot/1",
            "updated_ms": 2,
            "studios": [{
                "id": "beta-tools", "title": "Beta tools", "state": "live",
                "requirement_version": 1, "mode": "standard",
                "open_reviews": 0, "waiting": 0,
                "roles": [{ "role": "producer", "name": "producer", "state": "closed" }]
            }]
        });
        *doc = std::sync::Arc::new(d);
    }
    app.refresh_projection();
    let lot_text = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(lot_text.contains("server stopped · s start"), "{lot_text}");
    assert!(lot_text.contains("stage down [s]"), "{lot_text}");

    // Making `beta-tools` current & selected folds `acme-shop` into its compact row and expands `beta-tools`.
    app.studio.current = Some(StudioKey {
        machine: Some("host-b".into()),
        id: "beta-tools".into(),
    });
    app.panel.focused = true;
    app.panel.selected = Some(PTarget::Studio(StudioKey {
        machine: Some("host-b".into()),
        id: "beta-tools".into(),
    }));
    let lot_compact = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(lot_compact.contains("server down [s]"), "{lot_compact}");
    assert!(
        lot_compact.contains("stage stopped · s start"),
        "{lot_compact}"
    );
    app.panel.focused = false;
    app.panel.mode = PanelMode::Closed;

    // Dispatch `s` from Call Sheet SERVER STOPPED row on Local -> server start --session srv-local.
    recorded.lock().unwrap().clear();
    app.hollywood.mode = LayerMode::Expanded;
    app.hollywood.selected = Some(HTarget::Stage(None, false));
    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;

    let calls = action_calls(&recorded);
    assert_eq!(
        calls,
        vec![(
            None,
            vec![
                "server".to_owned(),
                "start".to_owned(),
                "--session".to_owned(),
                "srv-local".to_owned(),
            ]
        )],
        "must run `backlot server start --session srv-local`, never `stage start`"
    );
    assert!(app.notice.is_none(), "expected no error notice");
    let toast = app.action_toast.as_ref().expect("action toast");
    assert!(
        !toast.fail,
        "must not fail: {} / {}",
        toast.title, toast.body
    );

    // Plain host-b still dispatches `stage start`.
    recorded.lock().unwrap().clear();
    app.hollywood.selected = Some(HTarget::Stage(Some("host-b".into()), false));
    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;
    assert_eq!(
        action_calls(&recorded),
        vec![(
            Some("host-b".to_owned()),
            vec!["stage".to_owned(), "start".to_owned()]
        )]
    );
}

/// Remote `machine.exec` probe discovers `server-pointer.json` on `host-b`,
/// renders `SERVER STOPPED host-b`, and `s` on the Call Sheet / Panel dispatches
/// `server start --session remote-srv` to `host-b` (while a plain `machine.exec`
/// empty result leaves `host-b` as `STAGE STOPPED` + `stage start`).
#[tokio::test]
async fn remote_machine_exec_probe_detects_server_pointer_and_starts_remote_server() {
    let ptr = ServerPointer {
        version: 1,
        core_id: "id-host-b".to_owned(),
        session: "remote-srv".to_owned(),
        server_dir: "/home/user/.local/state/backlot/server".to_owned(),
        adopted_ms: 42,
    };
    let ptr_json = serde_json::to_string(&ptr).unwrap();
    let seen_probes = Arc::new(Mutex::new(Vec::<(Option<String>, String)>::new()));
    let return_pointer = Arc::new(std::sync::atomic::AtomicBool::new(true));

    let (tx, rx) = mpsc::channel(16);
    let (rpc, _sub) = testcore::openers(tx);
    let probes_srv = seen_probes.clone();
    let return_srv = return_pointer.clone();
    testcore::spawn_fake(rx, move |mut core, framed| {
        let probes_srv = probes_srv.clone();
        let return_srv = return_srv.clone();
        let ptr_json = ptr_json.clone();
        Box::pin(async move {
            if !framed {
                return;
            }
            let methods = [
                "hello",
                "terminal.list",
                "machine.list",
                "machine.exec",
                "doc.get",
                "doc.set",
            ];
            core.answer_hello(true, &methods, &[]).await;
            while let Some(f) = core.try_read_frame().await {
                if f.channel != 0 || f.kind != Kind::Data {
                    continue;
                }
                let req: Value = serde_json::from_slice(&f.payload).unwrap();
                match req["method"].as_str().unwrap_or("") {
                    "machine.exec" => {
                        let on = req["params"]["on"].as_str().map(str::to_owned);
                        let line = req["params"]["line"].as_str().unwrap_or("").to_owned();
                        probes_srv.lock().unwrap().push((on, line));
                        let stdout = if return_srv.load(std::sync::atomic::Ordering::SeqCst) {
                            hc_proto::base64::encode(ptr_json.as_bytes())
                        } else {
                            String::new()
                        };
                        core.reply(
                            &req["id"],
                            json!({
                                "stdout": stdout,
                                "stderr": "",
                                "code": 0,
                                "timed_out": false,
                                "truncated": false,
                            }),
                        )
                        .await;
                    }
                    _ => core.reply(&req["id"], json!(null)).await,
                }
            }
        })
    });

    let mut app = two_machine_studio_app();
    let (recorded, runner) = record_ns_runner();
    app.set_ns_run(runner);
    app.set_operations(rpc);
    enable_hollywood(&mut app);
    drop_terminal(&mut app, "host-b/t9");
    app.sync_server_pointers();

    let probe = tokio::time::timeout(std::time::Duration::from_secs(2), app.sp_rx.recv())
        .await
        .expect("sp probe reply")
        .expect("sp channel open");
    assert_eq!(probe.machine.as_deref(), Some("host-b"));
    assert_eq!(probe.core_id, "id-host-b");
    app.on_sp_reply(probe);

    let probes = seen_probes.lock().unwrap().clone();
    assert!(
        probes
            .iter()
            .any(|(on, line)| on.as_deref() == Some("host-b") && line.contains("id-host-b")),
        "expected machine.exec probe for id-host-b on host-b: {probes:?}"
    );

    // Call Sheet shows `SERVER STOPPED host-b` and `s` sends `server start --session remote-srv` to host-b.
    app.hollywood.selected = Some(HTarget::Stage(Some("host-b".into()), false));
    let sheet_text = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(sheet_text.contains("SERVER STOPPED host-b"), "{sheet_text}");
    assert!(!sheet_text.contains("STAGE STOPPED host-b"), "{sheet_text}");

    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;
    assert_eq!(
        recorded.lock().unwrap().clone(),
        vec![(
            Some("host-b".to_owned()),
            vec![
                "server".to_owned(),
                "start".to_owned(),
                "--session".to_owned(),
                "remote-srv".to_owned(),
            ]
        )]
    );

    // Dock row on `beta-tools` also says `server stopped · s start` and dispatches `server start`.
    recorded.lock().unwrap().clear();
    app.hollywood.mode = LayerMode::Hidden;
    app.panel.mode = PanelMode::Expanded;
    app.panel.focused = true;
    app.panel.selected = Some(PTarget::Studio(StudioKey {
        machine: Some("host-b".into()),
        id: "beta-tools".into(),
    }));
    let panel_text = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(
        panel_text.contains("server stopped · s start"),
        "{panel_text}"
    );
    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;
    assert_eq!(
        recorded.lock().unwrap().clone(),
        vec![(
            Some("host-b".to_owned()),
            vec![
                "server".to_owned(),
                "start".to_owned(),
                "--session".to_owned(),
                "remote-srv".to_owned(),
            ]
        )]
    );

    // Negative check: plain core (empty stdout from `machine.exec`) keeps `STAGE STOPPED` + `stage start`.
    recorded.lock().unwrap().clear();
    return_pointer.store(false, std::sync::atomic::Ordering::SeqCst);
    app.on_sp_reply(crate::app::server_pointer::ServerPointerProbe {
        machine: Some("host-b".into()),
        core_id: "id-host-b".into(),
        result: Some(None),
    });
    app.hollywood.mode = LayerMode::Expanded;
    app.hollywood.selected = Some(HTarget::Stage(Some("host-b".into()), false));
    let plain_text = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(plain_text.contains("STAGE STOPPED host-b"), "{plain_text}");
    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;
    assert_eq!(
        recorded.lock().unwrap().clone(),
        vec![(
            Some("host-b".to_owned()),
            vec!["stage".to_owned(), "start".to_owned()]
        )]
    );
}

/// Even when `backlot-cat` is present (`server_mode() == true`), a core carrying
/// `server-pointer.json` still offers `SERVER STOPPED` and `s` bypasses the
/// stopped server's request doc without clobbering `--session`.
#[tokio::test]
async fn server_managed_with_catalog_doc_starts_server_and_preserves_session_argv() {
    let mut app = two_machine_studio_app();
    let (recorded, runner) = record_ns_runner();
    app.set_ns_run(runner);
    enable_hollywood(&mut app);
    drop_terminal(&mut app, "t9");

    // Publish `backlot-cat` on the core as well (`server_mode() == true`).
    let cat_key = hc_proto::watch::DocKey {
        machine: None,
        name: backlot_model::req_wire::CAT_DOC_NAME.into(),
    };
    app.view.documents_mut().insert(
        cat_key,
        std::sync::Arc::new(hc_proto::watch::Document {
            value: catalog_json(true),
            version: 1,
            error: None,
            fetching: false,
        }),
    );
    app.set_server_pointer(
        None,
        Some(ServerPointer {
            version: 1,
            core_id: "id-local".to_owned(),
            session: "srv-cat".to_owned(),
            server_dir: "/home/user/.local/state/backlot/server".to_owned(),
            adopted_ms: 1,
        }),
    );
    app.reconcile_published_view();

    assert!(app.server_mode());
    assert_eq!(app.panel.server_stopped_cmd, None);

    app.hollywood.selected = Some(HTarget::Stage(None, false));
    let sheet_text = screen_lines(&draw_to(&mut app, 160, 28)).join("\n");
    assert!(sheet_text.contains("SERVER STOPPED Local"), "{sheet_text}");

    recorded.lock().unwrap().clear();
    press_key(&mut app, hc_vt::Key::Char('s'));
    pump_action(&mut app).await;
    let non_index: Vec<_> = recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, argv)| {
            argv.first().map(String::as_str) == Some("server")
                || argv.first().map(String::as_str) == Some("stage")
        })
        .cloned()
        .collect();
    assert_eq!(
        non_index,
        vec![(
            None,
            vec![
                "server".to_owned(),
                "start".to_owned(),
                "--session".to_owned(),
                "srv-cat".to_owned(),
            ]
        )]
    );

    // Local argv resolution keeps `--session srv-cat` even in server mode and with
    // a different endpoint session; remote endpoints forward only `--remote <target>`.
    let server_argv = vec![
        "server".to_owned(),
        "start".to_owned(),
        "--session".to_owned(),
        "srv-cat".to_owned(),
    ];
    let local_ep = Endpoint::Local(Local {
        session: "other".into(),
        socket: "/tmp/s.sock".into(),
        holder_socket: "/tmp/s.h.sock".into(),
        state: "/tmp/state".into(),
        config: "/tmp/cfg.toml".into(),
    });
    assert_eq!(
        App::resolve_local_argv(
            Some(&local_ep),
            &["--session".into(), "other".into()],
            true,
            &server_argv,
        ),
        Some(server_argv.clone())
    );
    let remote_ep = Endpoint::Remote(Remote {
        target: "host-a".into(),
        session: "other".into(),
    });
    assert_eq!(
        App::resolve_local_argv(
            Some(&remote_ep),
            &[
                "--remote".into(),
                "host-a".into(),
                "--session".into(),
                "other".into(),
            ],
            true,
            &server_argv,
        ),
        Some(vec![
            "server".into(),
            "start".into(),
            "--session".into(),
            "srv-cat".into(),
            "--remote".into(),
            "host-a".into(),
        ])
    );
    assert_eq!(
        App::resolve_local_argv(
            Some(&local_ep),
            &["--session".into(), "other".into()],
            true,
            &["tell".into(), "producer".into()],
        ),
        None
    );
}

/// Menus, opening card, stopped toast, and running-server invariance on server-managed machines.
#[tokio::test]
async fn menus_opening_toast_and_running_server_behavior() {
    let mut app = two_machine_studio_app();
    let (recorded, runner) = record_ns_runner();
    app.set_ns_run(runner);
    app.set_server_pointer(
        None,
        Some(ServerPointer {
            version: 1,
            core_id: "id-local".to_owned(),
            session: "srv-ui".to_owned(),
            server_dir: "/home/user/.local/state/backlot/server".to_owned(),
            adopted_ms: 1,
        }),
    );

    // While server is running, Machine menu still offers Restart / Stop stage unchanged.
    let live_menu = app.machine_menu(&ClientEndpointId::Local);
    let live_labels: Vec<String> = live_menu.items().into_iter().map(|i| i.label).collect();
    assert!(
        live_labels.contains(&"Restart the stage".to_owned()),
        "{live_labels:?}"
    );
    assert!(
        live_labels.contains(&"Stop the stage…".to_owned()),
        "{live_labels:?}"
    );

    // Stop server -> Machine menu & Studio/Stage menus say Start the server / Start server.
    drop_terminal(&mut app, "t9");
    let down_menu = app.machine_menu(&ClientEndpointId::Local);
    let down_labels: Vec<String> = down_menu.items().into_iter().map(|i| i.label).collect();
    assert!(
        down_labels.contains(&"Start the server".to_owned()),
        "{down_labels:?}"
    );
    let mut stage_menu = crate::studio_menu::StudioMenu::stage(false);
    stage_menu.server_managed = true;
    assert_eq!(stage_menu.items()[0].label, "Start server");

    // Stopped action toast shows `[s] start server` / `server stopped` and `s` runs `server start`.
    let toast_action = crate::studio_cmds::priority(
        &StudioKey {
            machine: None,
            id: "acme-shop".into(),
        },
        "task-1",
        "high",
    );
    let id = app.actions.start(toast_action).unwrap();
    app.on_action_reply((id, Ok(String::new())));
    let toast = app.action_toast.as_ref().expect("stopped toast");
    assert_eq!(toast.body, "recorded on disk · server stopped");
    let text = screen_lines(&draw_to(&mut app, 120, 28)).join("\n");
    assert!(text.contains("[s] start server"), "{text}");
    assert!(app.action_toast_start());
    pump_action(&mut app).await;
    assert_eq!(
        recorded.lock().unwrap().clone(),
        vec![(
            None,
            vec![
                "server".to_owned(),
                "start".to_owned(),
                "--session".to_owned(),
                "srv-ui".to_owned(),
            ]
        )]
    );

    // Opening card renders `Start the server` when server-managed and stopped.
    let mut open_buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
    crate::opening::render_opening_server_managed(
        &mut open_buf,
        ratatui::layout::Rect::new(0, 0, 120, 40),
        &crate::chrome::palette::Palette::backlot(),
        crate::opening::OpeningOpts::default(),
        None,
        None,
        true,
    );
    let open_str: String = (0..40)
        .map(|y| {
            (0..120)
                .map(|x| open_buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(open_str.contains("Start the server"), "{open_str}");
}
