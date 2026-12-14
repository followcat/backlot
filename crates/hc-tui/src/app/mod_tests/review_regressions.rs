use super::*;

#[tokio::test]
async fn armed_prefix_binding_wins_over_colliding_direct_chord() {
    let mut app = app();
    let config: crate::config::Config =
        toml::from_str("[keys]\ntoggle_sidebar='ctrl+x'\nhelp='prefix+ctrl+x'\n").unwrap();
    app.live = config.live_keybinds();
    app.on_key(
        term_key(
            hc_vt::Key::Char('b'),
            hc_vt::Mods::CTRL,
            hc_vt::Action::Press,
        ),
        120,
    );
    assert!(app.prefix.armed());
    app.on_key(
        term_key(
            hc_vt::Key::Char('x'),
            hc_vt::Mods::CTRL,
            hc_vt::Action::Press,
        ),
        120,
    );
    assert!(app.help);
    assert!(!app.prefix.armed());
    assert!(!app.shell_state.sidebar_collapsed);
}

#[tokio::test]
async fn pasted_help_query_starts_at_the_first_result() {
    let mut app = app();
    app.help = true;
    app.help_state.search_focused = true;
    app.help_state.scroll = 10;
    app.on_input(UiEvent::Paste(b"pane".to_vec()), 120);
    assert_eq!(app.help_state.scroll, 0);
    app.help_state.scroll = 10;
    app.on_input(UiEvent::Text(" tab".into()), 120);
    assert_eq!(app.help_state.scroll, 0);
}

#[tokio::test]
async fn configured_tab_text_keeps_literal_spacing_and_filters_controls() {
    let mut app = app();
    app.shell.tab_bar_right = vec![crate::config::TabBarRightEntryConfig::Text {
        text: "  fixture\x1b \n".into(),
    }];
    app.shell.tab_bar_right_separator = " |\n ".into();
    app.update_tab_status(Instant::now());
    assert_eq!(app.projection.snapshot.tab_bar_right[0].text, "  fixture ");
    assert_eq!(app.projection.snapshot.tab_bar_right_separator, " | ");
    assert!(app.next_tab_status.is_none());
}

#[tokio::test]
async fn outer_focus_loss_cancels_an_offline_undispatched_key_tap() {
    let mut app = app();
    let (sender, receiver) = mpsc::channel(64);
    app.pane_rx = receiver;
    app.pane = crate::app::pane::Pane::new(sender, Arc::new(|_| Box::pin(std::future::pending())));
    app.pane.want(Some(Spec {
        terminal: "t7".into(),
        role: Role::Active,
    }));
    let generation = app.pane.generation();
    app.pane.on_event(
        PaneEv::Failed {
            generation,
            why: "disconnected".into(),
            unsupported: false,
        },
        Instant::now(),
    );
    app.on_key(
        term_key(hc_vt::Key::ArrowUp, hc_vt::Mods::NONE, hc_vt::Action::Press),
        120,
    );
    assert_eq!(app.pane.input_backlog().0, 1);
    app.on_input(UiEvent::Focus(false), 120);
    app.on_key(
        term_key(
            hc_vt::Key::ArrowUp,
            hc_vt::Mods::NONE,
            hc_vt::Action::Release,
        ),
        120,
    );
    assert_eq!(app.pane.input_backlog().0, 0);
}

#[tokio::test]
async fn datetime_status_uses_source_trimming_and_format_control_filtering() {
    let mut app = app();
    app.shell.tab_bar_right = vec![crate::config::TabBarRightEntryConfig::Datetime {
        format: "  fixture\u{200b}  ".into(),
    }];
    app.update_tab_status(Instant::now());
    assert_eq!(app.projection.snapshot.tab_bar_right[0].text, "fixture");
    assert!(app.next_tab_status.is_some());
}

#[tokio::test]
async fn armed_prefix_ignores_clipboard_commits() {
    let mut app = app();
    let (sender, receiver) = mpsc::channel(64);
    app.pane_rx = receiver;
    app.pane = crate::app::pane::Pane::new(sender, Arc::new(|_| Box::pin(std::future::pending())));
    app.pane.want(Some(Spec {
        terminal: "t7".into(),
        role: Role::Active,
    }));
    app.on_key(
        term_key(
            hc_vt::Key::Char('b'),
            hc_vt::Mods::CTRL,
            hc_vt::Action::Press,
        ),
        120,
    );
    app.on_input(UiEvent::Paste(b"literal".to_vec()), 120);
    app.on_input(UiEvent::Text("commit".into()), 120);
    assert!(app.prefix.armed());
    assert_eq!(app.pane.input_backlog().0, 0);
}

#[tokio::test]
async fn a_rejected_press_cannot_create_a_forwarded_release_lease() {
    let mut app = app();
    let (sender, receiver) = mpsc::channel(64);
    app.pane_rx = receiver;
    app.pane = crate::app::pane::Pane::new(sender, Arc::new(|_| Box::pin(std::future::pending())));
    app.pane.want(Some(Spec {
        terminal: "t7".into(),
        role: Role::Active,
    }));
    for _ in 0..1024 {
        app.pane.paste(b"x");
    }
    app.on_key(
        term_key(hc_vt::Key::ArrowUp, hc_vt::Mods::NONE, hc_vt::Action::Press),
        120,
    );
    assert_eq!(app.pane_leases.forwarded().count(), 0);
}

/// H-25: replacing a `backlot` Document at the same `version` (even after
/// dropping the old `Arc` from `view.documents`) must invalidate
/// `panel_summaries_cache`, while unchanged reads reuse the same `Arc`.
#[tokio::test]
async fn panel_summaries_cache_invalidates_on_same_version_document_replacement() {
    let mut app = app();
    let key = hc_proto::watch::DocKey {
        machine: None,
        name: crate::panel::data::DOCUMENT.into(),
    };
    let make_doc = |title: &str| {
        Arc::new(hc_proto::watch::Document {
            value: serde_json::json!({
                "schema": "backlot/1",
                "updated_ms": 1,
                "studios": [{
                    "id": "acme-shop",
                    "title": title,
                    "state": "live",
                    "requirement_version": 1,
                    "mode": "standard",
                    "open_reviews": 0,
                    "waiting": 0,
                    "roles": []
                }]
            }),
            version: 1,
            fetching: false,
            error: None,
        })
    };

    app.view.documents_mut().insert(key.clone(), make_doc("First Title"));
    let first = app.panel_summaries_shared();
    assert_eq!(first[0].summary.studios[0].title, "First Title");
    let hit = app.panel_summaries_shared();
    assert!(
        Arc::ptr_eq(&first, &hit),
        "unchanged view must hit the summaries cache"
    );

    // Drop the old Arc from `view.documents` and insert a fresh Arc at the
    // exact same `version: 1` (plus same generation, fetching, error).
    // Because the cache holds an owning Arc clone of the old Document, the new
    // allocation cannot alias the old pointer (no ABA reuse).
    app.view.documents_mut().remove(&key);
    app.view.documents_mut().insert(key, make_doc("Second Title"));
    let second = app.panel_summaries_shared();
    assert!(
        !Arc::ptr_eq(&first, &second),
        "replacing Document at the same version must invalidate the cache"
    );
    assert_eq!(second[0].summary.studios[0].title, "Second Title");
}

/// H-26: `panel_decide` and `cast_decide` (`y`/`d`) ignore non-prompt
/// attentions (`launch refused`, `owed`, `stalled`, `over budget`, `outward action`)
/// instead of opening `DirOverride` or sending `backlot approve`.
#[tokio::test]
async fn panel_and_cast_decide_ignore_non_prompt_attentions() {
    let mut app = app_with(&["t1"]);
    app.set_plain(false);
    app.area = (120, 36);
    app.hollywood.mode = crate::hollywood::LayerMode::Hidden;
    let doc_key = hc_proto::watch::DocKey {
        machine: None,
        name: "backlot".into(),
    };
    let doc = serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1,
        "studios": [{
            "id": "acme-shop",
            "title": "Acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 1,
            "roles": [{
                "role": "actor-t1-c1",
                "name": "alice",
                "terminal": "t1",
                "state": "live",
                "task": "t1",
                "attention": "launch refused",
                "attention_class": "needs_you",
                "attention_seq": 19,
                "attention_user": false,
                "can_answer_prompt": true
            }]
        }]
    });
    app.view.documents_mut().insert(
        doc_key,
        Arc::new(hc_proto::watch::Document {
            value: doc,
            version: 1,
            ..Default::default()
        }),
    );
    app.focused = Some("t1".into());
    app.reconcile_published_view();

    // Dock `y`/`d` on a non-prompt attention must stay inert.
    app.panel.mode = crate::panel::PanelMode::Expanded;
    app.panel.focused = true;
    app.panel.selected = Some(crate::panel::Target::Person(
        crate::studio::StudioKey::local("acme-shop"),
        "actor-t1-c1".into(),
    ));
    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Char('y'),
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    assert!(app.studio_dialog.is_none(), "dock y must not open DirOverride");

    // Cast `y`/`d` on the same non-prompt attention must also stay inert.
    app.cast_focus_enter();
    app.cast_focus = Some(crate::focus::CastTarget::Role {
        studio: crate::studio::StudioKey::local("acme-shop"),
        role: "actor-t1-c1".into(),
    });
    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Char('d'),
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    assert!(app.studio_dialog.is_none(), "cast d must not open DirOverride");
}

/// M-21: `open_clear_attention_confirm` strips `" — needs the user"` before
/// calling `is_prompt_reason`, so user-owned permission prompts show the
/// prompt-drop warning instead of the generic attention text.
#[tokio::test]
async fn clear_attention_confirm_recognizes_user_suffixed_permission_prompt() {
    let mut app = app();
    let key = crate::studio::StudioKey::local("acme-shop");

    app.open_clear_attention_confirm(
        key.clone(),
        "producer".into(),
        "producer",
        7,
        Some("permission prompt — needs the user"),
    );
    let Some(crate::studio_dialog::StudioDialog::Confirm(d)) = &app.studio_dialog else {
        panic!("expected ClearAttention confirm dialog");
    };
    assert!(
        d.body
            .contains("drop producer's open prompt without answering it"),
        "expected prompt-drop warning, got: {}",
        d.body
    );

    // Non-prompt attention still shows the generic reason text.
    app.open_clear_attention_confirm(
        key,
        "producer".into(),
        "producer",
        8,
        Some("launch refused"),
    );
    let Some(crate::studio_dialog::StudioDialog::Confirm(d2)) = &app.studio_dialog else {
        panic!("expected ClearAttention confirm dialog");
    };
    assert!(
        d2.body
            .contains("clear producer's open attention (launch refused)"),
        "expected generic attention body, got: {}",
        d2.body
    );
}
