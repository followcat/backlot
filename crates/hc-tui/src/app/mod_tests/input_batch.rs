//! Held-key repeats already queued together are one input wake and
//! one composed frame, not one frame per repeat.

use super::*;
use crate::app::input::TerminalKey;
use hc_vt::{Action, Key, KeyInput, Mods};

#[tokio::test]
async fn queued_key_repeats_share_one_frame() {
    let mut app = app();
    let probe = Arc::clone(&app.probe);
    let (tx, mut rx) = mpsc::channel::<UiEvent>(64);
    for _ in 0..30 {
        let mut key = TerminalKey::new(KeyInput {
            key: Key::Char('j'),
            mods: Mods::NONE,
            action: Action::Repeat,
        });
        key.physical_identity_hint = true;
        tx.send(UiEvent::Key(key)).await.unwrap();
    }
    drop(tx);
    let (_rep_tx, mut replies) = mpsc::channel::<crate::host::HostReply>(1);
    let mut term = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    app.run(&mut term, &mut rx, &mut replies).await.unwrap();
    assert_eq!(
        probe.wake_kinds[crate::app::wake::WakeKind::Input as usize]
            .load(std::sync::atomic::Ordering::Relaxed),
        1,
        "thirty queued repeats must drain in one input wake"
    );
    assert_eq!(
        probe.draws.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "the startup dirt and the repeat batch compose one frame"
    );
    println!(
        "input-batch-probe frames={} draws={} snapshot_ns={} layout_ns={} draw_ns={}",
        probe.frames.load(std::sync::atomic::Ordering::Relaxed),
        probe.draws.load(std::sync::atomic::Ordering::Relaxed),
        probe.snapshot_ns.load(std::sync::atomic::Ordering::Relaxed),
        probe.layout_ns.load(std::sync::atomic::Ordering::Relaxed),
        probe.draw_ns.load(std::sync::atomic::Ordering::Relaxed)
    );
}
