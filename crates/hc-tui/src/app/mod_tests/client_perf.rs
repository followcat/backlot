//! Realistic studio-chrome performance measurement. Ignored in the
//! normal suite because it uses wall-clock time; its assertions cover
//! scene validity and scheduling shape, not machine-dependent speed.

use super::client_perf_scene::{
    process_cpu_seconds, realistic_app, reset_probe, spawn_attach_driver,
};
use super::*;
use crate::app::input::TerminalKey;
use hc_vt::{Action, Key, KeyInput, Mods};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Idle,
    PaneData,
    ForwardedKeys,
    UiKeys,
}

impl Scenario {
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::PaneData => "pane-data",
            Self::ForwardedKeys => "forwarded-keys",
            Self::UiKeys => "ui-keys",
        }
    }
}

fn backspace(action: Action) -> TerminalKey {
    let mut key = TerminalKey::new(KeyInput {
        key: Key::Backspace,
        mods: Mods::NONE,
        action,
    });
    key.physical_identity_hint = true;
    key
}

#[derive(Debug)]
struct SceneMeasurement {
    label: String,
    elapsed: f64,
    frames: u64,
    draws: u64,
    frame_ms: f64,
    frame_cpu_pct: f64,
    process_cpu_pct: f64,
    panel_ms: f64,
    hollywood_ms: f64,
    sheet_ms: f64,
    shell_ms: f64,
    pane_ms: f64,
    overlay_ms: f64,
    panel_hits: u64,
    panel_misses: u64,
    hollywood_hits: u64,
    hollywood_misses: u64,
    input_events: u64,
    input_ms: f64,
    key_context_ms: f64,
    repeat_plan_ms: f64,
    pane_events: u64,
    pane_event_ms: f64,
    input_turns: u64,
    input_housekeeping_ms: f64,
    input_draw_ms: f64,
    input_post_draw_ms: f64,
    input_frames: u64,
    pane_turns: u64,
    pane_housekeeping_ms: f64,
    pane_draw_ms: f64,
    pane_post_draw_ms: f64,
    pane_frames: u64,
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

async fn measure_scene(legacy: bool, scenario: Scenario) -> SceneMeasurement {
    crate::studio::glyphs::set_panel_spin_override_ms(if legacy { 120 } else { 0 });
    crate::app::composition_cache::set_composition_cache_enabled(!legacy);
    crate::app::composition_cache::set_stale_render_guard(false);
    let (mut app, attach_rx) = realistic_app();
    if scenario == Scenario::UiKeys {
        app.hollywood.input = crate::chrome::text_editor::TextEditor::new(
            "a long compose draft whose text should shrink",
            false,
        )
        .with_multiline(true);
        app.hollywood.editing = true;
    }
    app.panel.focused = false;
    let probe = Arc::clone(&app.probe);
    spawn_attach_driver(attach_rx);
    let (tx, mut rx) = mpsc::channel::<UiEvent>(128);
    let (_rep_tx, mut replies) = mpsc::channel::<crate::host::HostReply>(1);
    let (start_tx, start_rx) = tokio::sync::oneshot::channel();
    let (end_tx, end_rx) = tokio::sync::oneshot::channel();
    let driver_probe = Arc::clone(&probe);
    let input_driver = tokio::spawn(async move {
        // Startup publishes, attaches and paints first. A key press ahead of
        // the measured repeats installs the lease the repeats re-use.
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        if matches!(scenario, Scenario::ForwardedKeys | Scenario::UiKeys) {
            let _ = tx.send(UiEvent::Key(backspace(Action::Press))).await;
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
        }
        reset_probe(&driver_probe);
        let _ = start_tx.send((std::time::Instant::now(), process_cpu_seconds()));
        match scenario {
            Scenario::Idle | Scenario::PaneData => {
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            }
            Scenario::ForwardedKeys | Scenario::UiKeys => {
                for _ in 0..30 {
                    let _ = tx.send(UiEvent::Key(backspace(Action::Repeat))).await;
                    tokio::time::sleep(std::time::Duration::from_millis(33)).await;
                }
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            }
        }
        let _ = end_tx.send((std::time::Instant::now(), process_cpu_seconds()));
        drop(tx);
    });

    let mut term = Terminal::new(ratatui::backend::TestBackend::new(200, 55)).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(6),
        app.run(&mut term, &mut rx, &mut replies),
    )
    .await
    .expect("measurement app loop hung")
    .unwrap();
    input_driver.await.unwrap();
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
        "{}: published backlot view did not stay live",
        scenario.label()
    );
    assert!(
        app.panel_hits
            .rows
            .iter()
            .any(|(_, target)| matches!(target, crate::panel::Target::Studio(_))),
        "{}: the Lot drew no studio rows",
        scenario.label()
    );
    assert!(
        app.hollywood_hits
            .rows
            .iter()
            .any(|(_, target)| matches!(target, crate::hollywood::Target::Card(_))),
        "{}: Hollywood drew no cards",
        scenario.label()
    );
    assert!(
        app.panel_hits.working_drawn || app.hollywood_hits.working_drawn,
        "{}: no working mark was drawn",
        scenario.label()
    );
    assert!(
        spinner_visible,
        "{}: the visible pane's spinner glyph is absent",
        scenario.label()
    );
    if scenario == Scenario::PaneData {
        assert!(
            probe.pane_events.load(Relaxed) >= 8,
            "{}: too few pane DATA events reached the loop: {probe:?}",
            scenario.label()
        );
    }

    let input = crate::app::wake::WakeKind::Input as usize;
    let pane = crate::app::wake::WakeKind::Pane as usize;
    let measurement = SceneMeasurement {
        label: format!(
            "{}-{}",
            if legacy { "before" } else { "after" },
            scenario.label()
        ),
        elapsed,
        frames,
        draws: probe.draws.load(Relaxed),
        frame_ms,
        frame_cpu_pct,
        process_cpu_pct: cpu_pct,
        panel_ms: ms(probe.panel_ns.load(Relaxed)),
        hollywood_ms: ms(probe.hollywood_ns.load(Relaxed)),
        sheet_ms: ms(probe.sheet_ns.load(Relaxed)),
        shell_ms: ms(probe.shell_ns.load(Relaxed)),
        pane_ms: ms(probe.pane_ns.load(Relaxed)),
        overlay_ms: ms(probe.overlay_ns.load(Relaxed)),
        panel_hits: probe.panel_cache_hits.load(Relaxed),
        panel_misses: probe.panel_cache_misses.load(Relaxed),
        hollywood_hits: probe.hollywood_cache_hits.load(Relaxed),
        hollywood_misses: probe.hollywood_cache_misses.load(Relaxed),
        input_events: probe.input_events.load(Relaxed),
        input_ms: ms(probe.input_ns.load(Relaxed)),
        key_context_ms: ms(probe.key_context_ns.load(Relaxed)),
        repeat_plan_ms: ms(probe.repeat_plan_ns.load(Relaxed)),
        pane_events: probe.pane_events.load(Relaxed),
        pane_event_ms: ms(probe.pane_event_ns.load(Relaxed)),
        input_turns: probe.wake_kinds[input].load(Relaxed),
        input_housekeeping_ms: ms(probe.housekeeping_wake_ns[input].load(Relaxed)),
        input_draw_ms: ms(probe.draw_wake_ns[input].load(Relaxed)),
        input_post_draw_ms: ms(probe.post_draw_sync_wake_ns[input].load(Relaxed)),
        input_frames: probe.frames_wake[input].load(Relaxed),
        pane_turns: probe.wake_kinds[pane].load(Relaxed),
        pane_housekeeping_ms: ms(probe.housekeeping_wake_ns[pane].load(Relaxed)),
        pane_draw_ms: ms(probe.draw_wake_ns[pane].load(Relaxed)),
        pane_post_draw_ms: ms(probe.post_draw_sync_wake_ns[pane].load(Relaxed)),
        pane_frames: probe.frames_wake[pane].load(Relaxed),
    };
    crate::studio::glyphs::set_panel_spin_override_ms(0);
    crate::app::composition_cache::set_composition_cache_enabled(true);
    crate::app::composition_cache::set_stale_render_guard(true);
    measurement
}

fn print_measurement(m: &SceneMeasurement) {
    println!(
        "perf3 {} elapsed_s={:.3} frames={} draws={} frame_ms={:.3} frame_cpu_pct={:.2} process_cpu_pct={:.2} panel_ms={:.3} hollywood_ms={:.3} sheet_ms={:.3} shell_ms={:.3} pane_ms={:.3} overlay_ms={:.3} panel_hits={} panel_misses={} hollywood_hits={} hollywood_misses={}",
        m.label,
        m.elapsed,
        m.frames,
        m.draws,
        m.frame_ms,
        m.frame_cpu_pct,
        m.process_cpu_pct,
        m.panel_ms,
        m.hollywood_ms,
        m.sheet_ms,
        m.shell_ms,
        m.pane_ms,
        m.overlay_ms,
        m.panel_hits,
        m.panel_misses,
        m.hollywood_hits,
        m.hollywood_misses,
    );
    println!(
        "perf3 {} input_events={} input_ms={:.3} key_context_ms={:.3} repeat_plan_ms={:.3} pane_events={} pane_event_ms={:.3} input_turns={} input_housekeeping_ms={:.3} input_draw_ms={:.3} input_post_draw_ms={:.3} input_frames={} pane_turns={} pane_housekeeping_ms={:.3} pane_draw_ms={:.3} pane_post_draw_ms={:.3} pane_frames={}",
        m.label,
        m.input_events,
        m.input_ms,
        m.key_context_ms,
        m.repeat_plan_ms,
        m.pane_events,
        m.pane_event_ms,
        m.input_turns,
        m.input_housekeeping_ms,
        m.input_draw_ms,
        m.input_post_draw_ms,
        m.input_frames,
        m.pane_turns,
        m.pane_housekeeping_ms,
        m.pane_draw_ms,
        m.pane_post_draw_ms,
        m.pane_frames,
    );
}

/// Spinner, queued-work cues and the opening card share one animation
/// quantum capped at four ticks a second. This is a counter/constant
/// test, not a wall-clock assertion.
#[test]
fn studio_chrome_animation_clock_is_shared_and_capped() {
    let panel_spin = crate::studio::glyphs::panel_spin_interval();
    assert_eq!(panel_spin, crate::opening::FRAME);
    assert_eq!(panel_spin, crate::studio::glyphs::ANIMATION_TICK);
    assert!(panel_spin >= std::time::Duration::from_millis(250));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "wall-clock frame measurement"]
async fn realistic_studio_scene_idle_frame_cost() {
    let before = measure_scene(true, Scenario::Idle).await;
    let after = measure_scene(false, Scenario::Idle).await;
    for m in [&before, &after] {
        print_measurement(m);
    }
    assert!(before.frames > 0);
    assert!(after.frames > 0);
    assert!(
        after.frames as f64 / after.elapsed <= 14.5,
        "after exceeds the pane data plus shared 4 Hz animation cadence: {after:?}"
    );
    assert!(
        after.panel_hits + after.hollywood_hits > 0,
        "after never reused a cached animation composition: {after:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "wall-clock per-turn measurement"]
async fn realistic_studio_scene_turn_costs() {
    for scenario in [
        Scenario::PaneData,
        Scenario::ForwardedKeys,
        Scenario::UiKeys,
    ] {
        print_measurement(&measure_scene(true, scenario).await);
        print_measurement(&measure_scene(false, scenario).await);
    }
}
