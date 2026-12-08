//! The one-row studio chip strip (`STUDIOS N  [▸acme-shop ✓ 3c] … [+ new]`):
//! active mark `▸`, health glyph, per-studio waiting/progress badge,
//! uneven-width horizontal scroll with pinned `[+ new]`, and focused
//! `▌` styling when too short for expanded 3-row frames.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::chips_scroll::{fit_from, normalize_start, strip_widths};
use super::items::WaitBucket;
use super::rows::{Frame, wait_studio_key};
use super::sheet::{Conn, Status, Wait};
use super::{ComposeTarget, MARGIN, Target};
use crate::chrome::palette::Palette;
use crate::chrome::render::put_text;
use crate::chrome::text::display_width;
use crate::panel::data::{StudioRef, studio_label};
use crate::studio::StudioKey;

const NEW_CHIP_TEXT: &str = "[+ new]";
pub(super) const NEW_CHIP_W: u16 = 7;

/// What the strip drew: the chip rects, label rect, studio count, and overflow.
#[derive(Default)]
pub(crate) struct ChipsRender {
    pub hits: Vec<(Rect, Target)>,
    pub label_rect: Rect,
    pub scroll_left: Rect,
    pub scroll_right: Rect,
    pub scroll: usize,
    pub drawn_studios: usize,
    pub more_left: bool,
    pub more_right: bool,
}

#[derive(Clone, Copy)]
pub(super) struct StripView<'a> {
    pub active_studio: Option<&'a StudioKey>,
    pub narrow: bool,
    pub local: Option<&'a str>,
    pub multi: bool,
    pub compose_target: Option<&'a StudioKey>,
    pub compose_hollywood: bool,
    pub compose_focused: bool,
}

pub(super) fn studio_segs(
    studio: StudioRef<'_>,
    waits: &[Wait<'_>],
    status: &Status<'_>,
    view: StripView<'_>,
    palette: &Palette,
) -> Vec<(String, Color, bool)> {
    let elev = palette.elevation();
    let label = studio_label(&studio.studio.id, studio.machine, view.local, view.multi);
    let (conn, stage) = status(studio.machine);
    let health = crate::panel::health_of(studio.studio, stage, conn != Conn::Offline);
    let held = studio.studio.ready_to_finish
        && studio.studio.held
        && health == crate::studio::glyphs::Health::Ready;
    let key = (studio.machine, studio.studio.id.as_str());
    let (mut b, mut a, mut c) = (0usize, 0usize, 0usize);
    for w in waits {
        if wait_studio_key(w) == Some(key) {
            match WaitBucket::of(w) {
                WaitBucket::Blocking => b += 1,
                WaitBucket::Asks => a += 1,
                WaitBucket::Cards => c += 1,
                WaitBucket::Ready => {}
            }
        }
    }
    let mut segs = Vec::new();
    segs.push(("[".into(), elev.muted_surface, false));
    if view.active_studio == Some(&studio.key()) {
        segs.push(("▸".into(), palette.accent, false));
    }
    let compose_marked = view.compose_focused
        && view.compose_target.is_some_and(|key| {
            key.id == studio.studio.id && key.machine.as_deref() == studio.machine
        });
    segs.push((
        label.fit(18),
        if compose_marked {
            palette.accent
        } else {
            palette.text
        },
        compose_marked,
    ));
    // The kind tag rides beside the title (0.5 phase C2) — the first
    // thing to drop: a narrow strip leaves the title readable rather
    // than squeezing the tag in.
    if !view.narrow
        && let Some(tag) = crate::panel::data::kind_tag(studio.studio.kind)
    {
        segs.push((format!(" {tag}"), palette.subtext0, false));
    }
    segs.push((" ".into(), palette.text, false));
    segs.push((
        health.glyph().to_string(),
        if held {
            palette.overlay0
        } else {
            health.color(palette)
        },
        false,
    ));
    if b > 0 {
        segs.push((format!(" !{b}"), palette.red, true));
    } else if a > 0 {
        segs.push((format!(" ?{a}"), palette.peach, true));
    } else if c > 0 {
        segs.push((format!(" {c}c"), palette.peach, true));
    } else if !view.narrow
        && studio.studio.tasks_total > 0
        && !studio.studio.ready_to_finish
        && studio.studio.state != "finished"
    {
        segs.push((
            format!(
                " {}/{}",
                studio.studio.tasks_done, studio.studio.tasks_total
            ),
            palette.subtext0,
            false,
        ));
    }
    if held {
        segs.push((" held".into(), palette.overlay0, false));
    }
    if studio.studio.parked.is_some() {
        segs.push((" parked".into(), palette.overlay0, false));
    }
    segs.push(("]".into(), elev.muted_surface, false));
    segs
}

pub(super) fn hollywood_segs(view: StripView<'_>, palette: &Palette) -> Vec<(String, Color, bool)> {
    let elev = palette.elevation();
    let marked = view.compose_focused && view.compose_hollywood;
    vec![
        ("[".into(), elev.muted_surface, false),
        (
            "✦ hollywood".into(),
            if marked { palette.accent } else { palette.text },
            marked,
        ),
        ("]".into(), elev.muted_surface, false),
    ]
}

pub(super) fn segs_width(segs: &[(String, Color, bool)]) -> u16 {
    segs.iter().map(|(s, _, _)| display_width(s) as u16).sum()
}

/// Draw the 1-row studio chip strip with pinned `[+ new]` at the right.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    buf: &mut Buffer,
    rect: Rect,
    frames: &[Frame<'_>],
    waits: &[Wait<'_>],
    status: &Status<'_>,
    active_studio: Option<&StudioKey>,
    selected: Option<&Target>,
    compose_target: &ComposeTarget,
    compose_focused: bool,
    scroll: usize,
    focused: bool,
    local: Option<&str>,
    multi: bool,
    suppress_highlights: bool,
    plain: bool,
    palette: &Palette,
) -> ChipsRender {
    let mut out = ChipsRender::default();
    if rect.height == 0 || rect.width < 12 {
        return out;
    }
    let elev = palette.elevation();
    let base = Style::default().bg(elev.surface);
    let gilt = elev.gilt_style(elev.surface);
    let wide = rect.width >= 20;
    let label_offset = if wide { MARGIN + 1 } else { 1 };
    let chips: Vec<(Option<StudioRef<'_>>, Target)> = frames
        .iter()
        .filter_map(|f| match f {
            Frame::Hollywood => Some((None, f.target())),
            Frame::Studio(s) => Some((Some(*s), f.target())),
            Frame::New => None,
        })
        .collect();
    let studios_n = chips.iter().filter(|(s, _)| s.is_some()).count();

    if focused && !suppress_highlights {
        put_text(buf, rect.x, rect.y, 1, "▌", base.fg(palette.accent));
    } else if wide {
        put_text(buf, rect.x, rect.y, 1, "╟", gilt);
    }
    if wide {
        put_text(buf, rect.x + 1, rect.y, 1, "─", gilt);
        put_text(buf, rect.x + rect.width - 2, rect.y, 1, "─", gilt);
        put_text(buf, rect.x + rect.width - 1, rect.y, 1, "╢", gilt);
    }
    let label = format!("STUDIOS {studios_n}");
    let label_w = display_width(&label) as u16;
    let label_x = rect.x + label_offset;
    let label_style = if focused && !suppress_highlights {
        base.fg(palette.accent).add_modifier(Modifier::BOLD)
    } else {
        base.fg(palette.subtext0)
    };
    put_text(buf, label_x, rect.y, label_w, &label, label_style);
    if wide {
        put_text(buf, label_x + label_w + 1, rect.y, 1, "─", gilt);
    }
    out.label_rect = Rect::new(rect.x, rect.y, label_offset + label_w, 1);

    let (ct_key, ct_hw) = match compose_target {
        ComposeTarget::Studio(key) => (Some(key), false),
        ComposeTarget::Hollywood => (None, true),
    };
    let view = StripView {
        active_studio,
        narrow: rect.width < 60,
        local,
        multi,
        compose_target: ct_key,
        compose_hollywood: ct_hw,
        compose_focused,
    };
    let (widths, chips_rel_start, new_rel_x) =
        strip_widths(rect.width, studios_n, frames, waits, status, view, palette);
    let chips_start = rect.x + chips_rel_start;
    let new_x = rect.x + new_rel_x;

    // Pinned `[+ new]` on the right.
    let new_selected = !suppress_highlights && selected == Some(&Target::NewStudio);
    let new_bg = chip_bg(new_selected, None, palette);
    if new_x > label_x + label_w {
        let mut cx = new_x;
        let parts = [
            ("[", elev.muted_surface),
            ("+ new", palette.accent),
            ("]", elev.muted_surface),
        ];
        for (txt, fg) in parts {
            let pw = display_width(txt) as u16;
            let st = Style::default()
                .fg(fg)
                .bg(new_bg)
                .add_modifier(if new_selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            put_text(buf, cx, rect.y, pw, txt, st);
            cx += pw;
        }
        out.hits
            .push((Rect::new(new_x, rect.y, NEW_CHIP_W, 1), Target::NewStudio));
    }

    let start = normalize_start(&widths, scroll, chips_rel_start, new_rel_x);
    out.scroll = start;
    let (count, more_right) = fit_from(&widths, start, chips_rel_start, new_rel_x);
    let mut x = chips_start;
    for (studio, target) in chips.into_iter().skip(start).take(count) {
        let segs = match studio {
            Some(studio) => studio_segs(studio, waits, status, view, palette),
            None => hollywood_segs(view, palette),
        };
        let w = segs_width(&segs);
        let sel = !suppress_highlights && selected == Some(&target);
        let wash = studio.and_then(|studio| {
            (!plain && studio.studio.mode == backlot_model::event::StudioMode::Experimental)
                .then(|| {
                    crate::chrome::elevation::experimental_wash(
                        palette,
                        view.active_studio == Some(&studio.key()),
                    )
                })
                .flatten()
        });
        let bg = chip_bg(sel, wash, palette);
        let mut cx = x;
        for (text, fg, seg_bold) in &segs {
            let sw = display_width(text) as u16;
            let st = Style::default()
                .fg(*fg)
                .bg(bg)
                .add_modifier(if sel || *seg_bold {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            put_text(buf, cx, rect.y, sw, text, st);
            cx += sw;
        }
        out.hits.push((Rect::new(x, rect.y, w, 1), target));
        x += w + 1;
        out.drawn_studios += 1;
    }
    out.more_left = start > 0;
    out.more_right = more_right;
    if out.more_left && chips_start > rect.x + 1 {
        let lx = chips_start.saturating_sub(2).max(label_x + label_w);
        put_text(buf, lx, rect.y, 1, "‹", base.fg(palette.accent));
        out.scroll_left = Rect::new(lx, rect.y, 1, 1);
    }
    if out.more_right && new_x >= rect.x + 2 {
        let rx = new_x - 2;
        put_text(buf, rx, rect.y, 1, "›", base.fg(palette.accent));
        out.scroll_right = Rect::new(rx, rect.y, 1, 1);
    }
    let leader_end = if out.more_right {
        new_x.saturating_sub(3)
    } else {
        new_x.saturating_sub(1)
    };
    if leader_end > x {
        let fill = leader_end - x;
        put_text(buf, x, rect.y, fill, &"─".repeat(fill as usize), gilt);
    }
    // Keep unused constant referenced only via width check.
    debug_assert_eq!(NEW_CHIP_TEXT.len(), NEW_CHIP_W as usize);
    out
}

fn chip_bg(selected: bool, wash: Option<Color>, palette: &Palette) -> Color {
    let elev = palette.elevation();
    if selected {
        elev.raised_row
    } else if let Some(wash) = wash {
        wash
    } else if elev.is_dark {
        palette.surface0
    } else {
        elev.surface
    }
}
