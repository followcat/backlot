//! Applying a card on the Call Sheet keeps the keys on the waiting
//! rows: once the card retires from the document, the row that took
//! its place is selected — the next thing to approve — never a studio
//! frame while work still waits.
use super::*;

/// Publish `summary_json` with Hollywood's open cards set to `ids`.
fn publish_cards(app: &mut App, ids: &[&str], updated_ms: u64) {
    let mut value = summary_json();
    value["updated_ms"] = serde_json::json!(updated_ms);
    value["hollywood"]["cards"] = ids
        .iter()
        .map(|id| {
            serde_json::json!({
                "id": id, "studio": "acme-shop",
                "action": "pause t1", "why": format!("card {id}")
            })
        })
        .collect();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
}

fn applied(recorded: &std::sync::Mutex<Vec<Vec<String>>>) -> Vec<String> {
    recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|argv| argv[..2] == ["card", "apply"])
        .map(|argv| argv[2].clone())
        .collect()
}

#[tokio::test]
async fn an_applied_card_hands_the_selection_to_the_next_card() {
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    publish_cards(&mut app, &["c3", "c4", "c5"], 2);
    app.hollywood_select(Target::Card("c3".into()));
    key(&mut app, hc_vt::Key::Char('a'));
    // The stage records the apply; the next publish drops c3.
    publish_cards(&mut app, &["c4", "c5"], 3);
    assert_eq!(app.hollywood.selected, Some(Target::Card("c4".into())));
    key(&mut app, hc_vt::Key::Char('a'));
    publish_cards(&mut app, &["c5"], 4);
    assert_eq!(app.hollywood.selected, Some(Target::Card("c5".into())));
    assert_eq!(applied(&recorded), ["c3", "c4"]);
}

#[tokio::test]
async fn the_last_card_hands_the_selection_to_a_row_still_waiting() {
    let mut app = app_with_hollywood();
    let (_recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    publish_cards(&mut app, &["c3", "c4"], 2);
    app.hollywood_select(Target::Card("c4".into()));
    key(&mut app, hc_vt::Key::Char('a'));
    publish_cards(&mut app, &["c3"], 3);
    let sel = app.hollywood.selected.clone().expect("a selection");
    assert_eq!(
        crate::hollywood::Section::of(&sel),
        crate::hollywood::Section::Waiting,
        "still on the waiting rows: {sel:?}"
    );
    assert!(
        app.hollywood_targets().contains(&sel),
        "the selection is a row on screen: {sel:?}"
    );
}
