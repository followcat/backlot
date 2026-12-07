//! Realistic studio-scene fixture and in-memory attach wires for the
//! performance harness. Everything is loopback: no sockets, sessions or
//! filesystem state.

use super::*;

pub(super) fn perf_summary() -> serde_json::Value {
    let studios: Vec<_> = (1..=10)
        .map(|n| {
            let task_count = 30 + (n - 1) * 7;
            let tasks: Vec<_> = (1..=task_count)
                .map(|task| {
                    let status = match task % 5 {
                        0 => "accepted",
                        1 => "running",
                        2 => "created",
                        3 => "delivered",
                        _ => "created",
                    };
                    serde_json::json!({
                        "id": format!("task-{task}"),
                        "title": format!("Task {task} for studio {n}"),
                        "status": status,
                        "priority": match task % 3 { 0 => "high", 1 => "normal", _ => "low" },
                        "requirement_version": 3,
                        "rework_rounds": task % 2,
                        "rework_cap": 2,
                        "actor_role": (status == "running").then(|| format!("actor-{task}")),
                        "actor_name": (status == "running").then(|| format!("actor {task}")),
                        "latest_delivery": (status == "delivered" || status == "accepted").then_some(1),
                    })
                })
                .collect();
            serde_json::json!({
                "id": format!("acme-shop-{n}"),
                "title": format!("Acme shop {n}"),
                "state": "live",
                "requirement_version": 3,
                "mode": "standard",
                "open_reviews": n % 2,
                "waiting": n % 3,
                "next": "deliver task-1",
                "tasks_done": task_count / 3,
                "tasks_total": task_count,
                "actors_live": 2,
                "actors_cap": 4,
                "tasks": tasks,
                "roles": [
                    { "role": "producer", "name": "producer", "terminal": "t1", "state": "live", "work": "working", "doing": "coordinate delivery" },
                    { "role": "director", "name": "director", "terminal": "t2", "state": "live", "work": "waiting" },
                    { "role": "writer", "name": "writer", "terminal": "t3", "state": if n % 4 == 0 { "closed" } else { "live" }, "resumable": n % 4 == 0 },
                    { "role": "actor-alice", "name": "alice", "terminal": "t4", "runner": "runner", "model": "model", "state": "live", "work": if n % 2 == 0 { "working" } else { "waiting" }, "task": "task-1", "priority": "normal", "doing": "writes code" },
                    { "role": "actor-bob", "name": "bob", "terminal": "t5", "state": if n % 3 == 0 { "closed" } else { "live" }, "work": "blocked", "task": "task-2", "priority": "low", "resumable": n % 3 == 0 }
                ],
                "outward_cards": []
            })
        })
        .collect();
    let reports: Vec<_> = (1..=20)
        .map(|seq| {
            serde_json::json!({
                "seq": seq,
                "who": "hollywood",
                "to": "user",
                "kind": "report",
                "ts_ms": 1_700_000_000_000u64 + seq * 1000,
                "text": format!("hollywood status report {seq}")
            })
        })
        .collect();
    serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1,
        "studios": studios,
        "hollywood": {
            "state": "live",
            "runner": "runner",
            "model": "model",
            "headline": "hollywood coordinating ten studios",
            "exchange": reports,
            "cards": [
                { "id": "c1", "studio": "acme-shop-1", "action": "git push origin HEAD:main", "why": "release_main", "ts_ms": 1_700_000_055_000u64 },
                { "id": "c2", "studio": "acme-shop-2", "action": "pause task-1", "why": "loop check", "ts_ms": 1_700_000_056_000u64 },
                { "id": "c3", "studio": "acme-shop-3", "action": "accept task-2", "why": "review passed", "ts_ms": 1_700_000_057_000u64 }
            ]
        }
    })
}

pub(super) fn perf_terminals_json() -> Vec<serde_json::Value> {
    let mut terms = Vec::new();
    for (index, address) in ["t1", "t2", "t3", "t4", "t5"].into_iter().enumerate() {
        let mut term = crate::sidebar::fixture::term(address);
        term.pid = Some(1);
        term.created_ms = index as u64;
        term.labels.insert("herdr.space".into(), "work".into());
        term.labels.insert(
            "herdr.tab".into(),
            if address == "t1" {
                "main"
            } else {
                "background"
            }
            .into(),
        );
        terms.push(term);
    }
    let mut stage = crate::sidebar::fixture::term("t9");
    stage.name = Some("backlot-stage".into());
    stage.state = "live".into();
    terms.push(stage);
    terms
        .into_iter()
        .map(|term| serde_json::to_value(term).unwrap())
        .collect()
}

/// A live in-memory core for the realistic scene. The summary and
/// inventory enter through the real watcher rather than being overwritten
/// by `App::run`'s initial watcher load.
pub(super) fn spawn_perf_core(
    summary: serde_json::Value,
    terminals: Vec<serde_json::Value>,
) -> (hc_proto::watch::OpenRpc, hc_proto::watch::OpenSub) {
    let (tx, rx) = mpsc::channel(16);
    let (rpc, sub) = crate::testcore::openers(tx);
    crate::testcore::spawn_fake(rx, move |mut core, framed| {
        let summary = summary.clone();
        let terminals = terminals.clone();
        Box::pin(async move {
            if !framed {
                let snapshot = serde_json::json!({"seq": 1, "terminals": terminals.clone()});
                let _ = crate::testcore::serve_subscribe(&mut core, snapshot).await;
                futures_lite::future::pending::<()>().await;
                return;
            }
            core.answer_hello(true, crate::testcore::METHODS, &[]).await;
            while let Some(frame) = core.try_read_frame().await {
                if frame.channel != 0 || frame.kind != hc_proto::frame::Kind::Data {
                    continue;
                }
                let req: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
                let result = match req["method"].as_str().unwrap_or("") {
                    "machine.list" => serde_json::json!({"machines": []}),
                    "terminal.list" => serde_json::json!({"terminals": terminals.clone()}),
                    "doc.get" if req["params"]["name"] == "backlot" => {
                        serde_json::json!({"value": summary.clone(), "version": 1})
                    }
                    "doc.get" => serde_json::json!({"value": null, "version": 0}),
                    _ => serde_json::Value::Null,
                };
                core.reply(&req["id"], result).await;
            }
        })
    });
    (rpc, sub)
}

pub(super) type AttachAcceptance = (crate::testcore::FakeCore, hc_proto::terminal::AttachParams);

/// Serve every attach the app opens. The focused t1 active wire paints a
/// terminal-spinner line and then redraws it at 10 Hz; other wires stay
/// open so their client input never errors.
pub(super) fn spawn_attach_driver(mut accepted: mpsc::Receiver<AttachAcceptance>) {
    tokio::spawn(async move {
        let mut channel = 0u32;
        while let Some((mut core, params)) = accepted.recv().await {
            channel += 1;
            let channel = channel;
            tokio::spawn(async move {
                let terminal = serde_json::json!({
                    "address": params.terminal,
                    "labels": {"herdr.space": "work", "herdr.tab": "main"},
                    "argv": ["sh"],
                    "cwd": "/home/user",
                    "state": "live",
                    "created_ms": 1u64,
                    "screen": "exact",
                    "cols": params.cols.max(1),
                    "rows": params.rows.max(1),
                });
                core.serve_attach(crate::testcore::attach_result(channel, terminal, true))
                    .await;
                if params.terminal == "t1" && !params.observe && params.quiet_human_release {
                    core.send_stream(
                        channel,
                        hc_proto::frame::Kind::Data,
                        b"\x1b[?9001l\x1b[2J\x1b[H\xe2\xa0\x8b spin 0",
                    )
                    .await;
                    for tick in 1..=32u32 {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        let glyph =
                            ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][tick as usize % 10];
                        let bytes = format!("\r\x1b[K{glyph} spin {tick}").into_bytes();
                        core.send_stream(channel, hc_proto::frame::Kind::Data, &bytes)
                            .await;
                    }
                } else {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                }
            });
        }
    });
}

pub(super) fn realistic_app() -> (App, mpsc::Receiver<AttachAcceptance>) {
    let (rpc, sub) = spawn_perf_core(perf_summary(), perf_terminals_json());
    let watcher = Watcher::with_openers(rpc, sub, crate::cli::watch_params_for(false));
    let mut app = app_over(watcher, false);
    let (attach_tx, attach_rx) = mpsc::channel(16);
    app.open_attach = Arc::new(move |params| {
        let attach_tx = attach_tx.clone();
        Box::pin(async move {
            let (core, read, write) = crate::testcore::pair(64 * 1024);
            if attach_tx.send((core, params.clone())).await.is_err() {
                return Err(hc_proto::client::AttachError::Closed);
            }
            hc_proto::client::Attach::open(read, write, None, &params).await
        })
    });
    app.pane = pane::Pane::new(app.pane_tx.clone(), app.open_attach.clone());
    app.focused = Some("t1".into());
    app.set_hollywood(
        Ok(Some(backlot_stage::config::HollywoodCfg {
            runner: "runner".into(),
            model: "model".into(),
            effort: None,
            key: None,
            default_cast: None,
            compact_tokens: None,
        })),
        std::path::Path::new("config.toml"),
    );
    app.hollywood.mode = crate::hollywood::LayerMode::Expanded;
    app.panel.mode = crate::panel::PanelMode::Expanded;
    app.panel.focused = true;
    app.panel
        .expanded_blocks
        .insert(crate::studio::StudioKey::local("acme-shop-1"));
    app.sheet = Some(crate::sheet::Sheet::new(
        crate::studio::StudioKey::local("acme-shop-1"),
        Some("task-1".into()),
        1,
    ));
    app.area = (200, 55);
    app.opening_finish_anim();
    (app, attach_rx)
}

pub(super) fn reset_probe(probe: &Probe) {
    use std::sync::atomic::Ordering::Relaxed;
    probe.draws.store(0, Relaxed);
    probe.frames.store(0, Relaxed);
    probe.layout_ns.store(0, Relaxed);
    probe.draw_ns.store(0, Relaxed);
    probe.snapshot_ns.store(0, Relaxed);
    probe.shell_ns.store(0, Relaxed);
    probe.pane_ns.store(0, Relaxed);
    probe.overlay_ns.store(0, Relaxed);
    probe.panel_ns.store(0, Relaxed);
    probe.hollywood_ns.store(0, Relaxed);
    probe.sheet_ns.store(0, Relaxed);
    probe.panel_cache_hits.store(0, Relaxed);
    probe.panel_cache_misses.store(0, Relaxed);
    probe.hollywood_cache_hits.store(0, Relaxed);
    probe.hollywood_cache_misses.store(0, Relaxed);
    probe.input_events.store(0, Relaxed);
    probe.input_ns.store(0, Relaxed);
    probe.key_context_ns.store(0, Relaxed);
    probe.repeat_plan_ns.store(0, Relaxed);
    probe.pane_events.store(0, Relaxed);
    probe.pane_event_ns.store(0, Relaxed);
    probe.housekeeping_ns.store(0, Relaxed);
    probe.post_draw_sync_ns.store(0, Relaxed);
    probe.wakeups.store(0, Relaxed);
    for slot in probe
        .wake_kinds
        .iter()
        .chain(probe.dirty_marks.iter())
        .chain(probe.housekeeping_wake_ns.iter())
        .chain(probe.draw_wake_ns.iter())
        .chain(probe.post_draw_sync_wake_ns.iter())
        .chain(probe.frames_wake.iter())
    {
        slot.store(0, Relaxed);
    }
}

/// Linux process CPU time (user + system) in seconds.
pub(super) fn process_cpu_seconds() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    let Some((_, after_comm)) = stat.rsplit_once(')') else {
        return 0.0;
    };
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    let utime = fields
        .get(11)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let stime = fields
        .get(12)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    (utime + stime) as f64 / 100.0
}
