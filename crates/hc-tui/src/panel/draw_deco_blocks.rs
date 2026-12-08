//! Four-weight studio block borders and finished top-border tails for Babylon Lot (S4 §2–§3).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::data::StudioRef;
use super::{Panel, Target};
use crate::chrome::palette::Palette;
use crate::chrome::render::put_text;
use crate::chrome::text::display_width;
use crate::studio::StudioKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockWeight {
    Resting,
    /// The current (`▸`) studio while the cursor is not on it: a heavy
    /// lit frame over a warm wash, so the studio the person works in
    /// stands out from every other block at a glance.
    Spotlight,
    Selected,
    Entered,
}

impl BlockWeight {
    /// The cursor's weight alone: `Selected` or `Entered` while the Lot
    /// holds the keys, `Resting` otherwise.
    pub(super) fn of(panel: &Panel, lot_focused: bool, studio: &StudioKey) -> Self {
        if !lot_focused {
            return Self::Resting;
        }
        if panel.entered_studio.as_ref() == Some(studio) {
            return Self::Entered;
        }
        if !panel.plain_chrome
            && panel.entered_studio.is_none()
            && matches!(&panel.selected, Some(Target::Studio(k)) if k == studio)
        {
            return Self::Selected;
        }
        Self::Resting
    }

    /// [`Self::of`], with the current studio's resting block lit as the
    /// [`Self::Spotlight`].
    pub(super) fn lit(
        panel: &Panel,
        lot_focused: bool,
        selected_studio: Option<&StudioKey>,
        mark: Option<&StudioKey>,
        studio: &StudioKey,
    ) -> Self {
        let weight = Self::of(panel, lot_focused, studio);
        let spotlight = weight == Self::Resting
            && !panel.plain_chrome
            && mark == Some(studio)
            && !(lot_focused && selected_studio == Some(studio));
        if spotlight { Self::Spotlight } else { weight }
    }

    pub(super) fn top_corners(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Resting => ("╭", "─", "╮"),
            Self::Selected => ("╔", "═", "╗"),
            Self::Spotlight | Self::Entered => ("┏", "━", "┓"),
        }
    }

    pub(super) fn bottom_corners(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Resting => ("╰", "─", "╯"),
            Self::Selected => ("╚", "═", "╝"),
            Self::Spotlight | Self::Entered => ("┗", "━", "┛"),
        }
    }

    pub(super) fn divider_ends(self) -> (&'static str, &'static str) {
        match self {
            Self::Resting => ("├", "┤"),
            Self::Selected => ("╟", "╢"),
            Self::Spotlight | Self::Entered => ("┣", "┫"),
        }
    }

    pub(super) fn side_sym(self) -> &'static str {
        match self {
            Self::Resting => "│",
            Self::Selected => "║",
            Self::Spotlight | Self::Entered => "┃",
        }
    }
}

/// A block's border style: `accent` under the cursor, the bold lit
/// frame for the spotlight, and the quiet `border_muted` for every
/// other block, so the bright frames are only ever the ones that matter.
pub(super) fn frame_style(focused_selected: bool, weight: BlockWeight, palette: &Palette) -> Style {
    if focused_selected {
        Style::default().fg(palette.accent)
    } else if weight == BlockWeight::Spotlight {
        spotlight_frame(palette)
    } else {
        Style::default().fg(palette.elevation().border_muted)
    }
}

/// The spotlight's frame: bold `accent`, or bold `bulb_warm` (`Yellow`)
/// on 16-color terminals, where `accent` is the cursor's blue.
pub(super) fn spotlight_frame(palette: &Palette) -> Style {
    let elev = palette.elevation();
    let fg = if elev.is_terminal_16 {
        elev.bulb_warm
    } else {
        palette.accent
    };
    Style::default().fg(fg).add_modifier(Modifier::BOLD)
}

/// The background a block's rows sit on: the spotlight's warm wash, or
/// the plain `surface` (also the spotlight's on 16-color terminals).
pub(super) fn block_bg(weight: BlockWeight, experimental: bool, palette: &Palette) -> Color {
    let elev = palette.elevation();
    let wash = if experimental {
        crate::chrome::elevation::experimental_wash(palette, weight == BlockWeight::Spotlight)
    } else if weight == BlockWeight::Spotlight {
        crate::chrome::elevation::spotlight_wash(palette)
    } else {
        None
    };
    wash.unwrap_or(elev.surface)
}

/// Draw a horizontal border rule across `[start_x, end_x)` on row `y`.
pub(super) fn draw_rule_segment(
    buf: &mut Buffer,
    start_x: u16,
    end_x: u16,
    y: u16,
    fill_glyph: &str,
    frame: Style,
) {
    if end_x <= start_x {
        return;
    }
    put_text(
        buf,
        start_x,
        y,
        end_x - start_x,
        &fill_glyph.repeat((end_x - start_x) as usize),
        frame,
    );
}

pub(super) fn draw_block_bottom(buf: &mut Buffer, rect: Rect, weight: BlockWeight, frame: Style) {
    if rect.width == 0 {
        return;
    }
    let (left, fill, right) = weight.bottom_corners();
    put_text(buf, rect.x, rect.y, 1, left, frame);
    if rect.width > 2 {
        draw_rule_segment(
            buf,
            rect.x + 1,
            rect.x + rect.width - 1,
            rect.y,
            fill,
            frame,
        );
    }
    if rect.width > 1 {
        put_text(buf, rect.x + rect.width - 1, rect.y, 1, right, frame);
    }
}

pub(super) fn draw_divider(
    buf: &mut Buffer,
    rect: Rect,
    weight: BlockWeight,
    frame: Style,
    rule_style: Option<Style>,
) {
    if rect.width < 2 {
        return;
    }
    let (left, right) = weight.divider_ends();
    put_text(buf, rect.x, rect.y, 1, left, frame);
    if rect.width > 2 {
        put_text(
            buf,
            rect.x + 1,
            rect.y,
            rect.width - 2,
            &"─".repeat((rect.width - 2) as usize),
            rule_style.unwrap_or(frame),
        );
    }
    put_text(buf, rect.x + rect.width - 1, rect.y, 1, right, frame);
}

/// Re-draw a promoted block's side edges over an interior row: the
/// cursor's `accent` `║`/`┃`, or the spotlight's lit `┃` on its wash.
pub(super) fn stamp_block_sides(
    buf: &mut Buffer,
    rect: Rect,
    weight: BlockWeight,
    experimental: bool,
    palette: &Palette,
) {
    if weight == BlockWeight::Resting || rect.width == 0 {
        return;
    }
    let edge = if weight == BlockWeight::Spotlight {
        spotlight_frame(palette)
    } else {
        Style::default().fg(palette.accent)
    };
    let style = edge.bg(block_bg(weight, experimental, palette));
    let sym = weight.side_sym();
    for dy in 0..rect.height {
        let y = rect.y + dy;
        put_text(buf, rect.x, y, 1, sym, style);
        if rect.width > 1 {
            put_text(buf, rect.x + rect.width - 1, y, 1, sym, style);
        }
    }
}

/// Finished studio top border tail (`✦ THE END·12/12` → `✦ END` → `✓ done`),
/// or `None` when not finished or in plain/herdr mode.
pub(super) fn finished_top_tail(
    studio: StudioRef<'_>,
    rect_width: u16,
    avail: u16,
    label_full_w: u16,
    plain_chrome: bool,
) -> Option<(String, bool)> {
    if plain_chrome || studio.studio.state != "finished" || studio.studio.ready_to_finish {
        return None;
    }
    let full = format!(
        "✦ THE END·{}/{}",
        studio.studio.tasks_done, studio.studio.tasks_total
    );
    let full_w = display_width(&full) as u16;
    if rect_width >= 32 && label_full_w.min(10) + full_w <= avail {
        return Some((full, true));
    }
    if rect_width >= 24 && display_width("✦ END") as u16 + 4 <= avail {
        return Some(("✦ END".to_string(), true));
    }
    if display_width("✓ done") as u16 + 4 <= avail {
        return Some(("✓ done".to_string(), false));
    }
    Some(("✓".to_string(), false))
}

pub(super) fn paint_finished_tail(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    tail: &str,
    deco_colors: bool,
    fallback_fg: Color,
    palette: &Palette,
) {
    if !deco_colors {
        put_text(
            buf,
            x,
            y,
            display_width(tail) as u16,
            tail,
            Style::default().fg(fallback_fg),
        );
        return;
    }
    let elev = palette.elevation();
    let mut gilt = Style::default().fg(elev.gilt);
    if elev.is_terminal_16 {
        gilt = gilt.add_modifier(Modifier::DIM);
    }
    if let Some(rest) = tail.strip_prefix("✦") {
        put_text(buf, x, y, 1, "✦", Style::default().fg(palette.accent));
        let rw = display_width(rest) as u16;
        if rw > 0 {
            put_text(buf, x + 1, y, rw, rest, gilt);
        }
    } else {
        put_text(buf, x, y, display_width(tail) as u16, tail, gilt);
    }
}

pub(super) fn entered_width(entered: bool, plain_chrome: bool) -> u16 {
    match (entered, plain_chrome) {
        (false, _) => 0,
        (true, true) => 15,
        (true, false) => 11,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_entered_tag(
    buf: &mut Buffer,
    fill_start: u16,
    y: u16,
    id_end: u16,
    fill_glyph: &str,
    plain_chrome: bool,
    frame: Style,
    palette: &Palette,
) -> u16 {
    let tag_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    if !plain_chrome && fill_start + 11 <= id_end {
        put_text(buf, fill_start, y, 1, fill_glyph, frame);
        put_text(buf, fill_start + 1, y, 9, " entered ", tag_style);
        fill_start + 10
    } else if !plain_chrome && fill_start + 9 <= id_end {
        put_text(buf, fill_start, y, 9, " entered ", tag_style);
        fill_start + 9
    } else if plain_chrome && fill_start + 15 <= id_end {
        put_text(buf, fill_start, y, 14, "entered studio", tag_style);
        fill_start + 15
    } else {
        fill_start
    }
}
