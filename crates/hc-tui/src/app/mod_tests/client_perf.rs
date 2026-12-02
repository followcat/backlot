//! Realistic studio-chrome frame-cost measurement. Ignored in the
//! normal suite because it uses wall-clock idle time.

use super::*;
use crate::studio::StudioKey;

fn perf_summary() -> serde_json::Value {
    let studios: Vec<_> = (1..=9)
        .map(|n| {
            serde_json::json!({
                "id": format!("acme-shop-{n}"),
                "title": format!("Acme shop {n}"),
                "state": "live",
                "requirement_version": 3,
                "mode": "standard",
                "open_reviews": n % 2,
                "waiting": n % 3,
                "next": "deliver task-1",
                "roles": [
                    { "role": "producer", "name": "producer", "terminal": "t1", "state": "live", "work": "working", "doing": "coordinate delivery" },
                    { "role": "director", "name": "director", "terminal": "t2", "state": "live", "work": "waiting" },
                    { "role": "writer", "name": "writer", "terminal": "t3", "state": "live" },
                    { "role": "actor-alice", "name": "alice", "terminal": "t4", "runner": "runner", "model": "model", "state": "live", "work": "working", "task": "task-1", "priority": "normal", "doing": "writes code" },
                    { "role": "actor-bob", "name": "bob", "terminal": "t5", "state": "live", "work": "blocked", "task": "task-2", "priority": "low" }
                ],
                "outward_cards": [{
                    "id": format!("c{n}"),
                    "role": "writer",
                    "command": "git push origin HEAD:main",
                    "rule": "protected branch 'main'",
                    "why": "release_main",
                    "repo": "/home/user/repo",
                    "remote_url": "git@host-a:acme-shop/app.git",
                    "commits": ["abc1234 feat: ship outward ui"],
                    "commits_total": 1
                }]
            })
        })
        .collect();
    let value = serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1,
        "studios": studios,
        "hollywood": {
            "state": "live",
            "runner": "runner",
            "model": "model",
            "headline": "hollywood coordinating nine studios",
            "exchange": [
                { "seq": 5, "who": "hollywood", "to": "user", "kind": "report", "ts_ms": 1_700_000_050_000u64, "text": "hollywood status report" }
            ],
            "cards": [
                { "id": "c1", "studio": "acme-shop-1", "action": "git push origin HEAD:main", "why": "release_main", "ts_ms": 1_700_000_055_000u64 },
                { "id": "c2", "studio": "acme-shop-2", "action": "pause task-1", "why": "loop check", "ts_ms": 1_700_000_056_000u64 }
            ]
        }
    });
    value
}

fn perf_terminals_json() -> Vec<serde_json::Value> {
    let mut terms = Vec::new();
    for (index, address) in ["t1", "t2", "t3", "t4", "t5"].into_iter().enumerate() {
        let mut term = crate::sidebar::fixture::term(address);
        term.pid = Some(1);
        term.created_ms = index as u64;
        term.labels
            .insert("herdr.space".into(), format!("space-{address}"));
        term.labels.insert("herdr.tab".into(), "tab".into());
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

/// A live in-memory core for the realistic scene. Unlike the old harness,
/// the summary and inventory enter through the real watcher rather than
/// being overwritten by `App::run`'s initial watcher load.
fn spawn_perf_core(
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

fn realistic_app() -> App {
    let (rpc, sub) = spawn_perf_core(perf_summary(), perf_terminals_json());
    let watcher = Watcher::with_openers(rpc, sub, crate::cli::watch_params_for(false));
    let mut app = app_over(watcher, false);
    // Pane attachment is not the cost under measurement. Park it like
    // the other runtime tests instead of panicking in spawned tasks.
    app.open_attach = Arc::new(|_| Box::pin(std::future::pending()));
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
    app.sheet = Some(crate::sheet::Sheet::new(
        StudioKey::local("acme-shop-1"),
        Some("task-1".into()),
        1,
    ));
    app.area = (200, 55);
    app.opening_finish_anim();
    app
}

fn reset_probe(probe: &Probe) {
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
}

/// Linux process CPU time (user + system) in seconds. The ignored harness
/// runs alone, so this is the client process plus its small in-memory fake
/// core — an upper bound for the client itself.
fn process_cpu_seconds() -> f64 {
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

#[derive(Debug)]
struct SceneMeasurement {
    label: &'static str,
    elapsed: f64,
    frames: u64,
    draws: u64,
    frame_ms: f64,
    frame_cpu_pct: f64,
    process_cpu_pct: f64,
    panel_ms: f64,
    hollywood_ms: f64,
    sheet_ms: f64,
    panel_hits: u64,
    panel_misses: u64,
    hollywood_hits: u64,
    hollywood_misses: u64,
}

async fn measure_scene(label: &'static str, legacy: bool) -> SceneMeasurement {
    crate::studio::glyphs::set_panel_spin_override_ms(if legacy { 120 } else { 0 });
    crate::app::composition_cache::set_composition_cache_enabled(!legacy);
    let mut app = realistic_app();
    let probe = Arc::clone(&app.probe);
    let (tx, mut rx) = mpsc::channel::<UiEvent>(1);
    let (_rep_tx, mut replies) = mpsc::channel::<crate::host::HostReply>(1);
    let (start_tx, start_rx) = tokio::sync::oneshot::channel();
    let (end_tx, end_rx) = tokio::sync::oneshot::channel();
    let reset_probe_at = Arc::clone(&probe);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
        reset_probe(&reset_probe_at);
        let _ = start_tx.send((std::time::Instant::now(), process_cpu_seconds()));
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        let _ = end_tx.send((std::time::Instant::now(), process_cpu_seconds()));
        drop(tx);
    });

    let mut term = Terminal::new(ratatui::backend::TestBackend::new(200, 55)).unwrap();
    app.run(&mut term, &mut rx, &mut replies).await.unwrap();
    let (started, cpu_started) = start_rx.await.unwrap();
    let (ended, cpu_ended) = end_rx.await.unwrap();
    let elapsed = ended.duration_since(started).as_secs_f64();
    let cpu_pct = ((cpu_ended - cpu_started) / elapsed * 100.0).max(0.0);

    use std::sync::atomic::Ordering::Relaxed;
    let frames = probe.frames.load(Relaxed);
    let layout = probe.layout_ns.load(Relaxed);
    let draw = probe.draw_ns.load(Relaxed);
    let frame_ms = if frames == 0 {
        0.0
    } else {
        (layout + draw) as f64 / frames as f64 / 1e6
    };
    let frame_cpu_pct = (layout + draw) as f64 / 1e9 / elapsed * 100.0;
    let spinner_visible = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
        .iter()
        .any(|spinner| {
            term.backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.symbol() == *spinner)
        });
    let machines = app.panel_summaries().len();
    assert!(
        machines > 0,
        "{label}: published backlot view did not stay live"
    );
    assert!(
        app.panel_hits.working_drawn || app.hollywood_hits.working_drawn,
        "{label}: no working mark was drawn"
    );
    assert!(spinner_visible, "{label}: no spinner glyph is visible");

    let measurement = SceneMeasurement {
        label,
        elapsed,
        frames,
        draws: probe.draws.load(Relaxed),
        frame_ms,
        frame_cpu_pct,
        process_cpu_pct: cpu_pct,
        panel_ms: probe.panel_ns.load(Relaxed) as f64 / 1e6,
        hollywood_ms: probe.hollywood_ns.load(Relaxed) as f64 / 1e6,
        sheet_ms: probe.sheet_ns.load(Relaxed) as f64 / 1e6,
        panel_hits: probe.panel_cache_hits.load(Relaxed),
        panel_misses: probe.panel_cache_misses.load(Relaxed),
        hollywood_hits: probe.hollywood_cache_hits.load(Relaxed),
        hollywood_misses: probe.hollywood_cache_misses.load(Relaxed),
    };
    crate::studio::glyphs::set_panel_spin_override_ms(0);
    crate::app::composition_cache::set_composition_cache_enabled(true);
    measurement
}

/// Spinner, queued-work cues and the opening card share one animation
/// quantum capped at four ticks a second. This is a counter/constant
/// test, not a wall-clock assertion.
#[test]
fn studio_chrome_animation_clock_is_shared_and_capped() {
    assert_eq!(crate::app::panel::PANEL_SPIN, crate::opening::FRAME);
    assert_eq!(
        crate::app::panel::PANEL_SPIN,
        crate::studio::glyphs::ANIMATION_TICK
    );
    assert!(crate::app::panel::PANEL_SPIN >= std::time::Duration::from_millis(250));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "wall-clock frame measurement"]
async fn realistic_studio_scene_idle_frame_cost() {
    let before = measure_scene("before", true).await;
    let after = measure_scene("after", false).await;
    for m in [&before, &after] {
        println!(
            "client-scene-{} elapsed_s={:.3} frames={} draws={} idle_fps={:.2} frame_ms={:.3} frame_cpu_pct={:.2} process_cpu_pct={:.2} panel_ms={:.3} hollywood_ms={:.3} sheet_ms={:.3} panel_hits={} panel_misses={} hollywood_hits={} hollywood_misses={}",
            m.label,
            m.elapsed,
            m.frames,
            m.draws,
            m.frames as f64 / m.elapsed,
            m.frame_ms,
            m.frame_cpu_pct,
            m.process_cpu_pct,
            m.panel_ms,
            m.hollywood_ms,
            m.sheet_ms,
            m.panel_hits,
            m.panel_misses,
            m.hollywood_hits,
            m.hollywood_misses,
        );
    }
    assert!(before.frames > 0);
    assert!(after.frames > 0);
    assert!(
        after.frames as f64 / after.elapsed <= 4.2,
        "after exceeds the 4 Hz animation cap: {after:?}"
    );
    assert!(
        after.panel_hits + after.hollywood_hits > 0,
        "after never reused a cached animation composition: {after:?}"
    );
}
