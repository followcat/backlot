// Derived from herdr src/client/shell/text_editor.rs tests (Apache-2.0).
use super::*;
use hc_vt::{Action, Key, KeyInput, Mods};

fn press(editor: &mut TextEditor, key: Key, mods: Mods) {
    let event = crate::app::input::TerminalKey::new(KeyInput {
        key,
        mods,
        action: Action::Press,
    });
    assert!(editor.handle_key(&event).is_some());
    assert!(
        editor.cursor == editor.len()
            || editor
                .grapheme_indices(true)
                .any(|(i, _)| i == editor.cursor)
    );
}

#[test]
fn source_cursor_editing_word_kills_and_yank() {
    use Key::*;
    for (code, mods, text, cursor, killed) in [
        (ArrowLeft, Mods::NONE, "one two", 3, ""),
        (Char('b'), Mods::CTRL, "one two", 3, ""),
        (ArrowRight, Mods::NONE, "one two", 5, ""),
        (Home, Mods::NONE, "one two", 0, ""),
        (End, Mods::NONE, "one two", 7, ""),
        (Backspace, Mods::NONE, "onetwo", 3, ""),
        (Delete, Mods::NONE, "one wo", 4, ""),
        (Char('b'), Mods::ALT, "one two", 0, ""),
        (Char('f'), Mods::ALT, "one two", 7, ""),
        (Char('u'), Mods::CTRL, "two", 0, "one "),
        (Char('k'), Mods::CTRL, "one ", 4, "two"),
        (Char('w'), Mods::CTRL, "two", 0, "one "),
    ] {
        let mut editor = TextEditor::from("one two");
        editor.cursor = 4;
        press(&mut editor, code, mods);
        assert_eq!(
            (editor.as_str(), editor.cursor, editor.killed.as_str()),
            (text, cursor, killed)
        );
    }
    let mut editor = TextEditor::from("one two");
    press(&mut editor, Char('u'), Mods::CTRL);
    press(&mut editor, Char('y'), Mods::CTRL);
    assert_eq!(editor.as_str(), "one two");
}

#[test]
fn grapheme_edit_and_viewport_never_split_combining_or_wide_text() {
    let mut editor = TextEditor::default();
    editor.insert("e");
    editor.insert("\u{301}");
    press(&mut editor, Key::Backspace, Mods::NONE);
    assert!(editor.is_empty());
    editor.insert("one 👩‍💻 中");
    let (text, cursor) = editor.viewport(5);
    assert_eq!(text, " 中");
    assert_eq!(cursor, 3);
    press(&mut editor, Key::Backspace, Mods::NONE);
    press(&mut editor, Key::Backspace, Mods::NONE);
    press(&mut editor, Key::Backspace, Mods::NONE);
    assert_eq!(editor.as_str(), "one ");
}

#[test]
fn host_generated_text_is_authoritative_and_controls_are_normalized() {
    let mut editor = TextEditor::default();
    let mut event = crate::app::input::TerminalKey::new(KeyInput {
        key: Key::Char('/'),
        mods: Mods::SHIFT,
        action: Action::Press,
    });
    event.text_commit = Some("?\r\n中\tX\0".into());
    assert_eq!(editor.handle_key(&event), Some(true));
    assert_eq!(editor.as_str(), "? 中 X");
}

#[test]
fn single_line_editor_flattens_newlines_and_ignores_multiline_newline_keys() {
    let mut single = TextEditor::default();
    assert!(single.insert("one\ntwo\r\nthree"));
    assert_eq!(single.as_str(), "one two three");
    for (key, mods) in [
        (Key::Enter, Mods::NONE),
        (Key::Enter, Mods::ALT),
        (Key::Enter, Mods::SHIFT),
        (Key::Char('j'), Mods::CTRL),
    ] {
        let event = crate::app::input::TerminalKey::new(KeyInput {
            key,
            mods,
            action: Action::Press,
        });
        assert_eq!(single.handle_key(&event), None);
    }
    assert_eq!(single.as_str(), "one two three");
}

#[test]
fn multiline_inserts_newlines_on_alt_enter_shift_enter_and_ctrl_j_only() {
    let mut ed = TextEditor::new("", false).with_multiline(true);
    ed.insert("a");
    press(&mut ed, Key::Enter, Mods::ALT);
    ed.insert("b");
    press(&mut ed, Key::Enter, Mods::SHIFT);
    ed.insert("c");
    press(&mut ed, Key::Char('j'), Mods::CTRL);
    ed.insert("d");
    assert_eq!(ed.as_str(), "a\nb\nc\nd");

    let plain_enter = crate::app::input::TerminalKey::new(KeyInput {
        key: Key::Enter,
        mods: Mods::NONE,
        action: Action::Press,
    });
    assert_eq!(ed.handle_key(&plain_enter), None);

    ed.clear();
    assert!(ed.insert("first\r\nsecond\nthird"));
    assert_eq!(ed.as_str(), "first\nsecond\nthird");
}

#[test]
fn multiline_wrap_never_splits_cjk_and_caps_and_scrolls_vertically() {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    // 5 display cols: "中文" (4) fits, next "a" (5) fits, next "字" (2) wraps without splitting "字".
    let text = "中文a字文b";
    let rows = super::text_editor_wrap::wrap_lines(text, 5);
    assert_eq!(rows.len(), 2);
    assert_eq!(&text[rows[0].start..rows[0].end], "中文a");
    assert_eq!(&text[rows[1].start..rows[1].end], "字文b");

    assert_eq!(super::text_editor_wrap::input_max_rows(24), 5);
    assert_eq!(super::text_editor_wrap::input_max_rows(9), 3);
    assert_eq!(super::text_editor_wrap::input_max_rows(2), 1);

    let mut ed = TextEditor::default().with_multiline(true);
    ed.insert("one\ntwo\nthree\nfour\nfive\nsix\nseven");
    assert_eq!(ed.wrapped_row_count(20, 5), 5);
    let mut buf = Buffer::empty(Rect::new(0, 0, 20, 5));
    let cursor = super::text_editor_wrap::render_multiline(
        &mut buf,
        Rect::new(0, 0, 20, 5),
        &ed,
        Style::default(),
        true,
    )
    .expect("cursor");
    assert_eq!(ed.scroll_row(), 2);
    assert_eq!(cursor.y, 4);
    let row0: String = (0..5)
        .map(|x| buf[(x, 0)].symbol().chars().next().unwrap())
        .collect();
    assert_eq!(row0, "three");

    // Moving up back to the first row scrolls back to 0.
    while ed.move_vertical(-1, 20) {}
    let cursor_top = super::text_editor_wrap::render_multiline(
        &mut buf,
        Rect::new(0, 0, 20, 5),
        &ed,
        Style::default(),
        true,
    )
    .expect("cursor");
    assert_eq!(ed.scroll_row(), 0);
    assert_eq!(cursor_top.y, 0);
}

#[test]
fn multiline_home_end_and_vertical_movement_act_on_visual_rows() {
    let mut ed = TextEditor::new("alpha beta gamma delta", false).with_multiline(true);
    ed.set_render_width(11);
    let rows = super::text_editor_wrap::wrap_lines(ed.as_str(), 11);
    assert_eq!(rows.len(), 2);
    // Start on row 1, middle column ("gamma" -> offset 13).
    assert!(!ed.move_vertical(1, 11));
    press(&mut ed, Key::Home, Mods::NONE);
    assert_eq!(ed.cursor_pos(), rows[1].start);
    assert!(ed.move_vertical(-1, 11));
    assert!(!ed.move_vertical(-1, 11));
    press(&mut ed, Key::End, Mods::NONE);
    assert!(ed.cursor_pos() < rows[0].end);
    let (row_idx, _) = super::text_editor_wrap::visual_pos(ed.as_str(), ed.cursor_pos(), &rows);
    assert_eq!(row_idx, 0);
    assert!(ed.move_vertical(1, 11));
    let (row_idx2, _) = super::text_editor_wrap::visual_pos(ed.as_str(), ed.cursor_pos(), &rows);
    assert_eq!(row_idx2, 1);
}
