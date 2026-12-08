//! The band's frames: one film frame per studio and the trailing
//! new-studio frame. Pure drawing — it reads the document through
//! `Frame` and writes cells plus the hit rects the mouse needs.
//!
//! Widths follow the design: four frames across when they fit,
//! `(width - 4 - 3·gap) / 4` clamped to 24..36; two per row on a
//! narrow screen, one under 40 columns. Frames that do not fit scroll
//! sideways, and a `‹` or `›` at the band edge says so.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::chips_scroll::{strip_normalize_scroll, strip_reveal_scroll};
use super::frames_draw::draw_studio;
use super::new_frame::draw_new;
use super::rows::{self, Frame};
use super::sheet::Status;
use super::{ComposeTarget, Hollywood, LayerOpts, MARGIN, Target, plan};
use crate::chrome::palette::Palette;
use crate::chrome::render::put_text;
use crate::panel::data::{MachineSummary, spans_machines, studio_label};

/// Full studio frame height, borders included.
pub(crate) const FRAME_H: u16 = 7;
/// Medium studio frame height (drops role badge and next step).
pub(crate) const FRAME_H_MID: u16 = 5;
/// Minimal studio frame height (border + state/round/tasks + border).
pub(crate) const FRAME_H_MIN: u16 = 3;
/// The air between two frames.
pub(crate) const GAP: u16 = 2;
/// Frame width bounds.
const FRAME_W_MIN: u16 = 24;
const FRAME_W_MAX: u16 = 36;

/// Where the frames are drawn from.
#[derive(Clone, Copy)]
pub(crate) struct FramesView<'a> {
    pub selected: Option<&'a Target>,
    /// Studio currently focused in the main pane (draws `▸` when not selected).
    pub active_studio: Option<&'a crate::studio::StudioKey>,
    /// Index of the first frame drawn.
    pub scroll: usize,
    /// Height per frame (`FRAME_H`, `FRAME_H_MID`, or `FRAME_H_MIN`).
    pub frame_h: u16,
    pub mobile: bool,
    /// This core's name — the local studios' machine label.
    pub local: Option<&'a str>,
    /// Studios span machines: the titles carry `· <machine>`.
    pub multi: bool,
    /// Each frame's own machine line and stage — `machine` keyed.
    pub status: &'a Status<'a>,
    /// Machines (`None` = local) carrying `server-pointer.json`.
    pub server_managed: &'a std::collections::BTreeSet<Option<String>>,
    /// Suppress selection border/background while a modal covers it.
    pub suppress_highlights: bool,
    /// Compose's current target, marked while compose has focus.
    pub compose_target: &'a ComposeTarget,
    pub compose_focused: bool,
    /// Plain / `source = "herdr"` chrome: keep the legacy studio wells.
    pub plain: bool,
}

/// What the frames drew.
#[derive(Default)]
pub(crate) struct FramesRender {
    /// Each drawn frame's rect and identity.
    pub hits: Vec<(Rect, Target)>,
    /// Left/right scroll caret (`‹`/`›`) hit rects.
    pub scroll_left: Rect,
    pub scroll_right: Rect,
    /// Frames sit before the window.
    pub more_left: bool,
    /// Frames sit after it.
    pub more_right: bool,
    /// Screen rows the frames took.
    pub height: u16,
    /// The number of frames drawn.
    pub drawn: usize,
}

/// How many frames fit a row, and how wide each is.
pub(crate) fn layout(width: u16, mobile: bool) -> (usize, u16) {
    let avail = width.saturating_sub(MARGIN * 2).max(1);
    let mut per_row = if mobile {
        if width < 40 { 1 } else { 2 }
    } else {
        4
    };
    while per_row > 1 {
        let gaps = GAP * (per_row as u16 - 1);
        let fw = avail.saturating_sub(gaps) / per_row as u16;
        if fw >= FRAME_W_MIN {
            return (per_row, fw.min(FRAME_W_MAX));
        }
        per_row -= 1;
    }
    (1, avail.min(FRAME_W_MAX))
}

/// Width of the pinned general-Hollywood frame. It is deliberately
/// narrower than a studio frame while still naming `✦ hollywood`.
fn hollywood_frame_width(fw: u16) -> u16 {
    fw.min(18)
}

/// Frame width and count for the scrollable studio/new frames beside
/// the pinned general frame. On narrow screens the studio frame narrows
/// to its minimum instead of disappearing outright.
fn scroll_geometry(width: u16, mobile: bool) -> (u16, usize) {
    let (_, base_fw) = layout(width, mobile);
    if base_fw == 0 || width <= MARGIN * 2 {
        return (0, 0);
    }
    let x0 = MARGIN;
    let hw = hollywood_frame_width(base_fw);
    let scroll_x = x0 + hw + GAP;
    let end = width.saturating_sub(MARGIN);
    let avail = end.saturating_sub(scroll_x);
    if avail < FRAME_W_MIN {
        return (base_fw, 0);
    }
    let fw = base_fw.min(avail);
    (fw, ((avail + GAP) / (fw + GAP)) as usize)
}

/// Studio/new frames visible beside the pinned general frame.
fn scroll_capacity(width: u16, mobile: bool) -> usize {
    scroll_geometry(width, mobile).1
}

/// Draw the pinned general frame first, then the studio/new frames that
/// fit beside it. The general frame never scrolls away: it is the compose
/// target the person needs to see even while studio frames move sideways.
pub(crate) fn render(
    buf: &mut Buffer,
    area: Rect,
    frames: &[Frame<'_>],
    view: FramesView<'_>,
    palette: &Palette,
) -> FramesRender {
    let frame_h = view.frame_h.max(FRAME_H_MIN);
    let (fw, capacity) = scroll_geometry(area.width, view.mobile);
    let mut out = FramesRender::default();
    if area.height < frame_h || fw == 0 {
        return out;
    }
    out.height = frame_h;

    let end_x = area.x + area.width.saturating_sub(MARGIN);
    let x0 = area.x + MARGIN;
    let hw_pos = frames.iter().position(|f| matches!(f, Frame::Hollywood));
    let hw_w = hw_pos
        .map(|_| hollywood_frame_width(fw))
        .filter(|w| x0 + *w <= end_x)
        .unwrap_or(0);
    if let Some(pos) = hw_pos.filter(|_| hw_w > 0) {
        let rect = Rect::new(x0, area.y, hw_w, frame_h);
        let frame = &frames[pos];
        let selected = !view.suppress_highlights && view.selected == Some(&frame.target());
        draw_hollywood_frame(
            buf,
            rect,
            selected,
            view.compose_focused && matches!(view.compose_target, ComposeTarget::Hollywood),
            palette,
        );
        out.hits.push((rect, frame.target()));
        out.drawn += 1;
    }

    let scroll_x = if hw_w > 0 { x0 + hw_w + GAP } else { x0 };
    let scrollables: Vec<&Frame<'_>> = frames
        .iter()
        .filter(|f| !matches!(f, Frame::Hollywood))
        .collect();
    if capacity == 0 || scrollables.is_empty() {
        paint_frame_rails(buf, area, out.height, view.suppress_highlights, palette);
        return out;
    }

    let max_start = scrollables.len().saturating_sub(capacity);
    let mut start = view
        .scroll
        .saturating_sub(usize::from(hw_w > 0))
        .min(max_start);
    start = start.min(max_start);

    let mut drawn_scrollables = 0usize;
    for col in 0..capacity {
        let Some(frame) = scrollables.get(start + col) else {
            break;
        };
        let x = scroll_x + (col as u16) * (fw + GAP);
        if x + fw > end_x {
            break;
        }
        let rect = Rect::new(x, area.y, fw, frame_h);
        let selected = !view.suppress_highlights && view.selected == Some(&frame.target());
        match frame {
            Frame::Hollywood => unreachable!("the general frame is pinned"),
            Frame::Studio(studio) => {
                let label = studio_label(&studio.studio.id, studio.machine, view.local, view.multi);
                let is_active = view.active_studio == Some(&studio.key());
                let server_managed = match studio.machine {
                    None => view.server_managed.contains(&None),
                    Some(m) => view
                        .server_managed
                        .iter()
                        .any(|entry| entry.as_deref() == Some(m)),
                };
                draw_studio(
                    buf,
                    rect,
                    *studio,
                    &label,
                    selected,
                    is_active,
                    view.status,
                    server_managed,
                    view.compose_focused
                        && matches!(view.compose_target, ComposeTarget::Studio(key) if key == &studio.key()),
                    view.plain,
                    palette,
                )
            }
            Frame::New => draw_new(buf, rect, selected, palette),
        }
        out.hits.push((rect, frame.target()));
        out.drawn += 1;
        drawn_scrollables += 1;
    }

    paint_frame_rails(buf, area, out.height, view.suppress_highlights, palette);
    out.more_left = start > 0;
    out.more_right = start + drawn_scrollables < scrollables.len();
    let elev = palette.elevation();
    let caret = Style::default().fg(palette.accent).bg(elev.surface);
    if out.more_left && area.width >= 4 {
        put_text(buf, area.x + 1, area.y, 1, "‹", caret);
        out.scroll_left = Rect::new(area.x + 1, area.y, 1, 1);
    }
    if out.more_right && area.width >= 4 {
        put_text(buf, area.x + area.width - 2, area.y, 1, "›", caret);
        out.scroll_right = Rect::new(area.x + area.width - 2, area.y, 1, 1);
    }
    out
}

fn paint_frame_rails(
    buf: &mut Buffer,
    area: Rect,
    height: u16,
    suppress_highlights: bool,
    palette: &Palette,
) {
    let elev = palette.elevation();
    let rail = elev.gilt_style(elev.surface);
    for dy in 0..height {
        let ry = area.y + dy;
        if !suppress_highlights {
            put_text(
                buf,
                area.x,
                ry,
                1,
                "▌",
                Style::default().fg(palette.accent).bg(elev.surface),
            );
        } else {
            put_text(buf, area.x, ry, 1, "║", rail);
        }
        if area.width >= 2 {
            put_text(buf, area.x + area.width - 1, ry, 1, "║", rail);
        }
    }
}

/// Compute the updated `frame_scroll` keeping `target` (the selected frame
/// or active compose target) visible in the 1-row strip or frame grid.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reveal_target_scroll(
    frame: Rect,
    machines: &[MachineSummary],
    status: &Status<'_>,
    hollywood: &Hollywood,
    target: &Target,
    active_studio: Option<&crate::studio::StudioKey>,
    local: Option<&str>,
    opts: LayerOpts,
    palette: &Palette,
) -> usize {
    let all_frames = rows::frames(machines);
    let Some(frame_idx) = all_frames.iter().position(|f| &f.target() == target) else {
        return hollywood.frame_scroll;
    };
    let (waits, band_rows) =
        rows::band_rows_with_echoes(machines, status, opts.agent, &hollywood.reply_echoes);
    let p = plan::plan(frame, &waits, &band_rows, hollywood, opts);
    if p.frames_h <= 1 {
        let multi = spans_machines(machines);
        if matches!(target, Target::NewStudio) {
            return strip_normalize_scroll(
                frame.width,
                &all_frames,
                &waits,
                status,
                active_studio,
                local,
                multi,
                hollywood.frame_scroll,
                palette,
            );
        }
        return strip_reveal_scroll(
            frame.width,
            &all_frames,
            &waits,
            status,
            active_studio,
            local,
            multi,
            hollywood.frame_scroll,
            frame_idx,
            palette,
        );
    }
    if frame_idx == 0 {
        return hollywood.frame_scroll;
    }
    let capacity = scroll_capacity(frame.width, opts.mobile).max(1);
    let total = all_frames.len().saturating_sub(1);
    let max_start = total.saturating_sub(capacity);
    let pos = frame_idx - 1;
    let start = hollywood.frame_scroll.saturating_sub(1).min(max_start);
    let next = if pos < start {
        pos
    } else if pos >= start + capacity {
        pos + 1 - capacity
    } else {
        start
    };
    next + 1
}

/// The leading general-Hollywood frame: small, gilt, and deliberately
/// sparser than a studio card — it names the default compose target.
fn draw_hollywood_frame(
    buf: &mut Buffer,
    rect: Rect,
    selected: bool,
    compose: bool,
    palette: &Palette,
) {
    if rect.width < 4 || rect.height < 3 {
        return;
    }
    let elev = palette.elevation();
    let edge_color = if selected || compose {
        palette.accent
    } else {
        elev.gilt
    };
    let bg = if selected {
        elev.raised_row
    } else {
        elev.stage_well
    };
    let edge = ratatui::style::Style::default()
        .fg(edge_color)
        .bg(elev.surface);
    put_text(buf, rect.x, rect.y, 1, "╭", edge);
    put_text(
        buf,
        rect.x + 1,
        rect.y,
        rect.width - 2,
        &"─".repeat((rect.width - 2) as usize),
        edge,
    );
    put_text(buf, rect.x + rect.width - 1, rect.y, 1, "╮", edge);
    for y in rect.y + 1..rect.y + rect.height - 1 {
        put_text(buf, rect.x, y, 1, "│", edge);
        put_text(buf, rect.x + rect.width - 1, y, 1, "│", edge);
        for x in rect.x + 1..rect.x + rect.width - 1 {
            buf[(x, y)].set_symbol(" ");
            buf[(x, y)].set_style(ratatui::style::Style::default().bg(bg));
        }
    }
    let bottom = rect.y + rect.height - 1;
    put_text(buf, rect.x, bottom, 1, "╰", edge);
    put_text(
        buf,
        rect.x + 1,
        bottom,
        rect.width - 2,
        &"─".repeat((rect.width - 2) as usize),
        edge,
    );
    put_text(buf, rect.x + rect.width - 1, bottom, 1, "╯", edge);
    let inner = rect.width.saturating_sub(4) as usize;
    let title = crate::chrome::text::truncate_end(" ✦ hollywood ", inner);
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        inner as u16,
        &title,
        ratatui::style::Style::default()
            .fg(edge_color)
            .bg(elev.surface)
            .add_modifier(ratatui::style::Modifier::BOLD),
    );
    if rect.height >= 3 {
        let body = crate::chrome::text::truncate_end("general", inner);
        put_text(
            buf,
            rect.x + 2,
            rect.y + 1,
            inner as u16,
            &body,
            ratatui::style::Style::default().fg(palette.subtext0).bg(bg),
        );
    }
}
