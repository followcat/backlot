//! Soft-wrapping, visual-row cursor mapping, and vertical-scroll rendering for `TextEditor`.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::help::CursorState;
use super::text_editor::TextEditor;

/// Standard vertical cap for multiline compose inputs (rows).
pub(crate) const INPUT_MAX_ROWS: u16 = 5;

/// Cap for a compose input inside `avail_height` rows: at most `INPUT_MAX_ROWS`
/// or roughly one third of available height on short terminals, never below 1.
pub(crate) fn input_max_rows(avail_height: u16) -> u16 {
    (avail_height / 3).clamp(1, INPUT_MAX_ROWS)
}

/// Byte span `[start..end)` of one visual row inside `TextEditor::text` (excludes `'\n'`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WrapRow {
    pub start: usize,
    pub end: usize,
}

/// Wrap `text` into visual rows fitting `width` display cells without splitting
/// grapheme clusters or double-width CJK characters.
pub(crate) fn wrap_lines(text: &str, width: usize) -> Vec<WrapRow> {
    let max_w = width.max(1);
    let mut out = Vec::new();
    let mut seg_start = 0usize;

    loop {
        let rel_nl = text[seg_start..].find('\n');
        let seg_end = match rel_nl {
            Some(rel) => seg_start + rel,
            None => text.len(),
        };
        wrap_segment(text, seg_start, seg_end, max_w, &mut out);
        match rel_nl {
            Some(_) => seg_start = seg_end + 1,
            None => break,
        }
    }
    out
}

fn wrap_segment(
    text: &str,
    seg_start: usize,
    seg_end: usize,
    max_w: usize,
    out: &mut Vec<WrapRow>,
) {
    let segment = &text[seg_start..seg_end];
    if segment.is_empty() {
        out.push(WrapRow {
            start: seg_start,
            end: seg_start,
        });
        return;
    }

    let mut row_start = 0usize;
    while row_start < segment.len() {
        let mut row_w = 0usize;
        let mut last_ws_end: Option<usize> = None;
        let mut break_at: Option<usize> = None;

        for (rel_idx, g) in segment[row_start..].grapheme_indices(true) {
            let gw = g.width();
            let is_ws = g.chars().all(char::is_whitespace);
            if row_w > 0 && row_w + gw > max_w {
                break_at = Some(match last_ws_end {
                    Some(ws) if !is_ws && ws > 0 => ws,
                    _ => rel_idx,
                });
                break;
            }
            row_w += gw;
            if is_ws {
                last_ws_end = Some(rel_idx + g.len());
            }
        }

        let take = break_at.unwrap_or(segment.len() - row_start);
        out.push(WrapRow {
            start: seg_start + row_start,
            end: seg_start + row_start + take,
        });
        row_start += take;
    }
}

fn is_soft_wrapped(rows: &[WrapRow], row_idx: usize) -> bool {
    row_idx + 1 < rows.len() && rows[row_idx + 1].start == rows[row_idx].end
}

/// Resolve `(row_index, col_cells)` for `cursor` across `rows`.
pub(crate) fn visual_pos(text: &str, cursor: usize, rows: &[WrapRow]) -> (usize, u16) {
    let cursor = cursor.min(text.len());
    for (idx, row) in rows.iter().enumerate() {
        let soft = is_soft_wrapped(rows, idx);
        let in_row = if soft {
            cursor >= row.start && cursor < row.end
        } else {
            cursor >= row.start && cursor <= row.end
        };
        if in_row {
            let col = text[row.start..cursor].width() as u16;
            return (idx, col);
        }
    }
    let last = rows.len().saturating_sub(1);
    let col = rows
        .get(last)
        .map(|r| text[r.start..cursor.min(r.end)].width() as u16)
        .unwrap_or(0);
    (last, col)
}

/// Start byte offset of visual row `row_idx`.
pub(crate) fn row_home_offset(rows: &[WrapRow], row_idx: usize) -> usize {
    rows.get(row_idx).map_or(0, |r| r.start)
}

/// Rightmost cursor byte offset that keeps the cursor visually on `row_idx`.
pub(crate) fn row_end_offset(text: &str, rows: &[WrapRow], row_idx: usize) -> usize {
    let Some(row) = rows.get(row_idx) else {
        return text.len();
    };
    if is_soft_wrapped(rows, row_idx) {
        text[row.start..row.end]
            .grapheme_indices(true)
            .next_back()
            .filter(|(rel, _)| *rel > 0)
            .map_or(row.start, |(rel, _)| row.start + rel)
    } else {
        row.end
    }
}

/// Closest grapheme boundary on `target_row` at display column `goal_col`.
pub(crate) fn offset_at_col(
    text: &str,
    rows: &[WrapRow],
    target_row: usize,
    goal_col: usize,
) -> usize {
    let Some(row) = rows.get(target_row) else {
        return text.len();
    };
    let max_pos = row_end_offset(text, rows, target_row);
    let mut col = 0usize;
    let mut best = row.start;
    for (rel, g) in text[row.start..row.end].grapheme_indices(true) {
        let abs = row.start + rel;
        if abs >= max_pos {
            break;
        }
        let next_col = col + g.width();
        if next_col > goal_col {
            break;
        }
        col = next_col;
        best = (abs + g.len()).min(max_pos);
    }
    best
}

/// Draw `editor` wrapped inside `area`, updating vertical scroll to keep the
/// cursor in view and returning the terminal cursor state when `show_cursor`.
pub(crate) fn render_multiline(
    buffer: &mut Buffer,
    area: Rect,
    editor: &TextEditor,
    style: Style,
    show_cursor: bool,
) -> Option<CursorState> {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return None;
    }
    editor.set_render_width(area.width);
    let rows = wrap_lines(editor.as_str(), usize::from(area.width));
    let (cur_row, cur_col) = visual_pos(editor.as_str(), editor.cursor_pos(), &rows);

    let max_scroll = rows.len().saturating_sub(usize::from(area.height)) as u16;
    let mut top = editor.scroll_row().min(max_scroll);
    let cur_u16 = cur_row as u16;
    if cur_u16 < top {
        top = cur_u16;
    } else if cur_u16 >= top + area.height {
        top = cur_u16 + 1 - area.height;
    }
    editor.set_scroll_row(top);

    for dy in 0..area.height {
        let y = area.y + dy;
        for x in area.x..area.right() {
            buffer[(x, y)].set_symbol(" ").set_style(style);
        }
        if let Some(row) = rows.get(usize::from(top) + usize::from(dy)) {
            let slice = &editor.as_str()[row.start..row.end];
            buffer.set_stringn(area.x, y, slice, usize::from(area.width), style);
        }
    }

    show_cursor.then(|| CursorState {
        x: area.x + cur_col.min(area.width.saturating_sub(1)),
        y: area.y + (cur_u16 - top),
        visible: true,
    })
}
