//! Focus-dock key & mouse interaction tests: screen-order `Tab`/`Shift+Tab`
//! skipping calm `WAITING`, digits `1`–`9`/`0`, uneven-width chip strip reveal,
//! `STUDIOS N` header focus, pinned `[+ new]`, and outside-click boundary
//! immediately below `▀▀`.

use super::*;
use crate::hollywood::Target;

fn strip_app_six_studios() -> App {
    let mut app = app_with_hollywood();
    let mut doc = summary_json();
    doc["studios"] = serde_json::json!([
        { "id": "acme-shop", "title": "Acme", "state": "live", "requirement_version": 2, "mode": "standard", "open_reviews": 0, "waiting": 0, "ready_to_finish": true, "tasks_done": 8, "tasks_total": 8, "roles": [] },
        { "id": "beta-api-longname", "title": "Beta", "state": "live", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "tasks_done": 3, "tasks_total": 7, "roles": [] },
        { "id": "gamma-web-service", "title": "Gamma", "state": "live", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "tasks_done": 10, "tasks_total": 12, "roles": [] },
        { "id": "delta-ops-workers", "title": "Delta", "state": "live", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "tasks_done": 6, "tasks_total": 8, "roles": [] },
        { "id": "eps-ui-components", "title": "Eps", "state": "live", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "tasks_done": 1, "tasks_total": 5, "roles": [] },
        { "id": "zeta-background", "title": "Zeta", "state": "live", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "tasks_done": 2, "tasks_total": 4, "roles": [] },
    ]);
    // 5 waits keep `cap=12` spare at 1 row so STUDIOS stays in 1-row strip mode even when focused.
    doc["hollywood"]["cards"] = serde_json::json!([
        { "id": "c1", "studio": "acme-shop", "action": "pause a", "why": "w1" },
        { "id": "c2", "studio": "beta-api-longname", "action": "pause b", "why": "w2" },
        { "id": "c3", "studio": "gamma-web-service", "action": "pause c", "why": "w3" },
        { "id": "c4", "studio": "delta-ops-workers", "action": "pause d", "why": "w4" },
    ]);
    doc["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 1, "who": "hollywood", "text": "all 6 studios healthy" },
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.area = (90, 24);
    app
}

#[tokio::test]
async fn digits_and_arrows_keep_uneven_strip_chip_visible_and_new_pinned() {
    let mut app = strip_app_six_studios();
    alt_y(&mut app);
    // `Tab` from Compose jumps to STUDIOS; digits 1..9 select studios when not editing.
    key(&mut app, hc_vt::Key::Tab);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
    draw_to(&mut app, 90, 24);
    assert!(app.hollywood_hits.strip, "cap=12 draws 1-row strip");

    // Digit `7` selects the 7th frame (`zeta-background`; frame 1 is the general target).
    key(&mut app, hc_vt::Key::Char('7'));
    assert_eq!(
        app.hollywood.selected,
        Some(Target::Studio("zeta-background".into()))
    );
    assert!(app.hollywood.frame_scroll > 0);
    let buf = draw_to(&mut app, 90, 24);
    let strip_y = app.hollywood_hits.body.y;
    let row: String = (app.hollywood_hits.area.x..app.hollywood_hits.area.right())
        .map(|x| buf.buffer()[(x, strip_y)].symbol())
        .collect();
    assert!(
        row.contains("zeta-background"),
        "6th chip scrolled into view:\n{row}"
    );
    assert!(
        row.contains("[+ new]"),
        "[+ new] stays pinned at right:\n{row}"
    );

    // `←` back to `1` scrolls back to 0 cleanly; `0` targets NewStudio while pinned.
    for _ in 0..5 {
        key(&mut app, hc_vt::Key::ArrowLeft);
    }
    assert_eq!(
        app.hollywood.selected,
        Some(Target::Studio("acme-shop".into()))
    );
    assert_eq!(app.hollywood.frame_scroll, 0);
    key(&mut app, hc_vt::Key::Char('0'));
    assert_eq!(app.hollywood.selected, Some(Target::NewStudio));
}

fn calm_app_with_exchange() -> App {
    let mut app = app_with_hollywood();
    let mut doc = summary_json();
    doc["hollywood"]["cards"] = serde_json::json!([]);
    doc["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 10, "who": "user", "text": "check status" },
        { "seq": 11, "who": "hollywood", "text": "all 2 studios clear" },
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app
}

#[tokio::test]
async fn calm_tab_skips_waiting_and_mouse_covers_talk_chips_and_strip_clicks() {
    let mut app = calm_app_with_exchange();
    app.area = (120, 24);
    alt_y(&mut app);
    // Empty WAITING is skipped cleanly by `Tab` / `Shift+Tab`.
    key(&mut app, hc_vt::Key::Tab);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
    key(&mut app, hc_vt::Key::Tab);
    assert!(app.hollywood.editing);
    key_mods(&mut app, hc_vt::Key::BackTab, hc_vt::Mods::SHIFT);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));

    // Clicking a talk line selects & focuses HOLLYWOOD (does not open Reader until `↵ read` click).
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    draw_to(&mut app, 120, 24);
    let (talk_rect, _) = app
        .hollywood_hits
        .rows
        .iter()
        .find(|(_, t)| *t == Target::Talk(11))
        .expect("talk row hit")
        .clone();
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        talk_rect.x + 4,
        talk_rect.y,
    ));
    assert_eq!(app.hollywood.selected, Some(Target::Talk(11)));
    assert!(app.hollywood.view.is_none());
    assert!(recorded.lock().unwrap().is_empty());

    // Clicking a studio chip on the 1-row strip focuses that studio and collapses.
    app.hollywood_select(Target::Input);
    app.hollywood.editing = false;
    draw_to(&mut app, 120, 24);
    assert!(app.hollywood_hits.strip);
    let (chip_rect, _) = app
        .hollywood_hits
        .rows
        .iter()
        .find(|(_, t)| matches!(t, Target::Studio(k) if k.id == "beta-tools"))
        .expect("strip chip hit")
        .clone();
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        chip_rect.x + 2,
        chip_rect.y,
    ));
    assert_eq!(app.studio.current, Some("beta-tools".into()));
    assert_eq!(
        app.hollywood.compose_target,
        crate::hollywood::ComposeTarget::Studio(StudioKey::local("beta-tools"))
    );
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

#[tokio::test]
async fn focus_dock_mouse_clicks_labels_and_bottom_edge_boundary() {
    let mut app = app_with_hollywood();
    app.area = (200, 24);
    alt_y(&mut app);
    // Rest on `Target::Input`.
    key(&mut app, hc_vt::Key::Escape);
    draw_to(&mut app, 200, 24);

    // Clicking `STUDIOS N` header label focuses STUDIOS without opening/collapsing.
    let lbl = app.hollywood_hits.studios_label;
    assert!(!lbl.is_empty(), "strip label hit recorded");
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        lbl.x + 2,
        lbl.y,
    ));
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);

    // Clicking `[+ new]` opens wizard.
    draw_to(&mut app, 200, 24);
    let new_rect = app
        .hollywood_hits
        .rows
        .iter()
        .find(|(_, t)| matches!(t, Target::NewStudio))
        .expect("pinned [+ new] hit")
        .0;
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        new_rect.x + 1,
        new_rect.y,
    ));
    assert!(app.new_studio.is_some());
    app.new_studio = None;

    // Click right below the bottom `▀▀` edge (`area.bottom()`) dismisses Call Sheet.
    draw_to(&mut app, 200, 24);
    let below_y = app.hollywood_hits.area.bottom();
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 60, below_y));
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

fn strip_row_text(
    buf: &ratatui::buffer::Buffer,
    hits: &crate::hollywood::HollywoodRender,
) -> String {
    let strip_y = hits.body.y;
    (hits.area.x..hits.area.right())
        .map(|x| buf[(x, strip_y)].symbol())
        .collect()
}

fn app_with_five_fitting_studios() -> App {
    let mut app = app_with_hollywood();
    let mut doc = summary_json();
    doc["studios"] = serde_json::json!([
        { "id": "acme-shop", "title": "Acme", "state": "finished", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "roles": [] },
        { "id": "beta-api", "title": "Beta", "state": "finished", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "roles": [] },
        { "id": "gamma-web", "title": "Gamma", "state": "finished", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "roles": [] },
        { "id": "delta-ops", "title": "Delta", "state": "finished", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "roles": [] },
        { "id": "eps-ui", "title": "Eps", "state": "finished", "requirement_version": 1, "mode": "standard", "open_reviews": 0, "waiting": 0, "roles": [] },
    ]);
    doc["hollywood"]["cards"] = serde_json::json!([]);
    doc["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 1, "who": "hollywood", "text": "all 5 studios ready" },
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app
}

#[tokio::test]
async fn stale_positive_scroll_recovers_hidden_left_studio_and_syncs_frame_scroll() {
    let mut app = app_with_five_fitting_studios();
    app.area = (160, 24);
    alt_y(&mut app);
    app.hollywood.frame_scroll = 1;
    let buf = draw_to(&mut app, 160, 24);
    assert!(app.hollywood_hits.strip);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(
        !app.hollywood_hits.more_left && !row.contains('‹'),
        "all five studios fit so ‹ must not show:\n{row}"
    );
    assert!(row.contains("[✦ hollywood]"), "chip 0 drawn:\n{row}");
    for id in ["acme-shop", "beta-api", "gamma-web", "delta-ops", "eps-ui"] {
        assert!(row.contains(id), "missing {id} in:\n{row}");
    }
    let first_chip = app
        .hollywood_hits
        .rows
        .iter()
        .find(|(r, t)| {
            r.y == app.hollywood_hits.body.y
                && matches!(t, Target::HollywoodFrame | Target::Studio(_))
        })
        .map(|(_, t)| t.clone());
    assert_eq!(first_chip, Some(Target::HollywoodFrame));
    assert_eq!(
        app.hollywood.frame_scroll, 0,
        "stored scroll must sync to drawn start=0"
    );
}

#[tokio::test]
async fn studios_focused_arrows_step_across_every_chip_and_back_to_chip_zero() {
    let mut app = strip_app_six_studios();
    app.area = (90, 24);
    alt_y(&mut app);
    key(&mut app, hc_vt::Key::Tab);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));

    let expected_order = [
        (Target::HollywoodFrame, "[✦ hollywood]"),
        (Target::Studio("acme-shop".into()), "acme-shop"),
        (
            Target::Studio("beta-api-longname".into()),
            "beta-api-longname",
        ),
        (
            Target::Studio("gamma-web-service".into()),
            "gamma-web-service",
        ),
        (
            Target::Studio("delta-ops-workers".into()),
            "delta-ops-workers",
        ),
        (
            Target::Studio("eps-ui-components".into()),
            "eps-ui-components",
        ),
        (Target::Studio("zeta-background".into()), "zeta-background"),
        (Target::NewStudio, "[+ new]"),
    ];

    for (idx, (target, needle)) in expected_order.iter().enumerate() {
        if idx > 0 {
            key(&mut app, hc_vt::Key::ArrowRight);
        }
        assert_eq!(app.hollywood.selected.as_ref(), Some(target));
        let buf = draw_to(&mut app, 90, 24);
        assert!(app.hollywood_hits.strip);
        let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
        assert!(
            row.contains(needle),
            "step forward idx={idx} missing {needle}:\n{row}"
        );
    }
    // Stops at the end (`[+ new]`), does not wrap.
    key(&mut app, hc_vt::Key::ArrowRight);
    assert_eq!(app.hollywood.selected, Some(Target::NewStudio));

    // Step backward all the way to chip 0 (`✦ hollywood`).
    for (idx, (target, needle)) in expected_order.iter().enumerate().rev() {
        if idx < expected_order.len() - 1 {
            key(&mut app, hc_vt::Key::ArrowLeft);
        }
        assert_eq!(app.hollywood.selected.as_ref(), Some(target));
        let buf = draw_to(&mut app, 90, 24);
        let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
        assert!(
            row.contains(needle),
            "step back idx={idx} missing {needle}:\n{row}"
        );
    }
    assert_eq!(app.hollywood.frame_scroll, 0);
    // Stops at chip 0, does not wrap.
    key(&mut app, hc_vt::Key::ArrowLeft);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
}

#[tokio::test]
async fn compose_target_cycled_with_arrows_reveals_hidden_studio_chip() {
    let mut app = strip_app_six_studios();
    app.area = (90, 24);
    alt_y(&mut app);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert!(app.hollywood.editing);

    let studio_ids = [
        "acme-shop",
        "beta-api-longname",
        "gamma-web-service",
        "delta-ops-workers",
        "eps-ui-components",
        "zeta-background",
    ];
    for id in studio_ids {
        key(&mut app, hc_vt::Key::ArrowRight);
        assert_eq!(
            app.hollywood.compose_target,
            crate::hollywood::ComposeTarget::Studio(StudioKey::local(id))
        );
        let buf = draw_to(&mut app, 90, 24);
        let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
        assert!(
            row.contains(id),
            "compose target {id} must be revealed in strip:\n{row}"
        );
    }
    // Stops at the last studio (`+ new` is never a compose target).
    key(&mut app, hc_vt::Key::ArrowRight);
    assert_eq!(
        app.hollywood.compose_target,
        crate::hollywood::ComposeTarget::Studio(StudioKey::local("zeta-background"))
    );

    // Cycle back to the hidden left studio (`acme-shop`) and chip 0 (`✦ hollywood`).
    for _ in 0..6 {
        key(&mut app, hc_vt::Key::ArrowLeft);
    }
    assert_eq!(
        app.hollywood.compose_target,
        crate::hollywood::ComposeTarget::Hollywood
    );
    let buf = draw_to(&mut app, 90, 24);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(
        row.contains("[✦ hollywood]") && !row.contains('‹'),
        "cycling back to general reveals chip 0:\n{row}"
    );

    // Resting compose crossbar (`Esc` out of editing) also reveals the targeted chip.
    key(&mut app, hc_vt::Key::Escape);
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    for _ in 0..6 {
        key(&mut app, hc_vt::Key::ArrowRight);
    }
    let buf = draw_to(&mut app, 90, 24);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(
        row.contains("zeta-background"),
        "resting compose → reveals hidden last studio:\n{row}"
    );
}

#[tokio::test]
async fn clicking_scroll_carets_on_strip_scrolls_one_chip() {
    let mut app = strip_app_six_studios();
    app.area = (90, 24);
    alt_y(&mut app);
    let buf = draw_to(&mut app, 90, 24);
    assert!(app.hollywood_hits.strip);
    assert!(app.hollywood_hits.more_right);

    let strip_y = app.hollywood_hits.body.y;
    let right_x = (app.hollywood_hits.area.x..app.hollywood_hits.area.right())
        .find(|&x| buf.buffer()[(x, strip_y)].symbol() == "›")
        .expect("› caret drawn on overflowing strip");

    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        right_x,
        strip_y,
    ));
    assert_eq!(app.hollywood.frame_scroll, 1, "clicking › scrolls +1 chip");
    let buf = draw_to(&mut app, 90, 24);
    assert!(app.hollywood_hits.more_left);
    assert!(app.hollywood_hits.more_right);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(row.contains('‹') && !row.contains("[✦ hollywood]"), "{row}");

    // Clicking › a second time advances to chip 2 (`beta-api-longname`).
    let right_x2 = (app.hollywood_hits.area.x..app.hollywood_hits.area.right())
        .find(|&x| buf.buffer()[(x, strip_y)].symbol() == "›")
        .expect("› caret still present at scroll=1");
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        right_x2,
        strip_y,
    ));
    assert_eq!(
        app.hollywood.frame_scroll, 2,
        "clicking › again scrolls +1 chip"
    );
    let buf = draw_to(&mut app, 90, 24);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(row.contains("beta-api-longname"), "{row}");

    let left_x = (app.hollywood_hits.area.x..app.hollywood_hits.area.right())
        .find(|&x| buf.buffer()[(x, strip_y)].symbol() == "‹")
        .expect("‹ caret drawn after scrolling right");
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        left_x,
        strip_y,
    ));
    assert_eq!(app.hollywood.frame_scroll, 1, "clicking ‹ scrolls -1 chip");
    let buf = draw_to(&mut app, 90, 24);
    let left_x = (app.hollywood_hits.area.x..app.hollywood_hits.area.right())
        .find(|&x| buf.buffer()[(x, strip_y)].symbol() == "‹")
        .expect("‹ caret still drawn at scroll=1");
    app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        left_x,
        strip_y,
    ));
    assert_eq!(app.hollywood.frame_scroll, 0, "clicking ‹ returns to 0");
    let buf = draw_to(&mut app, 90, 24);
    let row = strip_row_text(buf.buffer(), &app.hollywood_hits);
    assert!(!row.contains('‹') && row.contains("[✦ hollywood]"), "{row}");
}

#[tokio::test]
async fn plain_and_source_herdr_keep_strip_paths_unchanged() {
    let mut plain_app = strip_app_six_studios();
    plain_app.area = (120, 24);
    plain_app.set_plain(true);
    assert_eq!(plain_app.hollywood.mode, LayerMode::Hidden);
    let before = plain_app.pane.input_backlog().0;
    key(&mut plain_app, hc_vt::Key::ArrowRight);
    assert!(plain_app.pane.input_backlog().0 > before);
    let plain_buf = draw_to(&mut plain_app, 120, 24);
    let plain_text = screen_lines(&plain_buf).join("\n");
    assert!(!plain_text.contains("STUDIOS"), "{plain_text}");

    let mut herdr_app = strip_app_six_studios();
    herdr_app.area = (120, 24);
    herdr_app.shell.own_theme.source_herdr = true;
    herdr_app.shell.studio_chrome = false;
    let herdr_buf = draw_to(&mut herdr_app, 120, 24);
    assert!(!herdr_app.shell.studio_chrome);
    assert!(herdr_app.hollywood.mode == LayerMode::Collapsed);
    let herdr_text = screen_lines(&herdr_buf).join("\n");
    assert!(!herdr_text.contains("STUDIOS 6"), "{herdr_text}");
}
