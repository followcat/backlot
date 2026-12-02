//! Realistic studio-chrome frame-cost measurement. Ignored in the
//! normal suite because it uses wall-clock idle time.

use super::*;
use crate::studio::StudioKey;
use hc_proto::watch::{DocKey, Document};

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
    serde_json::json!({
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
    })
}

fn realistic_app() -> App {
    let mut app = app_with(&["t1", "t2", "t3", "t4", "t5"]);
    app.set_plain(false);
    let mut stage = crate::sidebar::fixture::term("t9");
    stage.name = Some("backlot-stage".into());
    stage.state = "live".into();
    let mut terms: Vec<_> = app.view.inventory.terminals().values().cloned().collect();
    terms.push(stage);
    app.view.inventory_mut().replace(2, terms);
    app.view.documents_mut().insert(
        DocKey {
            machine: None,
            name: "backlot".into(),
        },
        Document {
            value: perf_summary(),
            ..Document::default()
        }
        .into(),
    );
    app.focused = Some("t1".into());
    app.sync_target();
    app.reconcile_published_view();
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
    app
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "wall-clock frame measurement"]
async fn realistic_studio_scene_idle_frame_cost() {
    let mut app = realistic_app();
    let probe = Arc::clone(&app.probe);
    let (tx, mut rx) = mpsc::channel::<UiEvent>(1);
    let (_rep_tx, mut replies) = mpsc::channel::<crate::host::HostReply>(1);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        drop(tx);
    });
    let mut term = Terminal::new(ratatui::backend::TestBackend::new(200, 55)).unwrap();
    let started = std::time::Instant::now();
    app.run(&mut term, &mut rx, &mut replies).await.unwrap();
    let elapsed = started.elapsed().as_secs_f64();
    let frames = probe.frames.load(std::sync::atomic::Ordering::Relaxed);
    let draws = probe.draws.load(std::sync::atomic::Ordering::Relaxed);
    let layout = probe.layout_ns.load(std::sync::atomic::Ordering::Relaxed);
    let draw = probe.draw_ns.load(std::sync::atomic::Ordering::Relaxed);
    let snapshot = probe.snapshot_ns.load(std::sync::atomic::Ordering::Relaxed);
    let shell = probe.shell_ns.load(std::sync::atomic::Ordering::Relaxed);
    let panes = probe.pane_ns.load(std::sync::atomic::Ordering::Relaxed);
    let overlays = probe.overlay_ns.load(std::sync::atomic::Ordering::Relaxed);
    let panel = probe.panel_ns.load(std::sync::atomic::Ordering::Relaxed);
    let hollywood = probe
        .hollywood_ns
        .load(std::sync::atomic::Ordering::Relaxed);
    let sheet = probe.sheet_ns.load(std::sync::atomic::Ordering::Relaxed);
    println!(
        "client-scene elapsed_s={elapsed:.3} frames={frames} draws={draws} idle_fps={:.2} frame_ms={:.3} layout_ms={:.3} draw_ms={:.3} snapshot_ms={:.3} shell_ms={:.3} pane_ms={:.3} overlay_ms={:.3} panel_ms={:.3} hollywood_ms={:.3} sheet_ms={:.3}",
        frames as f64 / elapsed,
        if frames == 0 {
            0.0
        } else {
            (layout + draw) as f64 / frames as f64 / 1e6
        },
        layout as f64 / 1e6,
        draw as f64 / 1e6,
        snapshot as f64 / 1e6,
        shell as f64 / 1e6,
        panes as f64 / 1e6,
        overlays as f64 / 1e6,
        panel as f64 / 1e6,
        hollywood as f64 / 1e6,
        sheet as f64 / 1e6,
    );
    assert!(frames > 0);
}
