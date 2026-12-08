//! Studio role peek tests: Babylon Deco chrome, terminal-sized windowing,
//! bottom anchoring, cut markers, footer tiers, scrolling and CJK edges.

use super::r3_s4::{mouse, s4_app};
use super::*;
use crate::app::input::MouseEventKind;
use crate::hollywood::LayerMode;
use crate::panel::PanelMode;
use crate::studio::StudioKey;
use hc_vt::{Action, Key, Mods};
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::Rect;

fn press(key: Key) -> input::TerminalKey {
    term_key(key, Mods::NONE, Action::Press)
}

fn key(app: &mut App, key: Key) {
    app.on_input(input::UiEvent::Key(press(key)), 120);
}

fn size_t4(app: &mut App, cols: u16, rows: u16) {
    let seq = app.view.inventory.seq() + 1;
    let mut terms: Vec<_> = app.view.inventory.terminals().values().cloned().collect();
    let term = terms.iter_mut().find(|t| t.address == "t4").unwrap();
    term.cols = cols;
    term.rows = rows;
    app.view.inventory_mut().replace(seq, terms);
    app.reconcile_published_view();
}

fn positioned_vt(cols: u16, rows: u16, cells: &[(u16, u16, String)]) -> hc_vt::Vt {
    let mut vt = hc_vt::Vt::new(cols, rows, 0);
    for (row, col, text) in cells {
        vt.feed(format!("\x1b[{};{}H{}", row + 1, col + 1, text).as_bytes());
    }
    vt
}

fn peek_app(
    term_cols: u16,
    term_rows: u16,
    frame_cols: u16,
    frame_rows: u16,
    prompt: bool,
    cells: &[(u16, u16, String)],
) -> App {
    let mut app = s4_app();
    app.panel.mode = PanelMode::Closed;
    app.hollywood.mode = LayerMode::Hidden;
    app.shell.mobile_width_threshold = 0;
    app.area = (frame_cols + 25, frame_rows + 1);
    assert_eq!(app.frame_area(), Rect::new(25, 1, frame_cols, frame_rows));
    size_t4(&mut app, term_cols, term_rows);
    app.open_peek("t4".into());
    let peek = app.peek.as_mut().unwrap();
    peek.studio_title = Some("acme-shop · alice".into());
    peek.prompt = prompt.then(|| (StudioKey::local("acme-shop"), "actor-alice".into()));
    peek.pane
        .install_vt(positioned_vt(term_cols, term_rows, cells));
    app
}

fn row_string(buf: &Buffer, rect: Rect) -> String {
    (rect.x..rect.right())
        .map(|x| buf[(x, rect.y)].symbol())
        .collect()
}

fn deco_border(buf: &Buffer) -> Option<Rect> {
    let mut best = None;
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            if buf[(x, y)].symbol() != "╔" {
                continue;
            }
            let mut right = x + 1;
            while right < buf.area.width && buf[(right, y)].symbol() != "╗" {
                right += 1;
            }
            if right == buf.area.width {
                continue;
            }
            let mut bottom = y + 1;
            while bottom < buf.area.height && buf[(x, bottom)].symbol() != "╚" {
                bottom += 1;
            }
            if bottom == buf.area.height || buf[(right, bottom)].symbol() != "╝" {
                continue;
            }
            let rect = Rect::new(x, y, right - x + 1, bottom - y + 1);
            if best.is_none_or(|old: Rect| rect.width * rect.height > old.width * old.height) {
                best = Some(rect);
            }
        }
    }
    best
}

fn border_lines(buf: &Buffer, border: Rect) -> (String, String) {
    (
        row_string(buf, Rect::new(border.x, border.y, border.width, 1)),
        row_string(
            buf,
            Rect::new(border.x, border.bottom() - 1, border.width, 1),
        ),
    )
}

fn print_render(label: &str, backend: &ratatui::backend::TestBackend) {
    eprintln!(
        "=== {label} ===\n{}\n=== END {label} ===",
        screen_lines(backend).join("\n")
    );
}

fn wide_bottom_cells() -> Vec<(u16, u16, String)> {
    let long = format!("cut-row-{}", "x".repeat(171));
    vec![
        (0, 0, "ROW-ZERO-MUST-STAY-HIDDEN".into()),
        (47, 0, long),
        (48, 0, "Allow this command?  ❯ 1. Yes   2. No".into()),
        (49, 0, "bottom input frame".into()),
    ]
}

#[tokio::test]
async fn studio_peek_bottom_anchors_and_marks_cut_rows() {
    let mut app = peek_app(200, 50, 160, 40, true, &wide_bottom_cells());
    let drawn = draw_to(&mut app, 185, 41);
    print_render("studio peek bottom anchor", &drawn);
    let lines = screen_lines(&drawn);
    let text = lines.join("\n");
    assert!(
        text.contains("Allow this command?  ❯ 1. Yes   2. No"),
        "bottom prompt rows are visible: {text}"
    );
    assert!(
        !text.contains("ROW-ZERO-MUST-STAY-HIDDEN"),
        "the top-left crop is gone: {text}"
    );
    let border = deco_border(drawn.buffer()).expect("studio peek Deco frame");
    assert_eq!((border.width, border.height), (156, 36));
    let buf = drawn.buffer();
    let long_y = border.y + 1 + (47 - 16);
    let long_row = row_string(buf, Rect::new(border.x + 1, long_y, border.width - 2, 1));
    assert!(long_row.ends_with('›'), "cut row ends in ›: {long_row:?}");
}

#[tokio::test]
async fn studio_peek_small_terminal_gets_exact_uncropped_frame() {
    let cells = vec![
        (0, 0, "small row zero".to_string()),
        (14, 0, "small row tail".to_string()),
    ];
    let mut app = peek_app(60, 15, 160, 40, false, &cells);
    let drawn = draw_to(&mut app, 185, 41);
    print_render("studio peek small terminal", &drawn);
    let border = deco_border(drawn.buffer()).expect("studio peek Deco frame");
    assert_eq!((border.width, border.height), (62, 17));
    let buf = drawn.buffer();
    let mut interior = String::new();
    for y in border.y + 1..border.bottom() - 1 {
        interior.push_str(&row_string(
            buf,
            Rect::new(border.x + 1, y, border.width - 2, 1),
        ));
        interior.push('\n');
    }
    assert!(interior.contains("small row zero"), "{interior}");
    assert!(interior.contains("small row tail"), "{interior}");
    assert!(!interior.contains('›'), "no cut marker: {interior}");
    let (top, bottom) = border_lines(buf, border);
    assert!(!top.contains('▲'), "no rows above: {top}");
    assert!(!bottom.contains('▼'), "no rows below: {bottom}");
}

#[tokio::test]
async fn studio_peek_deco_frame_title_shadow_and_cjk_cut() {
    let cells = vec![(0, 0, "headerless row zero".to_string())];
    let mut app = peek_app(60, 15, 160, 40, true, &cells);
    let drawn = draw_to(&mut app, 185, 41);
    print_render("studio peek deco frame", &drawn);
    let buf = drawn.buffer();
    let border = deco_border(buf).expect("studio peek Deco frame");
    let mut frame_text = String::new();
    for y in border.y..border.bottom() {
        frame_text.push_str(&row_string(buf, Rect::new(border.x, y, border.width, 1)));
        frame_text.push('\n');
    }
    assert_eq!(
        frame_text.matches("acme-shop · alice").count(),
        1,
        "the title is not repeated in a header row: {frame_text}"
    );
    let (top, _) = border_lines(buf, border);
    assert!(
        top.contains("╔══╡ ? acme-shop · alice ╞"),
        "Deco plaque with prompt prefix: {top}"
    );
    let first = row_string(
        buf,
        Rect::new(border.x + 1, border.y + 1, border.width - 2, 1),
    );
    assert!(
        first.starts_with("headerless row zero"),
        "the old bold header row is gone: {first:?}"
    );
    let palette = app.shell.palette.clone();
    let elev = palette.elevation();
    assert_eq!(buf[(border.x, border.y + 1)].symbol(), "║");
    assert_eq!(buf[(border.x, border.y + 1)].fg, elev.gilt);
    let shadow = &buf[(border.right() + 1, border.y + 2)];
    assert_eq!(shadow.bg, elev.shadow.unwrap(), "drop shadow retained");

    size_t4(&mut app, 200, 50);
    let cjk = positioned_vt(200, 50, &[(49, 153, "漢".to_string())]);
    app.peek.as_mut().unwrap().pane.install_vt(cjk);
    let wide = draw_to(&mut app, 185, 41);
    let buf = wide.buffer();
    let border = deco_border(buf).expect("wide studio peek Deco frame");
    let last_x = border.right() - 2;
    let last_y = border.bottom() - 2;
    assert_eq!(buf[(last_x, last_y)].cell_width(), 1);
    assert_ne!(buf[(last_x, last_y)].symbol(), "漢");
    assert_eq!(buf[(border.right() - 1, last_y)].symbol(), "║");
}

/// Prompt advice in peek is not the row's first-sentence truncation:
/// the whole reason, including later sentences, paints on the peek.
#[tokio::test]
async fn studio_peek_shows_the_complete_prompt_advice_why() {
    let cells = Vec::new();
    let mut app = peek_app(120, 30, 160, 40, true, &cells);
    app.peek.as_mut().unwrap().prompt_advice = Some(
        "Ⓓ advises allow — It only writes inside the task worktree. The second sentence remains visible."
            .into(),
    );
    let drawn = draw_to(&mut app, 185, 41);
    let buf = drawn.buffer();
    let text = (0..buf.area.height)
        .map(|y| row_string(buf, Rect::new(0, y, buf.area.width, 1)))
        .collect::<Vec<_>>()
        .join(
            "
",
        );
    assert!(
        text.contains("Ⓓ advises allow — It only writes inside the task worktree."),
        "{text}"
    );
    assert!(
        text.contains("The second sentence remains visible."),
        "{text}"
    );
}

fn bottom_footer(app: &mut App, cols: u16, rows: u16) -> String {
    let drawn = draw_to(app, cols, rows);
    let border = deco_border(drawn.buffer()).expect("studio peek Deco frame");
    border_lines(drawn.buffer(), border).1
}

#[tokio::test]
async fn studio_peek_footer_variants_and_narrow_tiers() {
    let cells = Vec::new();
    let mut prompt_wide = peek_app(61, 15, 160, 40, true, &cells);
    let footer = bottom_footer(&mut prompt_wide, 185, 41);
    print_render(
        "studio peek prompt footer",
        &draw_to(&mut prompt_wide, 185, 41),
    );
    assert!(
        footer.contains("y allow · d deny · ↑↓ scroll · ↵ open as tab · esc close"),
        "prompt footer: {footer}"
    );

    let mut plain_wide = peek_app(61, 15, 160, 40, false, &cells);
    let footer = bottom_footer(&mut plain_wide, 185, 41);
    print_render(
        "studio peek unbound footer",
        &draw_to(&mut plain_wide, 185, 41),
    );
    assert!(
        footer.contains("↑↓ scroll · ↵ open as tab · esc close"),
        "unbound footer: {footer}"
    );
    assert!(!footer.contains("y allow"), "{footer}");

    let mut middle = peek_app(200, 50, 58, 30, true, &cells);
    let footer = bottom_footer(&mut middle, 83, 31);
    assert!(
        footer.contains("y allow · d deny · ↵ open as tab · esc close"),
        "scroll hint drops first: {footer}"
    );
    assert!(!footer.contains("↑↓ scroll"), "{footer}");

    let mut narrow_prompt = peek_app(200, 50, 32, 24, true, &cells);
    let footer = bottom_footer(&mut narrow_prompt, 57, 25);
    assert!(
        footer.contains("y · d · ↵ · esc"),
        "short prompt footer: {footer}"
    );
    let mut narrow_unbound = peek_app(200, 50, 32, 24, false, &cells);
    let footer = bottom_footer(&mut narrow_unbound, 57, 25);
    assert!(footer.contains("↵ · esc"), "short unbound footer: {footer}");
    assert!(!footer.contains('y'), "{footer}");
}

fn numbered_cells() -> Vec<(u16, u16, String)> {
    let mut cells: Vec<_> = (0..50)
        .map(|row| (row, 0, format!("row {row:02}")))
        .collect();
    cells.push((0, 0, "L".into()));
    cells.push((0, 39, "M".into()));
    cells
}

#[tokio::test]
async fn studio_peek_scrolls_clamps_and_stays_bottom_when_anchored() {
    let mut app = peek_app(200, 50, 160, 40, false, &numbered_cells());
    let drawn = draw_to(&mut app, 185, 41);
    assert!(screen_lines(&drawn).join("\n").contains("row 49"));

    key(&mut app, Key::ArrowUp);
    let drawn = draw_to(&mut app, 185, 41);
    let border = deco_border(drawn.buffer()).unwrap();
    let (top, bottom) = border_lines(drawn.buffer(), border);
    assert!(top.contains("▲ 15"), "one row up: {top}");
    assert!(bottom.contains("▼ 1"), "one row below: {bottom}");
    let text = screen_lines(&drawn).join("\n");
    assert!(text.contains("row 48"), "{text}");
    assert!(!text.contains("row 49"), "{text}");

    key(&mut app, Key::End);
    let drawn = draw_to(&mut app, 185, 41);
    let border = deco_border(drawn.buffer()).unwrap();
    app.on_mouse(mouse(MouseEventKind::ScrollUp, border.x + 2, border.y + 2));
    let drawn = draw_to(&mut app, 185, 41);
    assert!(
        !screen_lines(&drawn).join("\n").contains("row 49"),
        "wheel up scrolls the studio peek"
    );
    app.on_mouse(mouse(
        MouseEventKind::ScrollDown,
        border.x + 2,
        border.y + 2,
    ));
    let drawn = draw_to(&mut app, 185, 41);
    assert!(
        screen_lines(&drawn).join("\n").contains("row 49"),
        "wheel down returns toward the bottom"
    );

    key(&mut app, Key::PageUp);
    let drawn = draw_to(&mut app, 185, 41);
    let border = deco_border(drawn.buffer()).unwrap();
    let (top, bottom) = border_lines(drawn.buffer(), border);
    assert!(!top.contains('▲'), "top clamps at row zero: {top}");
    assert!(bottom.contains("▼ 16"), "all rows below: {bottom}");
    let first = row_string(
        drawn.buffer(),
        Rect::new(border.x + 1, border.y + 1, border.width - 2, 1),
    );
    assert!(first.starts_with('L'), "horizontal home column: {first:?}");

    key(&mut app, Key::ArrowRight);
    let drawn = draw_to(&mut app, 185, 41);
    let first = row_string(
        drawn.buffer(),
        Rect::new(border.x + 1, border.y + 1, border.width - 2, 1),
    );
    assert!(
        first.starts_with(" M"),
        "right scroll is a quarter window: {first:?}"
    );
    key(&mut app, Key::ArrowLeft);
    key(&mut app, Key::End);
    app.peek
        .as_mut()
        .unwrap()
        .pane
        .vt()
        .unwrap()
        .feed(b"\x1b[50;1HLIVE-UPDATE");
    let drawn = draw_to(&mut app, 185, 41);
    assert!(
        screen_lines(&drawn).join("\n").contains("LIVE-UPDATE"),
        "bottom anchoring follows fresh output"
    );
}

#[tokio::test]
async fn studio_peek_held_arrow_repeats_and_footer_leaves_the_counter_room() {
    let mut app = peek_app(50, 50, 60, 30, true, &numbered_cells());
    let _ = draw_to(&mut app, 85, 31);
    key(&mut app, Key::ArrowUp);
    for _ in 0..2 {
        app.on_input(
            input::UiEvent::Key(term_key(Key::ArrowUp, Mods::NONE, Action::Repeat)),
            120,
        );
    }
    let drawn = draw_to(&mut app, 85, 31);
    let border = deco_border(drawn.buffer()).unwrap();
    let (_, bottom) = border_lines(drawn.buffer(), border);
    assert!(bottom.contains("▼ 3"), "a held ↑ keeps scrolling: {bottom}");
    assert!(
        bottom.contains("y · d · ↵ · esc") || bottom.contains("esc close"),
        "the footer stays whole beside the counter: {bottom}"
    );
}
