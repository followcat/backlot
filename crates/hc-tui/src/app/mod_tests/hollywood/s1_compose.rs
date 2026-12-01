//! Round 8 Slice S1 tests: Alt+Y into Compose, Call Sheet `›` history,
//! Esc resting, 3-zone Tab/Shift+Tab ring, adaptive Compose hints, and
//! non-collision with swapped Alt+arrows (`acme-shop`, `beta-tools`).
use super::*;
use crate::hollywood::Target;
use crate::panel::{PanelMode, Target as PanelTarget};

fn type_str(app: &mut App, s: &str) {
    for ch in s.chars() {
        key(app, hc_vt::Key::Char(ch));
    }
}

fn doc_with(value: serde_json::Value) -> App {
    let mut app = app_with_doc();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.hollywood.mode = LayerMode::Collapsed;
    app.set_hollywood(Ok(Some(cfg(None))), std::path::Path::new("config.toml"));
    app
}

fn app_with_two_live_studios_and_talk() -> App {
    let mut value = summary_json();
    value["studios"][1]["state"] = serde_json::json!("live");
    value["studios"][1]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "terminal": "t2",
          "state": "live", "work": "working" }
    ]);
    value["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 10, "who": "user", "text": "older status ask" },
        { "seq": 11, "who": "hollywood", "text": "all quiet on acme-shop" }
    ]);
    doc_with(value)
}

fn app_calm_with_exchange(with_talk: bool) -> App {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    if with_talk {
        value["hollywood"]["exchange"] = serde_json::json!([
            { "seq": 10, "who": "user", "text": "first msg" },
            { "seq": 11, "who": "hollywood", "text": "latest reply" }
        ]);
    }
    doc_with(value)
}

#[tokio::test]
async fn alt_y_from_hidden_or_collapsed_opens_compose_even_with_waits() {
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    app.hollywood.mode = LayerMode::Hidden;
    app.hollywood.selected = None;
    app.hollywood.editing = false;

    alt_y(&mut app);
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert!(app.hollywood.editing, "Alt+Y from Hidden enters Compose");
    let text = screen_lines(&draw_to(&mut app, 120, 24)).join("\n");
    assert!(
        text.contains("pause t1"),
        "waiting card stays visible: {text}"
    );

    type_str(&mut app, "keep this draft");
    alt_y(&mut app);
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.input.as_str(), "keep this draft");

    alt_y(&mut app);
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert!(app.hollywood.editing, "Alt+Y from Collapsed enters Compose");
    assert_eq!(app.hollywood.input.as_str(), "keep this draft");

    // Unconfigured `[hollywood]` keeps wait/frame landing in Resting.
    let mut uncfg = app_with_doc();
    uncfg.area = (120, 24);
    uncfg.hollywood.mode = LayerMode::Hidden;
    uncfg.set_hollywood(Ok(None), std::path::Path::new("config.toml"));
    alt_y(&mut uncfg);
    assert_eq!(uncfg.hollywood.mode, LayerMode::Expanded);
    assert!(!uncfg.hollywood.editing);
    assert_ne!(uncfg.hollywood.selected, Some(Target::Input));

    // Toast jump (`prefix+o` / notification focus) still lands on its item in Resting.
    let mut toast_app = app_with_hollywood();
    toast_app.area = (120, 24);
    toast_app.notifications.visible = Some(crate::app::notifications::Notification {
        event: crate::app::notifications::NotificationEvent {
            kind: crate::app::notifications::NotificationKind::NeedsAttention,
            title: "card waiting".into(),
            body: None,
            sound: None,
            agent: None,
            endpoint_id: crate::chrome::snapshot::ClientEndpointId::Local,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            studio: Some(Target::Card("c3".into())),
        },
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
    });
    toast_app.focus_visible_notification();
    assert_eq!(toast_app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(
        toast_app.hollywood.selected,
        Some(Target::Card("c3".into()))
    );
    assert!(!toast_app.hollywood.editing, "toast jump lands in Resting");
}

#[tokio::test]
async fn compose_up_down_recalls_history_and_restores_draft() {
    let mut empty_app = app_with_hollywood();
    empty_app.area = (120, 24);
    alt_y(&mut empty_app);
    assert!(empty_app.hollywood.editing);
    type_str(&mut empty_app, "partial");
    key(&mut empty_app, hc_vt::Key::ArrowUp);
    assert!(empty_app.hollywood.editing);
    assert_eq!(empty_app.hollywood.selected, Some(Target::Input));
    assert_eq!(empty_app.hollywood.input.as_str(), "partial");
    key(&mut empty_app, hc_vt::Key::ArrowDown);
    assert!(empty_app.hollywood.editing);
    assert_eq!(empty_app.hollywood.input.as_str(), "partial");

    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 1, "who": "user", "text": "first seeded" },
        { "seq": 2, "who": "user", "text": "first seeded" },
        { "seq": 3, "who": "hollywood", "text": "hollywood reply" },
        { "seq": 4, "who": "user", "text": "second seeded" }
    ]);
    let mut app = doc_with(value);
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);

    alt_y(&mut app);
    assert!(app.hollywood.editing);
    type_str(&mut app, "first ask");
    key(&mut app, hc_vt::Key::Enter);
    assert!(app.hollywood.editing, "Call Sheet stays in Compose on send");
    type_str(&mut app, "second ask");
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[
            vec!["tell", "hollywood", "first ask", "--as", "user"],
            vec!["tell", "hollywood", "second ask", "--as", "user"],
        ]
    );

    type_str(&mut app, "wip draft");
    key(&mut app, hc_vt::Key::ArrowUp);
    assert!(app.hollywood.editing, "Up never leaves Compose");
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert_eq!(app.hollywood.input.as_str(), "second ask");
    key(&mut app, hc_vt::Key::ArrowUp);
    assert_eq!(app.hollywood.input.as_str(), "first ask");
    key(&mut app, hc_vt::Key::ArrowUp);
    assert_eq!(app.hollywood.input.as_str(), "second seeded");
    key(&mut app, hc_vt::Key::ArrowUp);
    assert_eq!(app.hollywood.input.as_str(), "first seeded");

    // Editing recalled entry never mutates history; Down restores draft.
    key(&mut app, hc_vt::Key::Char('!'));
    assert_eq!(app.hollywood.input.as_str(), "first seeded!");
    key(&mut app, hc_vt::Key::ArrowDown);
    assert_eq!(app.hollywood.input.as_str(), "second seeded");
    key(&mut app, hc_vt::Key::ArrowDown);
    assert_eq!(app.hollywood.input.as_str(), "first ask");
    key(&mut app, hc_vt::Key::ArrowDown);
    assert_eq!(app.hollywood.input.as_str(), "second ask");
    key(&mut app, hc_vt::Key::ArrowDown);
    assert_eq!(app.hollywood.input.as_str(), "wip draft");

    key(&mut app, hc_vt::Key::ArrowUp);
    type_str(&mut app, " v2");
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().last().unwrap().as_slice(),
        &["tell", "hollywood", "second ask v2", "--as", "user"]
    );
    assert!(app.hollywood.editing);

    // Summary catching up must not duplicate session sends.
    let mut synced = summary_json();
    synced["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 1, "who": "user", "text": "first seeded" },
        { "seq": 2, "who": "user", "text": "first seeded" },
        { "seq": 3, "who": "hollywood", "text": "hollywood reply" },
        { "seq": 4, "who": "user", "text": "second seeded" },
        { "seq": 5, "who": "user", "text": "first ask" },
        { "seq": 6, "who": "user", "text": "second ask" },
        { "seq": 7, "who": "user", "text": "second ask v2" }
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: synced,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    for expected in [
        "second ask v2",
        "second ask",
        "first ask",
        "second seeded",
        "first seeded",
    ] {
        key(&mut app, hc_vt::Key::ArrowUp);
        assert_eq!(app.hollywood.input.as_str(), expected);
    }
}

#[tokio::test]
async fn compose_esc_rests_and_tab_hits_first_wait() {
    let mut app = app_with_two_live_studios_and_talk();
    app.area = (120, 24);
    alt_y(&mut app);
    assert!(app.hollywood.editing);
    assert_eq!(app.hollywood.selected, Some(Target::Input));

    // Screen order: `Hollywood (Input) -> Studios -> Waiting (c3) -> Hollywood`,
    // keeping draft across zone switches.
    type_str(&mut app, "keep draft");
    key(&mut app, hc_vt::Key::Tab);
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
    assert_eq!(app.hollywood.input.as_str(), "keep draft");

    key(&mut app, hc_vt::Key::Tab);
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.selected, Some(Target::Card("c3".into())));

    key(&mut app, hc_vt::Key::Tab);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert!(app.hollywood.editing);
    assert_eq!(app.hollywood.input.as_str(), "keep draft");

    key_mods(&mut app, hc_vt::Key::BackTab, hc_vt::Mods::SHIFT);
    assert_eq!(app.hollywood.selected, Some(Target::Card("c3".into())));
    key_mods(&mut app, hc_vt::Key::BackTab, hc_vt::Mods::SHIFT);
    assert_eq!(app.hollywood.selected, Some(Target::HollywoodFrame));
    key_mods(&mut app, hc_vt::Key::BackTab, hc_vt::Mods::SHIFT);
    assert_eq!(app.hollywood.selected, Some(Target::Input));
    assert!(app.hollywood.editing);

    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    key_mods(&mut app, hc_vt::Key::BackTab, hc_vt::Mods::SHIFT);
    key(&mut app, hc_vt::Key::Char('a'));
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["card", "apply", "c3", "--as", "user"]]
    );

    // Tab skips empty Waiting (`Talk` alone sits in Hollywood): `Compose -> Studios -> Compose`.
    let mut talk_app = app_calm_with_exchange(true);
    talk_app.area = (120, 24);
    alt_y(&mut talk_app);
    key(&mut talk_app, hc_vt::Key::Tab);
    assert_eq!(talk_app.hollywood.selected, Some(Target::HollywoodFrame));
    key(&mut talk_app, hc_vt::Key::Tab);
    assert!(talk_app.hollywood.editing);
    assert_eq!(talk_app.hollywood.selected, Some(Target::Input));
    // `Shift+Tab` while Waiting is empty returns to Studios without visiting Talk.
    key(&mut talk_app, hc_vt::Key::BackTab);
    assert_eq!(talk_app.hollywood.selected, Some(Target::HollywoodFrame));

    let mut bare_app = app_calm_with_exchange(false);
    bare_app.area = (120, 24);
    alt_y(&mut bare_app);
    key(&mut bare_app, hc_vt::Key::Tab);
    assert_eq!(bare_app.hollywood.selected, Some(Target::HollywoodFrame));
    key(&mut bare_app, hc_vt::Key::Tab);
    assert!(bare_app.hollywood.editing);

    // Esc on empty Compose rests on Target::Input (never collapses); Up hits newest Talk.
    let mut esc_app = app_calm_with_exchange(true);
    esc_app.area = (120, 24);
    alt_y(&mut esc_app);
    key(&mut esc_app, hc_vt::Key::Escape);
    assert_eq!(esc_app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(esc_app.hollywood.selected, Some(Target::Input));
    assert!(!esc_app.hollywood.editing);
    key(&mut esc_app, hc_vt::Key::ArrowUp);
    assert_eq!(esc_app.hollywood.selected, Some(Target::Talk(11)));
    key(&mut esc_app, hc_vt::Key::Escape);
    assert_eq!(esc_app.hollywood.mode, LayerMode::Collapsed);
}

#[tokio::test]
async fn no_alt_arrow_collision_in_compose() {
    let mut app = app_with_two_live_studios_and_talk();
    app.area = (140, 30);
    app.focused = Some("t1".into());
    app.reconcile_published_view();

    // 1. Call Sheet Compose: Alt+Down switches role; draft preserved.
    alt_y(&mut app);
    assert!(app.hollywood.editing);
    type_str(&mut app, "my draft");
    key_mods(&mut app, hc_vt::Key::ArrowDown, hc_vt::Mods::ALT);
    assert_eq!(app.focused.as_deref(), Some("t4"), "Alt+Down cycles role");
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.input.as_str(), "my draft");

    // Re-enter Call Sheet Compose: Alt+PgDn switches studio; Alt+Down focuses role.
    alt_y(&mut app);
    assert!(app.hollywood.editing);
    key_mods(&mut app, hc_vt::Key::PageDown, hc_vt::Mods::ALT);
    assert_eq!(
        app.studio.current.as_ref().map(|k| k.id.as_str()),
        Some("beta-tools"),
        "Alt+PgDn switches studio"
    );
    assert!(!app.hollywood.expanded());
    key_mods(&mut app, hc_vt::Key::ArrowDown, hc_vt::Mods::ALT);
    assert_eq!(app.focused.as_deref(), Some("t2"));

    // 2. Studio Dock Compose: Alt+PgUp switches studio back, never eaten by history.
    prefix(&mut app);
    key(&mut app, hc_vt::Key::Char('y'));
    assert_eq!(app.panel.mode, PanelMode::Expanded);
    key(&mut app, hc_vt::Key::Char('i'));
    assert!(app.panel_editing());
    assert!(matches!(app.panel.selected, Some(PanelTarget::Input(_))));
    key_mods(&mut app, hc_vt::Key::PageUp, hc_vt::Mods::ALT);
    assert_eq!(
        app.studio.current.as_ref().map(|k| k.id.as_str()),
        Some("acme-shop"),
        "Alt+PgUp switches studio out of Dock Compose"
    );
    assert!(!app.panel_editing());
}

#[tokio::test]
async fn compose_footer_hints_adapt_with_waits_and_width() {
    let mut with_waits = app_with_hollywood();
    with_waits.area = (140, 24);
    alt_y(&mut with_waits);
    let wide = screen_lines(&draw_to(&mut with_waits, 140, 24)).join("\n");
    assert!(wide.contains("⏎ send") && wide.contains("←→ target") && wide.contains("↑↓ history"));
    let mid = screen_lines(&draw_to(&mut with_waits, 52, 24)).join("\n");
    assert!(mid.contains("⏎ send") && mid.contains("←→ target") && mid.contains("↑↓ hist"));
    let tight = screen_lines(&draw_to(&mut with_waits, 30, 24)).join("\n");
    assert!(
        tight.contains("⏎")
            && tight.contains("←→")
            && tight.contains("↑↓")
            && tight.contains("esc")
    );

    let mut no_waits = app_calm_with_exchange(false);
    no_waits.area = (140, 24);
    alt_y(&mut no_waits);
    let wide = screen_lines(&draw_to(&mut no_waits, 140, 24)).join("\n");
    assert!(wide.contains("⏎ send") && wide.contains("←→ target") && wide.contains("↑↓ history"));
    let mid = screen_lines(&draw_to(&mut no_waits, 52, 24)).join("\n");
    assert!(mid.contains("⏎ send") && mid.contains("←→ target") && mid.contains("↑↓ hist"));
    let tight = screen_lines(&draw_to(&mut no_waits, 30, 24)).join("\n");
    assert!(
        tight.contains("⏎")
            && tight.contains("←→")
            && tight.contains("↑↓")
            && tight.contains("esc")
    );
}

#[tokio::test]
async fn call_sheet_compose_multiline_wraps_cjk_caps_height_navigates_and_sends_newlines() {
    let mut app = app_calm_with_exchange(true);
    type SentCalls = std::sync::Arc<std::sync::Mutex<Vec<(Vec<String>, Option<String>)>>>;
    let recorded = SentCalls::default();
    let sink = recorded.clone();
    app.set_ns_run(std::sync::Arc::new(move |_m, argv, stdin| {
        sink.lock().unwrap().push((argv, stdin));
        Box::pin(async { Ok(String::new()) })
    }));
    app.area = (80, 24);
    alt_y(&mut app);
    assert!(app.hollywood.editing);

    // Hint names alt+⏎ newline when wide and drops it first when narrow.
    let wide_hint = screen_lines(&draw_to(&mut app, 120, 24)).join("\n");
    assert!(
        wide_hint.contains("alt+⏎") && wide_hint.contains("newline"),
        "wide Call Sheet footer must name newline key:\n{wide_hint}"
    );
    let narrow_hint = screen_lines(&draw_to(&mut app, 60, 24)).join("\n");
    assert!(
        narrow_hint.contains("⏎ send") && !narrow_hint.contains("newline"),
        "narrow Call Sheet footer must drop newline hint first:\n{narrow_hint}"
    );

    // Alt+Enter, Ctrl+J, and Shift+Enter insert hard newlines; Enter sends keeping newlines.
    type_str(&mut app, "line one");
    key_mods(&mut app, hc_vt::Key::Enter, hc_vt::Mods::ALT);
    type_str(&mut app, "line two");
    key_mods(&mut app, hc_vt::Key::Char('j'), hc_vt::Mods::CTRL);
    type_str(&mut app, "line three");
    key_mods(&mut app, hc_vt::Key::Enter, hc_vt::Mods::SHIFT);
    type_str(&mut app, "line four");
    assert_eq!(
        app.hollywood.input.as_str(),
        "line one\nline two\nline three\nline four"
    );

    // Up/Down moves between wrapped rows when >1 row; Home/End act on visual row.
    key(&mut app, hc_vt::Key::ArrowUp);
    key(&mut app, hc_vt::Key::Home);
    key(&mut app, hc_vt::Key::Char('X'));
    key(&mut app, hc_vt::Key::End);
    key(&mut app, hc_vt::Key::Char('Y'));
    assert_eq!(
        app.hollywood.input.as_str(),
        "line one\nline two\nXline threeY\nline four"
    );
    // Navigate up to first row and once more for history recall, then down to restore draft.
    key(&mut app, hc_vt::Key::ArrowUp);
    key(&mut app, hc_vt::Key::ArrowUp);
    key(&mut app, hc_vt::Key::ArrowUp);
    assert_eq!(app.hollywood.input.as_str(), "first msg");
    key(&mut app, hc_vt::Key::ArrowDown);
    assert_eq!(
        app.hollywood.input.as_str(),
        "line one\nline two\nXline threeY\nline four"
    );

    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().last().cloned().unwrap(),
        (
            vec![
                "tell".into(),
                "hollywood".into(),
                "--stdin".into(),
                "--as".into(),
                "user".into(),
            ],
            Some("line one\nline two\nXline threeY\nline four".into()),
        )
    );
    assert_eq!(app.hollywood.input.as_str(), "");

    // CJK wrapping + growth cap (<=5 rows; smaller on short terminal) + vertical scroll.
    app.area = (50, 28);
    let _ = draw_to(&mut app, 50, 28);
    app.on_input(UiEvent::Text("中".repeat(90)), 50);
    let tall = screen_lines(&draw_to(&mut app, 50, 28));
    let cursor = app.want_cursor.pos.expect("compose cursor visible");
    assert!(
        cursor.1 < 28 && cursor.0 < 48,
        "cursor must stay inside field: {cursor:?}\n{}",
        tall.join("\n")
    );
    // Field lines contain intact CJK characters (no U+FFFD or split half-cells) and never exceed cap.
    let cjk_rows = tall.iter().filter(|l| l.contains('中')).count();
    assert!(
        (2..=5).contains(&cjk_rows),
        "expected capped 2..=5 compose rows, got {cjk_rows}:\n{}",
        tall.join("\n")
    );
    assert!(!tall.join("\n").contains('\u{fffd}'));

    // Short terminal uses smaller height fraction cap and still keeps cursor visible.
    app.area = (50, 12);
    let short_buf = draw_to(&mut app, 50, 12);
    let short = screen_lines(&short_buf);
    let short_cjk_rows = short.iter().filter(|l| l.contains('中')).count();
    assert!(
        short_cjk_rows <= 4,
        "short terminal must cap compose smaller ({short_cjk_rows}):\n{}",
        short.join("\n")
    );
    let short_cursor = app.want_cursor.pos.expect("short compose cursor");
    assert!(short_cursor.1 < 12, "{short_cursor:?}");
}
