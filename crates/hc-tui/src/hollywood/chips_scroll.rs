//! Horizontal scroll math for the 1-row STUDIOS chip strip: uneven-width
//! fitting, stale-scroll left-normalization, and reveal-scroll calculation.

use super::MARGIN;
use super::chips::{NEW_CHIP_W, StripView, hollywood_segs, segs_width, studio_segs};
use super::rows::Frame;
use super::sheet::{Status, Wait};
use crate::chrome::palette::Palette;
use crate::chrome::text::display_width;
use crate::studio::StudioKey;

/// Compute `(widths, prefix_end, new_x)` matching `chips::render` for
/// uneven-width strip scroll calculation.
pub(super) fn strip_widths(
    width: u16,
    studios_n: usize,
    frames: &[Frame<'_>],
    waits: &[Wait<'_>],
    status: &Status<'_>,
    view: StripView<'_>,
    palette: &Palette,
) -> (Vec<u16>, u16, u16) {
    let wide = width >= 20;
    let label = format!("STUDIOS {studios_n}");
    let label_w = display_width(&label) as u16;
    let label_start = if wide { MARGIN + 1 } else { 1 };
    let chips_start = label_start + label_w + if wide { 3 } else { 2 };
    let new_x = width.saturating_sub(if wide { MARGIN + 1 } else { 1 } + NEW_CHIP_W);
    let widths = frames
        .iter()
        .filter_map(|f| match f {
            Frame::Hollywood => Some(segs_width(&hollywood_segs(view, palette))),
            Frame::Studio(studio) => {
                let segs = studio_segs(*studio, waits, status, view, palette);
                Some(segs_width(&segs))
            }
            Frame::New => None,
        })
        .collect();
    (widths, chips_start, new_x)
}

pub(super) fn fit_from(
    widths: &[u16],
    start: usize,
    chips_start: u16,
    new_x: u16,
) -> (usize, bool) {
    if start >= widths.len() || new_x <= chips_start {
        return (0, start < widths.len());
    }
    let room_full = new_x.saturating_sub(chips_start);
    let room_caret = new_x.saturating_sub(chips_start + 2);
    let mut sum = 0u16;
    let mut fits_all = true;
    for (offset, w) in widths[start..].iter().enumerate() {
        let gap = u16::from(offset > 0);
        if sum + gap + *w > room_full {
            fits_all = false;
            break;
        }
        sum += gap + *w;
    }
    if fits_all {
        return (widths.len() - start, false);
    }
    let mut x = 0u16;
    let mut count = 0usize;
    for (offset, w) in widths[start..].iter().enumerate() {
        let gap = u16::from(offset > 0);
        if x + gap + *w > room_caret {
            break;
        }
        x += gap + *w;
        count += 1;
    }
    (count, true)
}

#[allow(clippy::too_many_arguments)]
fn strip_layout_metrics(
    width: u16,
    frames: &[Frame<'_>],
    waits: &[Wait<'_>],
    status: &Status<'_>,
    active_studio: Option<&StudioKey>,
    local: Option<&str>,
    multi: bool,
    palette: &Palette,
) -> (Vec<u16>, u16, u16) {
    let studios_n = frames
        .iter()
        .filter(|f| matches!(f, Frame::Studio(_)))
        .count();
    let view = StripView {
        active_studio,
        narrow: width < 60,
        local,
        multi,
        compose_target: None,
        compose_hollywood: false,
        compose_focused: false,
    };
    strip_widths(width, studios_n, frames, waits, status, view, palette)
}

/// Pull `scroll` as far left as possible when the right tail already fits,
/// so no left chips stay hidden beside unused leader space.
pub(super) fn normalize_start(
    widths: &[u16],
    scroll: usize,
    chips_start: u16,
    new_x: u16,
) -> usize {
    if widths.is_empty() {
        return 0;
    }
    let clamped = scroll.min(widths.len() - 1);
    if fit_from(widths, clamped, chips_start, new_x).1 {
        return clamped;
    }
    (0..=clamped)
        .find(|&s| !fit_from(widths, s, chips_start, new_x).1)
        .unwrap_or(clamped)
}

/// Clamp and left-normalize `scroll` so no wasted right space hides left chips.
#[allow(clippy::too_many_arguments)]
pub(crate) fn strip_normalize_scroll(
    width: u16,
    frames: &[Frame<'_>],
    waits: &[Wait<'_>],
    status: &Status<'_>,
    active_studio: Option<&StudioKey>,
    local: Option<&str>,
    multi: bool,
    scroll: usize,
    palette: &Palette,
) -> usize {
    let (widths, chips_start, new_x) = strip_layout_metrics(
        width,
        frames,
        waits,
        status,
        active_studio,
        local,
        multi,
        palette,
    );
    normalize_start(&widths, scroll, chips_start, new_x)
}

/// Adjust `scroll` so studio chip `target_idx` is completely visible in
/// the 1-row strip with uneven chip widths.
#[allow(clippy::too_many_arguments)]
pub(crate) fn strip_reveal_scroll(
    width: u16,
    frames: &[Frame<'_>],
    waits: &[Wait<'_>],
    status: &Status<'_>,
    active_studio: Option<&StudioKey>,
    local: Option<&str>,
    multi: bool,
    current_scroll: usize,
    target_idx: usize,
    palette: &Palette,
) -> usize {
    let (widths, chips_start, new_x) = strip_layout_metrics(
        width,
        frames,
        waits,
        status,
        active_studio,
        local,
        multi,
        palette,
    );
    if widths.is_empty() {
        return 0;
    }
    let target = target_idx.min(widths.len() - 1);
    // Prefer the leftmost window that shows the target. The pinned
    // general chip means index 0 is a real target too; keeping a stale
    // positive scroll would hide it even when it and the selected studio
    // fit together.
    for start in 0..=current_scroll.min(target) {
        let (drawn, _) = fit_from(&widths, start, chips_start, new_x);
        if target < start + drawn.max(1) {
            return start;
        }
    }
    let mut start = current_scroll.min(target);
    loop {
        let (drawn, _) = fit_from(&widths, start, chips_start, new_x);
        if target < start + drawn.max(1) || start >= target {
            return start;
        }
        start += 1;
    }
}
