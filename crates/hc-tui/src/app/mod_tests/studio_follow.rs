//! `Alt+PgUp`/`Alt+PgDn` also switch the main pane: the studio stepped to
//! shows the member it was last left on, by the same fallback order
//! `focus_studio` uses — remembered member, producer, first live person,
//! first live shell. A step from a terminal moves the keys to the landed
//! member's terminal; a step from the lot or the machines tree swaps the
//! pane but leaves that surface focused, its selection on the studio.
//! A settled studio with no live member becomes the studio-at-rest card, quietly.
//! Neutral fixtures only (`acme-shop`, `night-owl`, `ghost`).

use super::*;
use crate::app::input::UiEvent;
use crate::panel::PanelMode;
use crate::studio::StudioKey;
use hc_proto::watch::Document;

/// `acme-shop`: producer `t1`, actor alice `t4`. `night-owl`: producer
/// `t7`, writer `t8`. `ghost`: one closed seat — settled, nobody live.
fn follow_json() -> serde_json::Value {
    serde_json::json!({
        "schema": "backlot/1", "updated_ms": 1,
        "studios": [
            {
                "id": "acme-shop", "title": "Acme shop", "state": "live",
                "requirement_version": 1, "mode": "standard",
                "open_reviews": 0, "waiting": 0,
                "roles": [
                    { "role": "producer", "name": "producer", "terminal": "t1",
                      "state": "live", "work": "working" },
                    { "role": "actor-alice", "name": "alice", "terminal": "t4",
                      "state": "live", "work": "working", "task": "task-1" }
                ]
            },
            {
                "id": "night-owl", "title": "Night owl", "state": "live",
                "requirement_version": 1, "mode": "standard",
                "open_reviews": 0, "waiting": 0,
                "roles": [
                    { "role": "producer", "name": "owl-producer", "terminal": "t7",
                      "state": "live", "work": "waiting" },
                    { "role": "writer", "name": "owl-writer", "terminal": "t8",
                      "state": "live", "work": "working" }
                ]
            },
            {
                "id": "ghost", "title": "Ghost", "state": "live",
                "requirement_version": 1, "mode": "standard",
                "open_reviews": 0, "waiting": 0,
                "roles": [
                    { "role": "actor-eve", "name": "eve",
                      "state": "closed", "resumable": true }
                ]
            }
        ]
    })
}

fn follow_app() -> App {
    let mut app = app_with(&["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t99"]);
    app.set_plain(false);
    let mut stage = crate::sidebar::fixture::term("t9");
    stage.name = Some("backlot-stage".into());
    stage.state = "live".into();
    let terminals: Vec<_> = app
        .view
        .inventory
        .terminals()
        .values()
        .cloned()
        .chain([stage])
        .collect();
    app.view.inventory_mut().replace(2, terminals);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: follow_json(),
            ..Document::default()
        }
        .into(),
    );
    app.focused = Some("t1".into());
    app.reconcile_published_view();
    app.hollywood.mode = crate::hollywood::LayerMode::Hidden;
    app
}

fn alt(app: &mut App, k: hc_vt::Key) {
    super::studio::alt(app, k);
}

fn press_tree_chord(app: &mut App) {
    for key in [
        term_key(
            hc_vt::Key::Char('b'),
            hc_vt::Mods::CTRL,
            hc_vt::Action::Press,
        ),
        term_key(
            hc_vt::Key::Char('t'),
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        ),
    ] {
        app.on_input(UiEvent::Key(key), app.area.0);
    }
}

// ---------- the landed member ----------

#[tokio::test]
async fn a_step_lands_the_remembered_member_of_the_studio_it_reaches() {
    let mut app = follow_app();
    // Leave night-owl on its writer, then go back to acme-shop's
    // producer: each studio remembers the person it was left on.
    app.focus_pane("t8".into());
    assert_eq!(app.studio.current, Some("night-owl".into()));
    app.focus_pane("t1".into());
    assert_eq!(app.studio.current, Some("acme-shop".into()));
    assert_eq!(
        app.studio
            .remembered
            .get(&StudioKey::local("night-owl"))
            .map(String::as_str),
        Some("writer")
    );

    // `Alt+PgDn` from acme's producer lands night-owl's writer.
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    assert_eq!(
        app.focused.as_deref(),
        Some("t8"),
        "the remembered writer lands in the main pane"
    );
    assert_eq!(
        app.studio.focus,
        Some(crate::studio::StudioFocus::Role(
            StudioKey::local("night-owl"),
            "t8".into()
        ))
    );

    // Stepping back lands acme's producer.
    alt(&mut app, hc_vt::Key::PageUp);
    assert_eq!(app.studio.current, Some("acme-shop".into()));
    assert_eq!(app.focused.as_deref(), Some("t1"));
}

#[tokio::test]
async fn a_step_with_no_remembered_member_lands_the_producer() {
    let mut app = follow_app();
    app.studio.remembered.clear();
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    assert_eq!(
        app.focused.as_deref(),
        Some("t7"),
        "the producer is the fallback"
    );
}

#[tokio::test]
async fn repeated_steps_anchor_on_the_studio_just_landed_on() {
    let mut app = follow_app();
    // acme → night-owl → ghost → acme, each step from the last landing.
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("ghost".into()));
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("acme-shop".into()), "wraps");
    assert_eq!(app.focused.as_deref(), Some("t1"));
}

// ---------- keyboard ownership ----------

#[tokio::test]
async fn a_step_from_the_lot_keeps_the_lot_focused_on_the_new_studio() {
    let mut app = follow_app();
    app.area = (120, 24);
    app.panel.mode = PanelMode::Expanded;
    app.panel.focused = true;
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    assert_eq!(app.focused.as_deref(), Some("t7"), "the pane swapped");
    assert!(app.panel_focused(), "the lot kept the keys");
    assert_eq!(
        app.panel.selected.as_ref().and_then(|t| t.studio()),
        Some(&StudioKey::local("night-owl")),
        "the lot's cursor sits on the studio it landed on"
    );
    // Keeping stepping from the lot still works.
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("ghost".into()));
}

#[tokio::test]
async fn a_step_from_the_machines_tree_keeps_the_tree_focused() {
    let mut app = follow_app();
    app.area = (120, 28);
    draw_to(&mut app, 120, 28);
    press_tree_chord(&mut app);
    assert!(app.tree_focused(), "the tree owns the keys");
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    assert_eq!(app.focused.as_deref(), Some("t7"), "the pane swapped");
    assert!(app.tree_focused(), "the tree kept the keys");
    let row = app.tree_focus.clone().expect("a tree row");
    assert!(
        app.tree_rows().contains(&row),
        "cursor remains on a valid tree row"
    );
    // Live studios are deduplicated into Cast/Lot rather than shown in the left tree.
    assert!(
        !app.tree_rows().iter().any(|r| matches!(
            r,
            crate::chrome::studio_tree::SidebarRow::Studio {
                row: crate::chrome::studio_tree::Row::Studio { id, .. },
                ..
            } if id == "night-owl"
        )),
        "live studios stay deduplicated from the left tree"
    );
}

// ---------- nobody live ----------

#[tokio::test]
async fn a_settled_studio_with_no_live_member_leaves_the_pane_quietly() {
    let mut app = follow_app();
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.focused.as_deref(), Some("t7"));
    // On to ghost: settled, one closed seat. It becomes current, the
    // pane stays put and nothing is announced.
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("ghost".into()));
    assert_eq!(
        app.focused.as_deref(),
        Some("t7"),
        "the main pane is unchanged"
    );
    assert!(app.notice.is_none(), "stepping is quiet");
    assert!(
        app.ns_pending_focus.is_none(),
        "a settled studio has no seat to queue"
    );
    assert_eq!(
        app.studio_rest_active().map(|rest| rest.key.id.as_str()),
        Some("ghost"),
        "the main pane is the studio-at-rest card"
    );
}

// ---------- the explicit Enter keeps its notice ----------

#[tokio::test]
async fn enter_on_a_tree_row_still_lands_the_member_and_leaves_the_tree() {
    let mut app = follow_app();
    app.area = (120, 28);
    draw_to(&mut app, 120, 28);
    press_tree_chord(&mut app);
    // Non-studio workspace `space-t99` stays in the left tree and Enter switches to `t99`.
    let row = app
        .tree_rows()
        .into_iter()
        .find(|row| {
            matches!(
                row,
                crate::chrome::studio_tree::SidebarRow::Workspace { workspace_id, .. }
                    if workspace_id == "space-t99" || workspace_id.ends_with(":space-t99")
            )
        })
        .expect("t99 workspace row");
    app.tree_focus = Some(row);
    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Enter,
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    assert_eq!(
        app.focused.as_deref(),
        Some("t99"),
        "Enter focuses the tree workspace's terminal"
    );
    assert!(!app.tree_focused(), "Enter leaves the tree for the pane");
}

// ---------- the key itself ----------

#[tokio::test]
async fn alt_pagedown_steps_and_lands_the_remembered_member() {
    let mut app = follow_app();
    // Leave night-owl on its writer.
    app.focus_pane("t8".into());
    app.focus_pane("t1".into());
    alt(&mut app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("night-owl".into()));
    assert_eq!(
        app.focused.as_deref(),
        Some("t8"),
        "the remembered writer lands"
    );
}

#[tokio::test]
async fn alt_left_with_defaults_reaches_the_terminal_and_does_not_step() {
    let mut app = follow_app();
    let before = app.pane.input_backlog().0;
    alt(&mut app, hc_vt::Key::ArrowLeft);
    alt(&mut app, hc_vt::Key::ArrowRight);
    assert_eq!(
        app.studio.current,
        Some("acme-shop".into()),
        "no studio step ran"
    );
    assert_eq!(app.focused.as_deref(), Some("t1"));
    assert_eq!(
        app.pane.input_backlog().0,
        before + 2,
        "the terminal got both keys"
    );
}

#[tokio::test]
async fn a_config_that_keeps_alt_right_still_steps() {
    let mut app = follow_app();
    let dir = crate::test_support::TestDir::new("studio-alt-right");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "[keys]\nnext_studio = \"alt+right\"\n").unwrap();
    let (config, notice) = crate::panel::load(&path);
    assert!(notice.is_none());
    app.set_panel_config(config, notice, &path);
    alt(&mut app, hc_vt::Key::ArrowRight);
    assert_eq!(
        app.studio.current,
        Some("night-owl".into()),
        "the user's alt+right steps studios"
    );
    assert_eq!(app.focused.as_deref(), Some("t7"));
}

// ---------- studio-at-rest regression coverage ----------

fn step_to_ghost(app: &mut App) {
    alt(app, hc_vt::Key::PageDown);
    alt(app, hc_vt::Key::PageDown);
    assert_eq!(app.studio.current, Some("ghost".into()));
    assert_eq!(
        app.studio_rest_active().map(|rest| rest.key.id.as_str()),
        Some("ghost")
    );
}

#[tokio::test]
async fn the_rest_view_draws_the_studio_card_and_bare_header() {
    let mut app = follow_app();
    step_to_ghost(&mut app);
    let screen = screen_lines(&draw_to(&mut app, 100, 32)).join("\n");
    assert!(screen.contains("ghost"), "studio title missing:\n{screen}");
    assert!(screen.contains("eve"), "cast row missing:\n{screen}");
    assert!(
        !screen.contains("night-owl ›"),
        "another studio's terminal header leaked:\n{screen}"
    );
}

#[tokio::test]
async fn typed_keys_and_paste_reach_no_terminal_while_rest_is_visible() {
    let mut app = follow_app();
    step_to_ghost(&mut app);
    let before = app.pane.input_backlog().0;
    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Char('x'),
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    app.on_input(UiEvent::Paste(b"paste".to_vec()), app.area.0);
    assert_eq!(app.pane.input_backlog().0, before);
}

#[tokio::test]
async fn focusing_a_terminal_clears_the_rest_view() {
    let mut app = follow_app();
    step_to_ghost(&mut app);
    app.focus_pane("t7".into());
    assert!(app.studio_rest_active().is_none());
    assert_eq!(app.focused.as_deref(), Some("t7"));
}

#[tokio::test]
async fn a_committed_switch_to_a_resumable_parked_studio_wakes_once() {
    let mut app = follow_app();
    let mut doc = follow_json();
    doc["studios"][2]["parked"] = serde_json::json!({
        "by": "stage", "since_ms": 1, "mode": "auto"
    });
    doc["studios"][2]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "state": "closed", "resumable": true }
    ]);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_panel_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok(()) })
    }));
    app.focus_studio(&StudioKey::local("ghost"));
    app.wake_rest_producer(&StudioKey::local("ghost"));
    let calls = recorded.lock().unwrap();
    let wakes: Vec<_> = calls
        .iter()
        .filter(|argv| argv.starts_with(&["studio".into(), "unpark".into()]))
        .collect();
    assert_eq!(wakes.len(), 1, "exactly one wake: {calls:?}");
}

#[tokio::test]
async fn stepping_past_a_parked_studio_does_not_wake_it() {
    let mut app = follow_app();
    let mut doc = follow_json();
    doc["studios"][2]["parked"] = serde_json::json!({
        "by": "stage", "since_ms": 1, "mode": "auto"
    });
    doc["studios"][2]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "state": "closed", "resumable": true }
    ]);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_panel_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok(()) })
    }));
    step_to_ghost(&mut app);
    assert!(recorded.lock().unwrap().is_empty());
    assert!(app.studio_rest_active().is_some());
}

fn park_ghost(app: &mut App) {
    let mut doc = follow_json();
    doc["studios"][2]["parked"] = serde_json::json!({
        "by": "stage", "since_ms": 1, "mode": "auto"
    });
    doc["studios"][2]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "state": "closed", "resumable": true }
    ]);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
}

fn argv_recorder(app: &mut App) -> std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>> {
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_panel_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok(()) })
    }));
    recorded
}

#[tokio::test]
async fn enter_on_the_rest_view_wakes_the_producer_once() {
    let mut app = follow_app();
    park_ghost(&mut app);
    let recorded = argv_recorder(&mut app);
    app.focus_studio(&StudioKey::local("ghost"));
    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Enter,
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    let calls = recorded.lock().unwrap();
    let wakes = calls
        .iter()
        .filter(|argv| argv.starts_with(&["studio".into(), "unpark".into()]))
        .count();
    assert_eq!(wakes, 1, "Enter did not add a second wake: {calls:?}");
    assert!(
        screen_lines(&draw_to(&mut app, 100, 32))
            .join("\n")
            .contains("waking producer…")
    );
}

#[tokio::test]
async fn a_finished_studio_is_never_woken() {
    let mut app = follow_app();
    let mut doc = follow_json();
    doc["studios"][2]["state"] = serde_json::json!("finished");
    doc["studios"][2]["parked"] = serde_json::json!({
        "by": "user", "since_ms": 1, "mode": "manual"
    });
    doc["studios"][2]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "state": "closed", "resumable": true }
    ]);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = argv_recorder(&mut app);
    app.focus_studio(&StudioKey::local("ghost"));
    assert!(recorded.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_rest_view_stays_readable_in_a_narrow_layout() {
    let mut app = follow_app();
    step_to_ghost(&mut app);
    let screen = screen_lines(&draw_to(&mut app, 42, 14)).join("\n");
    assert!(screen.contains("ghost"), "narrow title missing:\n{screen}");
    assert!(
        screen.contains("settled"),
        "narrow state missing:\n{screen}"
    );
}

#[tokio::test]
async fn a_member_appearing_while_the_studio_rests_lands_and_clears_the_view() {
    let mut app = follow_app();
    step_to_ghost(&mut app);
    assert!(app.ns_pending_focus.is_none(), "ghost begins settled");
    let mut doc = follow_json();
    doc["studios"][2]["roles"] = serde_json::json!([
        { "role": "producer", "name": "producer", "terminal": "t60", "state": "live" }
    ]);
    let mut seat = crate::sidebar::fixture::term("t60");
    seat.labels.insert("herdr.space".into(), "ghost".into());
    seat.labels.insert("herdr.tab".into(), "producer".into());
    let terms: Vec<_> = app
        .view
        .inventory
        .terminals()
        .values()
        .cloned()
        .chain([seat])
        .collect();
    app.view.inventory_mut().replace(3, terms);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    assert_eq!(app.focused.as_deref(), Some("t60"));
    assert!(app.studio_rest_active().is_none());
}

/// Through a server that refuses the wake, the card must not keep
/// saying `waking producer…`: it shows why, and Enter tries again.
#[tokio::test]
async fn a_refused_wake_shows_why_and_enter_retries() {
    let mut app = follow_app();
    park_ghost(&mut app);
    let recorded = argv_recorder(&mut app);
    app.focus_studio(&StudioKey::local("ghost"));
    let wake = app
        .actions
        .pending
        .iter()
        .find(|p| p.action.name == "wake ghost")
        .expect("the committed switch sent a wake")
        .clone();
    app.on_action_reply((wake.id, Err("not available through the server yet".into())));
    let rest = app.studio_rest_active().expect("still at rest");
    assert!(!rest.wake_sent);
    assert_eq!(
        rest.wake_failed.as_deref(),
        Some("not available through the server yet")
    );
    let screen = screen_lines(&draw_to(&mut app, 100, 32)).join("\n");
    assert!(
        screen.contains("wake failed: not available through the server yet"),
        "{screen}"
    );
    assert!(screen.contains("⏎ retry wake"), "{screen}");
    assert!(!screen.contains("waking producer…"), "{screen}");

    app.on_input(
        UiEvent::Key(term_key(
            hc_vt::Key::Enter,
            hc_vt::Mods::NONE,
            hc_vt::Action::Press,
        )),
        app.area.0,
    );
    let wakes = recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|argv| argv.starts_with(&["studio".into(), "unpark".into()]))
        .count();
    assert_eq!(wakes, 2, "Enter retries the refused wake once");
    let rest = app.studio_rest_active().expect("still at rest");
    assert!(rest.wake_sent && rest.wake_failed.is_none());
}
