//! Confirming or falsifying the #465 item 5 hypothesis: can role-restart
//! churn alone pull `Studio::current` away from the selected studio?
//!
//! These sequences model what `sync_with_shell` receives while a role's
//! terminal dies and resumes in a new terminal (state lost/closed, the
//! seat dropped, the shell focus unchanged, delayed or moved). The latch
//! only follows `focused`; it never changes it. In the client,
//! `App::reconcile_published_view` settles `App::focused` first — from the
//! shared layout document (`follow_shared_focus`) or the dead-pane
//! fallback (`focus_missing`) — and only then calls `sync_studio`, which
//! passes that focus to `sync_with_shell`. So churn that leaves the focus
//! on the studio (or on a terminal no studio owns) keeps `current`, and
//! the only move is the shell's own focus move to another studio's
//! terminal. Neutral fixtures only (`acme-shop`, `night-owl`, `alice`,
//! `bob`).
use super::*;
use backlot_model::summary::Summary;

/// A summary with role `role` of studio `index` re-seated: `terminal`
/// (or unseated) and `state`, every other entry unchanged.
fn reseat(index: usize, role: usize, terminal: Option<&str>, state: &str) -> Summary {
    let mut doc = two_studio_json();
    let entry = doc["studios"][index]["roles"][role]
        .as_object_mut()
        .unwrap();
    match terminal {
        Some(terminal) => {
            entry.insert("terminal".into(), terminal.into());
        }
        None => {
            entry.remove("terminal");
        }
    }
    entry.insert("state".into(), state.into());
    serde_json::from_value(doc).unwrap()
}

/// The night-owl role cursor spelling.
fn night_owl_cursor(terminal: &str) -> Option<StudioFocus> {
    Some(StudioFocus::Role(
        StudioKey::local("night-owl"),
        terminal.into(),
    ))
}

/// The person is in night-owl. `bob`'s terminal dies (lost, closed, then
/// dropped from the summary) and returns in a new terminal while the
/// shell keeps its focus: `current` and the role cursor stay put.
#[test]
fn restart_churn_keeps_the_studio_while_the_shell_stays_put() {
    let night_owl = StudioKey::local("night-owl");
    let mut studio = Studio::default();
    studio.sync(&[local(&summary())], Some("t9"));
    assert_eq!(studio.current, Some(night_owl.clone()));
    assert_eq!(studio.focus, night_owl_cursor("t9"));

    for doc in [
        reseat(1, 1, Some("t9"), "lost"),
        reseat(1, 1, Some("t9"), "closed"),
        reseat(1, 1, None, "closed"),
    ] {
        studio.sync(&[local(&doc)], Some("t9"));
        assert_eq!(studio.current, Some(night_owl.clone()));
        assert_eq!(studio.focus, night_owl_cursor("t9"));
    }

    // The resumed role's new terminal is seated; the shell still points
    // at the old one, so only the seat changed.
    studio.sync(&[local(&reseat(1, 1, Some("t19"), "live"))], Some("t9"));
    assert_eq!(studio.current, Some(night_owl));
    assert_eq!(studio.focus, night_owl_cursor("t9"));
}

/// Summary ticks and shell focus updates arrive in either order during
/// a reopen; both orders land `current` back on the same studio.
#[test]
fn a_reopened_terminals_focus_belongs_to_the_same_studio() {
    let night_owl = StudioKey::local("night-owl");
    let reopened = reseat(1, 1, Some("t19"), "live");

    // Summary first: the seat arrives before the shell moves onto it.
    let mut summary_first = Studio::default();
    summary_first.sync(&[local(&summary())], Some("t9"));
    summary_first.sync(&[local(&reopened)], Some("t9"));
    assert_eq!(summary_first.current, Some(night_owl.clone()));
    summary_first.sync(&[local(&reopened)], Some("t19"));
    assert_eq!(summary_first.current, Some(night_owl.clone()));
    assert_eq!(summary_first.focus, night_owl_cursor("t19"));

    // Shell first: the summary still says closed when the new terminal
    // holds the focus. `current` holds, and the seat promotes the cursor.
    let mut shell_first = Studio::default();
    shell_first.sync(&[local(&summary())], Some("t9"));
    shell_first.sync(&[local(&reseat(1, 1, None, "closed"))], Some("t19"));
    assert_eq!(shell_first.current, Some(night_owl.clone()));
    assert_eq!(shell_first.focus, None);
    shell_first.sync(&[local(&reopened)], Some("t19"));
    assert_eq!(shell_first.current, Some(night_owl));
    assert_eq!(shell_first.focus, night_owl_cursor("t19"));
}

/// hc's fallback when a role dies lands on a non-studio terminal or on a
/// sibling in the same studio: neither moves `current`.
#[test]
fn a_restart_fallback_within_or_outside_the_studio_keeps_it_current() {
    let night_owl = StudioKey::local("night-owl");
    let mut studio = Studio::default();
    studio.sync(&[local(&summary())], Some("t9"));

    // A terminal no studio owns: the current studio stays as it was and
    // the role cursor clears so role keys do not hijack shell bindings.
    studio.sync(&[local(&summary())], Some("t99"));
    assert_eq!(studio.current, Some(night_owl.clone()));
    assert_eq!(studio.focus, None);

    // A sibling in the same studio takes the focus: the cursor moves,
    // the studio does not.
    studio.sync(&[local(&summary())], Some("t8"));
    assert_eq!(studio.current, Some(night_owl.clone()));
    assert_eq!(studio.focus, night_owl_cursor("t8"));
    assert_eq!(
        studio.remembered.get(&night_owl).map(String::as_str),
        Some("producer")
    );

    // bob reopens in a new terminal while the sibling keeps the focus.
    studio.sync(&[local(&reseat(1, 1, Some("t19"), "live"))], Some("t8"));
    assert_eq!(studio.current, Some(night_owl));
    assert_eq!(studio.focus, night_owl_cursor("t8"));
}

/// The one path that changes `current` is a shell focus move to another
/// studio's terminal. The latch reads `focused`; it never moves it. So a
/// jump seen in a real client comes from the shell focus layer, not from
/// this churn handling.
#[test]
fn only_a_shell_focus_move_to_another_studio_pulls_the_studio_with_it() {
    let night_owl = StudioKey::local("night-owl");
    let mut stayed = Studio::default();
    let mut moved = Studio::default();
    for studio in [&mut stayed, &mut moved] {
        studio.sync(&[local(&summary())], Some("t9"));
    }

    // Same churn tick, same focused terminal: nothing moves.
    let closed = reseat(1, 1, None, "closed");
    let unchanged = [local(&closed)];
    stayed.sync(&unchanged, Some("t9"));
    assert_eq!(stayed.current, Some(night_owl));

    // hc hands the focus to acme-shop's producer after bob's terminal
    // dies: the latch follows the shell, because the shell moved.
    moved.sync(&unchanged, Some("t1"));
    assert_eq!(moved.current, Some(StudioKey::local("acme-shop")));
    assert_eq!(
        moved.focus,
        Some(StudioFocus::Role(
            StudioKey::local("acme-shop"),
            "t1".into()
        ))
    );
}

/// A studio-row selection survives another studio's role restart while
/// the shell keeps its focus.
#[test]
fn a_selected_studio_row_survives_another_studios_churn() {
    let night_owl = StudioKey::local("night-owl");
    let mut studio = Studio::default();
    studio.sync(&[local(&summary())], Some("t9"));
    studio.set_studio_focus(night_owl.clone());
    studio.sync(&[local(&reseat(0, 1, Some("t14"), "live"))], Some("t9"));
    assert_eq!(studio.current, Some(night_owl.clone()));
    assert_eq!(studio.focus, Some(StudioFocus::Studio(night_owl)));
}
