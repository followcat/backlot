//! Finished and archived studios stay reachable while the stage runs:
//! its document drops finished studios to stay small, so the ledger
//! list joins them, and the Call Sheet title's `Finished & archived
//! studios…` lists every one with its own menu or the restore list.
use super::*;
use crate::chrome::menu::ContextMenuTarget;
use crate::studio_menu::{MenuKind, StudioAct, StudioMenu};

/// This core's ledger: `acme-shop` is live in the document (the
/// document wins), `old-shop` the document no longer lists.
const LEDGER: &str = r#"{"studios": [
    {"name": "acme-shop", "state": "finished"},
    {"name": "beta-tools", "state": "finished"},
    {"name": "old-shop", "state": "finished"}
]}"#;

const ARCHIVED: &str = r#"{"archived": [
    {"name": "gone-shop-20260101T120000Z", "stamp": "20260101T120000Z",
     "studio": "gone-shop"}
]}"#;

fn shelf_app() -> App {
    let mut app = app_with_hollywood();
    assert!(app.machine_stage_running(None), "the fixture's stage runs");
    let now = std::time::Instant::now();
    app.studio_index.note_reply(None, true, now, Ok(LEDGER));
    app.studio_index
        .note_archived_reply(None, now, Ok(ARCHIVED));
    app
}

fn open_menu(app: &App) -> StudioMenu {
    let Some(menu) = &app.menu else {
        panic!("no menu open");
    };
    let ContextMenuTarget::Studio(menu) = &menu.target else {
        panic!("a studio menu — {:?}", menu.target);
    };
    (**menu).clone()
}

fn press(app: &mut App, menu: &StudioMenu, pick: impl Fn(&crate::studio_menu::StudioItem) -> bool) {
    let items = menu.items();
    let index = items
        .iter()
        .position(pick)
        .unwrap_or_else(|| panic!("no such row: {items:?}"));
    app.menu = None;
    app.studio_menu_activate(menu, index);
}

#[tokio::test]
async fn a_running_stage_still_lists_the_ledgers_finished_studios() {
    let app = shelf_app();
    let ids = app.machine_finished_ids(None);
    assert!(ids.contains(&"old-shop".to_owned()), "{ids:?}");
    assert!(ids.contains(&"beta-tools".to_owned()), "{ids:?}");
    assert!(
        !ids.contains(&"acme-shop".to_owned()),
        "the document's live state wins: {ids:?}"
    );
}

#[tokio::test]
async fn the_call_sheet_title_menu_reaches_finished_and_archived_studios() {
    let mut app = shelf_app();
    app.area = (120, 32);
    app.hollywood_menu(&Target::Title, (1, 1));
    let title = open_menu(&app);
    press(&mut app, &title, |item| item.act == StudioAct::Shelf);
    let shelf = open_menu(&app);
    assert_eq!(shelf.kind, MenuKind::Shelf);
    let labels: Vec<String> = shelf.items().into_iter().map(|i| i.label).collect();
    assert!(
        labels.contains(&"old-shop · finished…".to_owned()),
        "{labels:?}"
    );
    assert!(
        labels.contains(&"Archived studios (1)…".to_owned()),
        "{labels:?}"
    );
    press(&mut app, &shelf, |item| {
        item.label == "old-shop · finished…"
    });
    let finished = open_menu(&app);
    assert_eq!(
        finished.studio.as_ref().map(|key| key.id.as_str()),
        Some("old-shop")
    );
    assert!(
        finished.items().iter().any(|i| i.act == StudioAct::Reopen),
        "the finished menu offers the reopen"
    );
    // The archive row opens the restore list.
    press(&mut app, &shelf, |item| {
        item.label == "Archived studios (1)…"
    });
    assert!(app.studio_dialog.is_some(), "the restore list");
}
