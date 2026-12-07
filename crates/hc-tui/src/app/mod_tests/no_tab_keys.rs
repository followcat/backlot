//! backlot binds no tab keys — neither its defaults nor a tab entry in
//! herdr's own `[keys]` — so their chords stay free: `Ctrl+B t` focuses
//! the tree and `Alt+Left`/`Alt+Right` reach the program. Tabs are
//! opened, renamed and closed from the tab bar's menu.

use super::studio_machines::two_machine_studio_app;
use super::*;

/// herdr's `[keys]` with every tab action bound — `new_tab` on the
/// tree's `prefix+t`, the usual `alt+left`/`alt+right`.
fn herdr_tab_keys() -> crate::config::Config {
    toml::from_str(
        "[keys]\n\
         new_tab = 'prefix+t'\n\
         rename_tab = 'prefix+shift+t'\n\
         previous_tab = 'alt+left'\n\
         next_tab = 'alt+right'\n\
         move_tab_previous = 'alt+shift+left'\n\
         move_tab_next = 'alt+shift+right'\n\
         switch_tab = 'prefix+1..9'\n\
         close_tab = 'prefix+shift+x'\n\
         [keys.indexed]\n\
         tabs = 'alt'\n",
    )
    .unwrap()
}

fn key(app: &mut App, k: hc_vt::Key, mods: hc_vt::Mods) {
    app.on_input(
        UiEvent::Key(term_key(k, mods, hc_vt::Action::Press)),
        app.area.0,
    );
}

#[test]
fn no_tab_action_has_a_key() {
    for keybinds in [
        crate::config::Config::default().keybinds(),
        herdr_tab_keys().keybinds(),
    ] {
        for (name, bound) in [
            ("new_tab", &keybinds.new_tab),
            ("rename_tab", &keybinds.rename_tab),
            ("previous_tab", &keybinds.previous_tab),
            ("next_tab", &keybinds.next_tab),
            ("move_tab_previous", &keybinds.move_tab_previous),
            ("move_tab_next", &keybinds.move_tab_next),
            ("close_tab", &keybinds.close_tab),
        ] {
            assert!(bound.bindings.is_empty(), "{name} has a key");
        }
        assert!(keybinds.switch_tab.is_empty(), "switch_tab has a key");
    }
}

#[tokio::test]
async fn herdrs_new_tab_on_prefix_t_leaves_the_chord_to_the_tree() {
    let mut app = two_machine_studio_app();
    app.area = (120, 28);
    app.live = herdr_tab_keys().live_keybinds();
    draw_to(&mut app, 120, 28);
    key(&mut app, hc_vt::Key::Char('b'), hc_vt::Mods::CTRL);
    key(&mut app, hc_vt::Key::Char('t'), hc_vt::Mods::NONE);
    assert!(
        app.tree_focused(),
        "Ctrl+B t focuses the tree, not a new tab"
    );
}

#[tokio::test]
async fn alt_left_and_right_reach_the_program() {
    let mut app = app_with_tabs(&[("t1", "space-a", "tab-1"), ("t2", "space-a", "tab-2")]);
    app.live = herdr_tab_keys().live_keybinds();
    app.focused = Some("t1".into());
    app.reconcile_published_view();
    let before = app.pane.input_backlog().0;
    key(&mut app, hc_vt::Key::ArrowLeft, hc_vt::Mods::ALT);
    key(&mut app, hc_vt::Key::ArrowRight, hc_vt::Mods::ALT);
    assert_eq!(app.focused.as_deref(), Some("t1"), "no tab switch");
    assert_eq!(
        app.pane.input_backlog().0,
        before + 2,
        "both keys reached the program"
    );
}
