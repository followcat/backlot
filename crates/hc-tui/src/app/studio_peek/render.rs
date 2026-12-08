//! Studio peek painting: paint the observed VT once at terminal size into
//! a scratch surface, copy the selected window, then add cut markers, edge
//! counters and the bottom-border key footer.

use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::StudioPeekGeometry;
use crate::app::{App, Instant};
use crate::chrome::palette::Palette;
use crate::chrome::popup_frame::{PopupChrome, PopupGeometry, overlay_bg, paint_frame};
use crate::chrome::render::put_text;
use crate::chrome::text::{display_width, fit_hints};
use crate::chrome::wide::{blank_wide_edges, mark_row_wide_tail_slots};

/// Draw the studio peek frame and its terminal window.
pub(super) fn draw_studio_peek(
    app: &mut App,
    buf: &mut Buffer,
    now: Instant,
    geom: StudioPeekGeometry,
) {
    let palette = app.shell.palette.clone();
    let frame = PopupGeometry {
        outer: geom.outer,
        border: geom.border,
        inner: geom.inner,
    };
    paint_frame(
        buf,
        frame,
        palette.accent,
        PopupChrome::Deco,
        &palette,
        app.shell.popup_shadow,
    );
    let Some((title, prompt, advice, window)) = app.peek.as_ref().and_then(|peek| {
        peek.studio_title.as_ref().map(|title| {
            (
                title.clone(),
                peek.prompt.is_some(),
                peek.prompt_advice.clone(),
                peek.window,
            )
        })
    }) else {
        return;
    };
    let title = if prompt { format!("? {title}") } else { title };
    crate::chrome::popup_deco::draw_deco_title(
        buf,
        geom.border,
        &title,
        palette.accent,
        false,
        &palette,
    );

    let x_offset = geom.x_offset(window);
    let y_offset = geom.y_offset(window);
    if let Some(peek) = app.peek.as_mut() {
        let mut scratch = Buffer::empty(Rect::new(0, 0, geom.term_cols, geom.term_rows));
        let full = scratch.area;
        super::super::draw::draw_terminal(&mut peek.pane, full, &mut scratch, now, true);
        let right = x_offset
            .saturating_add(geom.inner.width)
            .min(geom.term_cols);
        let cut_rows: Vec<bool> = (0..geom.inner.height)
            .map(|row| {
                let sy = y_offset + row;
                right < geom.term_cols
                    && sy < scratch.area.height
                    && row_has_right_content(&scratch, sy, right)
            })
            .collect();
        blank_wide_edges(
            &mut scratch,
            Rect::new(x_offset, y_offset, geom.inner.width, geom.inner.height),
            true,
        );
        copy_window(
            buf,
            &scratch,
            geom.inner,
            x_offset,
            y_offset,
            geom.term_cols,
        );
        crate::chrome::overlay::fill_default_bg(buf, geom.inner, &palette);
        for row in 0..geom.inner.height {
            mark_row_wide_tail_slots(buf, geom.inner.y + row);
        }
        draw_cut_marks(buf, geom.inner, &cut_rows, &palette);
        if let Some(why) = advice.as_deref() {
            draw_advice(buf, geom.inner, why, &palette);
        }
    }
    // The peek surface is composed into the rebuilt ratatui frame: its
    // extended underline bits drop too, as in the reference peek.
    for cell in &mut buf.content {
        cell.modifier = Modifier::from_bits_truncate(cell.modifier.bits() & !0xf000);
    }

    let above = y_offset;
    let below = geom.max_y.saturating_sub(y_offset);
    draw_footer(buf, geom.border, prompt, counter_width(below), &palette);
    draw_counter(buf, geom.border, true, above, &palette);
    draw_counter(buf, geom.border, false, below, &palette);
}

/// The prompt advice's complete reason, wrapped over the observe-only
/// screen. It deliberately overlays terminal rows rather than trimming:
/// the person asked for the whole why before deciding.
fn draw_advice(buf: &mut Buffer, area: Rect, why: &str, palette: &Palette) {
    if area.width < 8 || area.height == 0 {
        return;
    }
    let width = usize::from(area.width.saturating_sub(2)).max(1);
    let mut row = area.y;
    let mut line = String::from("advice: ");
    for word in why.split_whitespace() {
        if display_width(&line) + display_width(word) + usize::from(!line.ends_with(' ')) > width {
            put_text(
                buf,
                area.x + 1,
                row,
                width as u16,
                &line,
                Style::default().fg(palette.text).bg(palette.surface0),
            );
            row += 1;
            if row >= area.bottom() {
                return;
            }
            line.clear();
        }
        if !line.is_empty() && line != "advice: " {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() && row < area.bottom() {
        put_text(
            buf,
            area.x + 1,
            row,
            width as u16,
            &line,
            Style::default().fg(palette.text).bg(palette.surface0),
        );
    }
}

fn copy_window(
    buf: &mut Buffer,
    scratch: &Buffer,
    surface: Rect,
    x_offset: u16,
    y_offset: u16,
    term_cols: u16,
) {
    if surface.is_empty() {
        return;
    }
    let copy_w = surface.width.min(term_cols.saturating_sub(x_offset));
    let copy_h = surface
        .height
        .min(scratch.area.height.saturating_sub(y_offset));
    for row in 0..copy_h {
        let src = (usize::from(y_offset + row) * usize::from(term_cols)) + usize::from(x_offset);
        let dst =
            (usize::from(surface.y + row) * usize::from(buf.area.width)) + usize::from(surface.x);
        let len = usize::from(copy_w);
        buf.content[dst..dst + len].clone_from_slice(&scratch.content[src..src + len]);
    }
}

fn nonblank(cell: &ratatui::buffer::Cell) -> bool {
    !cell.symbol().trim().is_empty()
}

/// Whether any visible glyph continues at or past the first hidden column
/// `right` on this source row. Wide heads straddling that column count even
/// though their tail cell itself has an empty symbol.
fn row_has_right_content(scratch: &Buffer, y: u16, right: u16) -> bool {
    if right >= scratch.area.width {
        return false;
    }
    for hx in 0..right {
        let width = scratch[(hx, y)].cell_width();
        if width > 1 && right < hx.saturating_add(width) && nonblank(&scratch[(hx, y)]) {
            return true;
        }
    }
    (right..scratch.area.width).any(|x| nonblank(&scratch[(x, y)]))
}

fn draw_cut_marks(buf: &mut Buffer, surface: Rect, rows: &[bool], palette: &Palette) {
    if surface.is_empty() {
        return;
    }
    let style = Style::default()
        .fg(palette.elevation().muted_overlay)
        .bg(overlay_bg(palette))
        .remove_modifier(Modifier::DIM);
    for (row, cut) in rows.iter().enumerate() {
        if *cut {
            put_text(
                buf,
                surface.right() - 1,
                surface.y + row as u16,
                1,
                "›",
                style,
            );
        }
    }
}

fn border_style(palette: &Palette) -> Style {
    Style::default()
        .fg(palette.accent)
        .bg(overlay_bg(palette))
        .remove_modifier(Modifier::DIM)
}

fn muted_border_style(palette: &Palette) -> Style {
    Style::default()
        .fg(palette.elevation().muted_overlay)
        .bg(overlay_bg(palette))
        .remove_modifier(Modifier::DIM)
}

/// Draw `▲ N` / `▼ N` into the right end of the corresponding border,
/// preserving the two bars before the Deco corner shown in the design.
/// Cells a `▲ N`/`▼ N` counter takes at the right of a border (`0` when
/// none is drawn), so the footer can leave them free.
fn counter_width(count: u16) -> usize {
    if count == 0 {
        return 0;
    }
    display_width(&format!("▲ {count}")) + 5
}

fn draw_counter(buf: &mut Buffer, border: Rect, top: bool, count: u16, palette: &Palette) {
    if count == 0 || border.width < 12 {
        return;
    }
    let mark = if top { "▲" } else { "▼" };
    let label = format!("{mark} {count}");
    let label_w = display_width(&label) as u16;
    let total = label_w + 5; // leading blank, separating blank, two bars, corner
    if total + 4 > border.width {
        return;
    }
    let y = if top { border.y } else { border.bottom() - 1 };
    let corner = if top { "╗" } else { "╝" };
    let x = border.right().saturating_sub(total);
    let tail = format!(" {label} ══{corner}");
    put_text(buf, x, y, total, &tail, border_style(palette));
    put_text(buf, x + 1, y, label_w, &label, muted_border_style(palette));
}

/// The bottom-border key footer. The width ladder drops the scroll words
/// first, then collapses to the one-letter prompt form (or the unbound
/// open/close form) rather than cutting a word.
fn draw_footer(buf: &mut Buffer, border: Rect, prompt: bool, reserve: usize, palette: &Palette) {
    if border.width < 8 {
        return;
    }
    // `╚══ ` + label + blank + at least one rule + `╝`, leaving room for a
    // `▼ N` counter drawn over the right end.
    let budget = usize::from(border.width.saturating_sub(7)).saturating_sub(reserve);
    let tiers: &[&str] = if prompt {
        &[
            "y allow · d deny · ↑↓ scroll · ↵ open as tab · esc close",
            "y allow · d deny · ↵ open as tab · esc close",
            "y · d · ↵ · esc",
        ]
    } else {
        &[
            "↑↓ scroll · ↵ open as tab · esc close",
            "↵ open as tab · esc close",
            "↵ · esc",
        ]
    };
    let label = fit_hints(tiers, budget);
    if label.is_empty() {
        return;
    }
    let y = border.bottom() - 1;
    let label_w = display_width(label) as u16;
    let text_x = border.x + 4;
    put_text(buf, border.x, y, 4, "╚══ ", border_style(palette));
    put_text(buf, text_x, y, label_w, label, muted_border_style(palette));
    let fill_x = text_x + label_w + 1;
    put_text(buf, text_x + label_w, y, 1, " ", border_style(palette));
    let fill_end = border.right() - 1;
    if fill_x < fill_end {
        put_text(
            buf,
            fill_x,
            y,
            fill_end - fill_x,
            &"═".repeat(usize::from(fill_end - fill_x)),
            border_style(palette),
        );
    }
    put_text(buf, border.right() - 1, y, 1, "╝", border_style(palette));
}
