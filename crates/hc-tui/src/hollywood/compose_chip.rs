//! The compose line's fixed target chip and its narrow-width ladder.

use ratatui::buffer::Buffer;
use ratatui::style::Style;

use crate::chrome::palette::Palette;
use crate::chrome::render::put_text;
use crate::chrome::text::display_width;
use crate::panel::data::studio_label;

/// Room the ladder tries to leave for the draft after chip + ` │ `.
const MIN_TEXT_CELLS: u16 = 12;

pub(super) struct ComposeChip {
    pub text: String,
    pub reply: bool,
}

fn fits(label: &str, span: u16) -> bool {
    (display_width(label) as u16) + 3 + MIN_TEXT_CELLS <= span
}

/// The chip for the compose target. A reply never disappears: at the
/// narrowest it is still its `↩` glyph.
pub(crate) fn compose_chip(
    reply_to: Option<&(crate::studio::StudioKey, String)>,
    target: Option<(&crate::studio::StudioKey, Option<&str>, bool)>,
    span: u16,
) -> ComposeChip {
    let Some((studio, role)) = reply_to else {
        let Some((key, local, multi)) = target else {
            return ComposeChip {
                text: "hollywood".into(),
                reply: false,
            };
        };
        let label = studio_label(&key.id, key.machine.as_deref(), local, multi).fit(24);
        let full = format!("hollywood · {label}");
        if fits(&full, span) {
            return ComposeChip {
                text: full,
                reply: false,
            };
        }
        let spark = format!("✦ · {label}");
        if fits(&spark, span) {
            return ComposeChip {
                text: spark,
                reply: false,
            };
        }
        if fits(&label, span) {
            return ComposeChip {
                text: label,
                reply: false,
            };
        }
        return ComposeChip {
            text: "✦".into(),
            reply: false,
        };
    };
    let full = format!("↩ {} · {}", studio.id, role);
    if fits(&full, span) {
        return ComposeChip {
            text: full,
            reply: true,
        };
    }
    let role_only = format!("↩ {role}");
    if fits(&role_only, span) {
        return ComposeChip {
            text: role_only,
            reply: true,
        };
    }
    ComposeChip {
        text: "↩".into(),
        reply: true,
    }
}

/// Display width offset from chip `x` to the draft text's left edge.
pub(super) fn chip_text_offset(
    reply_to: Option<&(crate::studio::StudioKey, String)>,
    target: Option<(&crate::studio::StudioKey, Option<&str>, bool)>,
    span: u16,
) -> u16 {
    if span == 0 {
        return 0;
    }
    let chip = compose_chip(reply_to, target, span);
    let chip_w = (display_width(&chip.text) as u16).min(span);
    if chip_w + 2 < span {
        (chip_w + 3).min(span)
    } else {
        chip_w.min(span)
    }
}

/// Draw chip + separator, returning the text field's left edge. The
/// separator reads as part of the chip; both use gilt for Hollywood and
/// teal for a reply.
pub(super) fn draw_compose_chip(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    reply_to: Option<&(crate::studio::StudioKey, String)>,
    target: Option<(&crate::studio::StudioKey, Option<&str>, bool)>,
    palette: &Palette,
) -> u16 {
    let span = right.saturating_sub(x);
    if span == 0 {
        return right;
    }
    let chip = compose_chip(reply_to, target, span);
    let field_bg = palette.elevation().raised_field;
    let style = if chip.reply {
        Style::default().fg(palette.teal).bg(field_bg)
    } else {
        palette.elevation().gilt_style(field_bg)
    };
    let chip_w = (display_width(&chip.text) as u16).min(span);
    put_text(buf, x, y, chip_w, &chip.text, style);
    let after = x + chip_w;
    if after + 2 < right {
        put_text(buf, after + 1, y, 1, "│", style);
        return (after + 3).min(right);
    }
    after.min(right)
}
