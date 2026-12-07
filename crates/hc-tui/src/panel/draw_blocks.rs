//! The block painters behind `draw::render`: the bordered studio
//! frame pieces, one-line people with their badges and cue lines,
//! task rows, the accepted fold, the `Space` drawer lines, the
//! stacked single-line block and the collapsed strip's rows.
use backlot_model::summary::{OutwardCardSummary, RoleSummary};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::data::{StudioLabel, StudioRef};
use super::draw_deco_blocks::{
    BlockWeight, draw_entered_tag, draw_rule_segment, entered_width, finished_top_tail,
    paint_finished_tail,
};
use super::rows::Owed;
use crate::chrome::palette::Palette;
use crate::chrome::render::put_text;
use crate::chrome::text::{display_width, truncate_end};
use crate::studio::glyphs::{self, Health, Person};

/// The `│` edges of a block's interior row(s).
pub(super) fn draw_inner(buf: &mut Buffer, rect: Rect, edge: Style) {
    for dy in 0..rect.height {
        let y = rect.y + dy;
        put_text(buf, rect.x, y, 1, "│", edge);
        if rect.width > 1 {
            put_text(buf, rect.x + rect.width - 1, y, 1, "│", edge);
        }
    }
}

/// `╭─ ▸ <label> ── <health> r<ver>·<done>/<total> !<n> ─╮` — the
/// studio header in the top border (S2 §2): the `▸` marks the studio
/// whose terminal is focused, the health glyph names machine/stage/
/// finish state, the counters the requirement progress, `!` the
/// waiting count — red when a person waits on the user, peach
/// otherwise. A narrow dock drops the `r<ver>·d/t` part first, then
/// squeezes `!` against the health glyph: `●!1`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_top(
    buf: &mut Buffer,
    rect: Rect,
    studio: StudioRef<'_>,
    label: &StudioLabel,
    health: Health,
    selected: bool,
    focused_terminal: bool,
    weight: BlockWeight,
    marquee: bool,
    plain_chrome: bool,
    frame: Style,
    palette: &Palette,
) {
    let entered = weight == BlockWeight::Entered;
    let right = rect.x + rect.width;
    let (left_corner, fill_glyph, right_corner) = weight.top_corners();
    put_text(buf, rect.x, rect.y, rect.width.min(1), left_corner, frame);
    put_text(buf, right.saturating_sub(1), rect.y, 1, right_corner, frame);
    let edge_pad = weight != BlockWeight::Resting && rect.width >= 36;
    if edge_pad {
        put_text(buf, rect.x + 1, rect.y, 1, fill_glyph, frame);
        put_text(buf, right - 2, rect.y, 1, fill_glyph, frame);
    }
    // The right-hand tail: `● r1·1/4 !1` when the whole label fits
    // beside it, else `●!1` — the progress part drops before the
    // waiting count does.
    let waiting = crate::studio::waiting_count(studio.studio);
    let marker_w = u16::from(focused_terminal) * 2;
    let has_pill = selected || focused_terminal;
    let chip_pad = u16::from(has_pill);
    let side_pads = u16::from(edge_pad) * 2;
    let interior = rect.width.saturating_sub(4 + chip_pad + side_pads);
    let entered_w = entered_width(entered, plain_chrome);
    let (tail, finished_deco) = if let Some((fin_tail, deco_c)) = finished_top_tail(
        studio,
        rect.width,
        interior.saturating_sub(marker_w),
        display_width(&label.full) as u16,
        plain_chrome,
    ) {
        (fin_tail, Some(deco_c))
    } else {
        let mut progress = format!(
            "r{}·{}/{}",
            studio.studio.requirement_version, studio.studio.tasks_done, studio.studio.tasks_total
        );
        // The studio-wide actor cap beside the progress: `actors 2/4` once
        // the document carries one — older documents read 0 and show none.
        if studio.studio.actors_live > 0 && studio.studio.actors_cap > 0 {
            progress.push_str(&format!(
                " · {}/{}",
                studio.studio.actors_live, studio.studio.actors_cap
            ));
        }
        let full_tail = if waiting > 0 {
            format!("{} {progress} !{waiting}", health.glyph())
        } else {
            format!("{} {progress}", health.glyph())
        };
        let full_fits =
            display_width(&label.full) as u16 + display_width(&full_tail) as u16 + entered_w
                <= interior.saturating_sub(marker_w);
        let tail = if full_fits {
            full_tail
        } else if waiting == 0 {
            if entered {
                health.glyph().to_string()
            } else {
                full_tail
            }
        } else {
            format!("{}!{waiting}", health.glyph())
        };
        (tail, None)
    };
    let tail_w = display_width(&tail) as u16;
    let tail_right_pad = 1 + u16::from(edge_pad);
    let tail_x = right.saturating_sub(tail_right_pad + tail_w);
    if tail_w > 0 {
        if let Some(deco_c) = finished_deco {
            paint_finished_tail(
                buf,
                tail_x,
                rect.y,
                &tail,
                deco_c,
                health.color(palette),
                palette,
            );
        } else {
            put_text(
                buf,
                tail_x,
                rect.y,
                tail_w,
                &tail,
                Style::default().fg(health.color(palette)),
            );
            // `!<n>` is its own colour — red while a person or outward card waits on
            // the user, peach for director-owned waits (S2 §2).
            if waiting > 0 {
                let mark_w = display_width(&format!("!{waiting}")) as u16;
                let user = crate::studio::waiting_is_user(studio.studio);
                put_text(
                    buf,
                    right.saturating_sub(tail_right_pad + mark_w),
                    rect.y,
                    mark_w,
                    &format!("!{waiting}"),
                    Style::default().fg(if user { palette.red } else { palette.peach }),
                );
            }
        }
    }
    // R14: an experimental studio's `exp` badge rides after the
    // label — the label gets the full budget and a dock too narrow
    // for both drops the badge first. Selected blocks wrap `[▸ ]label`
    // in a bold padded `accent` chip; an unselected current block (`▸`)
    // sits in the lit sign (`glyphs::studio_sign_style`: bold on `bulb_warm`, or reverse
    // on 16-color terminals); other blocks draw bold `palette.text`.
    let id_end = tail_x.saturating_sub(1);
    let left_pad = u16::from(edge_pad);
    let plain_pad = u16::from(!has_pill && !plain_chrome && !edge_pad);
    let pill_x = rect.x + 1 + left_pad;
    let id_start = rect.x + 2 + left_pad + plain_pad + marker_w;
    let id_width = id_end.saturating_sub(id_start + chip_pad);
    let id_text = label.fit(id_width as usize);
    let drawn = display_width(&id_text) as u16;
    if has_pill && id_width > 0 {
        let pill_style = if selected {
            Style::default()
                .fg(glyphs::contrast_fg(palette))
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            glyphs::studio_sign_style(palette)
        };
        put_text(buf, pill_x, rect.y, 1, " ", pill_style);
        if focused_terminal {
            put_text(
                buf,
                pill_x + 1,
                rect.y,
                2,
                &format!("{} ", glyphs::FOCUSED_STUDIO),
                pill_style,
            );
        }
        put_text(buf, id_start, rect.y, id_width, &id_text, pill_style);
        if drawn > 0 {
            put_text(buf, id_start + drawn, rect.y, 1, " ", pill_style);
        }
    } else if id_width > 0 {
        if !plain_chrome && !edge_pad && rect.width > 3 {
            put_text(buf, rect.x + 1, rect.y, 1, fill_glyph, frame);
        }
        put_text(
            buf,
            id_start,
            rect.y,
            id_width,
            &id_text,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        );
    }
    let badge = studio.studio.mode == backlot_model::event::StudioMode::Experimental;
    let mut fill_start = id_start + drawn + u16::from(drawn > 0);
    if entered {
        fill_start = draw_entered_tag(
            buf,
            fill_start,
            rect.y,
            id_end,
            fill_glyph,
            plain_chrome,
            frame,
            palette,
        );
    }
    if badge && fill_start + 3 < id_end {
        put_text(
            buf,
            fill_start,
            rect.y,
            3,
            "exp",
            Style::default()
                .fg(palette.peach)
                .add_modifier(Modifier::BOLD),
        );
        fill_start += 4;
    }
    // The kind tag follows the title (0.5 phase C2) in a dim secondary
    // colour. It drops first when the header runs short — the `exp`
    // badge keeps its place — so the id stays readable.
    if let Some(tag) = crate::panel::data::kind_tag(studio.studio.kind)
        && fill_start + tag.len() as u16 + 1 < id_end
    {
        put_text(
            buf,
            fill_start,
            rect.y,
            tag.len() as u16,
            tag,
            Style::default().fg(palette.overlay0),
        );
        fill_start += tag.len() as u16 + 1;
    }
    draw_rule_segment(
        buf,
        rect.x,
        fill_start,
        id_end,
        rect.y,
        fill_glyph,
        frame,
        marquee && weight == BlockWeight::Resting,
        palette,
    );
}

/// The owed-step subheader: `→ <label> · <name>` and its state
/// variants — `◌ stage stopped · s start`, `× host unreachable`,
/// `! error`.
pub(super) fn draw_owed(
    buf: &mut Buffer,
    rect: Rect,
    kind: Owed,
    text: &str,
    frame: Style,
    palette: &Palette,
) {
    draw_inner(buf, rect, frame);
    let (mark, style) = match kind {
        Owed::Step | Owed::Finish => ("→", Style::default().fg(palette.subtext0)),
        Owed::Next => ("·", Style::default().fg(palette.subtext0)),
        Owed::ReportPending => ("·", Style::default().fg(palette.overlay0)),
        Owed::StageDown | Owed::ServerStopped => ("◌", Style::default().fg(palette.peach)),
        Owed::Offline => ("×", Style::default().fg(palette.red)),
        Owed::Error | Owed::Upgrade | Owed::Confirm => ("!", Style::default().fg(palette.peach)),
    };
    let width = rect.width.saturating_sub(3);
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        width,
        &truncate_end(&format!("{mark} {text}"), width as usize),
        style,
    );
}

/// The studio's usage line (P4a): `∑ 12.4k/3.1k tok · $0.08` —
/// dim, drawn only while `usage` is `Some` so a usage-less studio
/// never shows it. Truncates at the block's edge like `draw_owed`.
pub(super) fn draw_usage(
    buf: &mut Buffer,
    rect: Rect,
    studio: StudioRef<'_>,
    frame: Style,
    palette: &Palette,
) {
    draw_inner(buf, rect, frame);
    let Some(usage) = &studio.studio.usage else {
        return;
    };
    let width = rect.width.saturating_sub(3);
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        width,
        &truncate_end(&format!("∑ {}", usage.compact_dock()), width as usize),
        Style::default().fg(palette.overlay0),
    );
}

/// One person inside a block: strict single-line row shared with Cast —
/// `│ <mark> <role_badge>[ <flag>]  <state>[ <age>][ · <detail…>] │`.
pub(super) fn draw_person(
    buf: &mut Buffer,
    rect: Rect,
    role: &RoleSummary,
    frame: Style,
    spin: usize,
    now_ms: u64,
    palette: &Palette,
) {
    draw_inner(buf, rect, frame);
    crate::studio::role_row::render_role_row(
        buf,
        rect,
        rect.x + 2,
        rect.x + 4,
        rect.right().saturating_sub(1),
        role,
        spin,
        now_ms,
        None,
        palette,
    );
}

/// The block's `›` line — the studio's own input surface inside its
/// frame. `draft` is that studio's parked buffer (empty when it never
/// typed); `composing` is the explicit `panel.editing` latch — the
/// row shows the editor's viewport and returns the hardware cursor
/// only then. Resting draws the placeholder — or the parked draft —
/// dim, so the line reads as an affordance, not a cursor.
#[allow(clippy::too_many_arguments)]
/// Available display width for draft text on the Lot block's `›` input line.
pub(super) fn input_text_width(rect_width: u16, badge_w: Option<u16>) -> u16 {
    match badge_w {
        Some(bw) if bw > 0 => rect_width.saturating_sub(5 + bw + 1),
        _ => rect_width.saturating_sub(5),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_input(
    buf: &mut Buffer,
    rect: Rect,
    draft: &crate::chrome::text_editor::TextEditor,
    target_label: &str,
    selected: bool,
    composing: bool,
    cue: Option<(&str, ratatui::style::Color)>,
    spin: usize,
    frame: Style,
    palette: &Palette,
) -> Option<crate::chrome::help::CursorState> {
    let elev = palette.elevation();
    let active_field = selected || composing;
    let field_bg = if active_field {
        elev.raised_field
    } else {
        elev.surface
    };
    let ph_fg = if active_field {
        elev.muted_raised
    } else {
        elev.muted_surface
    };
    draw_inner(buf, rect, frame);
    if rect.width > 2 {
        let inner = Rect::new(
            rect.x + 1,
            rect.y,
            rect.width.saturating_sub(2),
            rect.height.max(1),
        );
        buf.set_style(inner, Style::default().bg(field_bg));
        let (bar, bar_fg) = if selected || composing {
            (glyphs::SELECTION_BAR, palette.accent)
        } else {
            ("▎", elev.border_muted)
        };
        for dy in 0..rect.height.max(1) {
            put_text(
                buf,
                rect.x + 1,
                rect.y + dy,
                1,
                bar,
                Style::default().fg(bar_fg).bg(field_bg),
            );
        }
    }
    let mark = if composing {
        Style::default()
            .fg(palette.accent)
            .bg(field_bg)
            .add_modifier(Modifier::BOLD)
    } else if selected {
        Style::default().fg(palette.accent).bg(field_bg)
    } else {
        Style::default().fg(ph_fg).bg(field_bg)
    };
    put_text(buf, rect.x + 2, rect.y, 1, "›", mark);
    let badge = cue
        .filter(|_| rect.width >= 20)
        .map(|(word, fg)| (format!("{} {word}", Person::Working.glyph(spin)), fg));
    let badge_w = badge.as_ref().map_or(0, |(b, _)| display_width(b) as u16);
    let width = input_text_width(rect.width, (badge_w > 0).then_some(badge_w));
    let text = Rect::new(rect.x + 4, rect.y, width, rect.height.max(1));
    let cursor = if composing {
        let cursor = crate::chrome::text_editor_wrap::render_multiline(
            buf,
            text,
            draft,
            Style::default().fg(palette.text).bg(field_bg),
            true,
        );
        if draft.as_str().is_empty() && width > 0 {
            let ph = format!("tell {target_label} · / actions");
            put_text(
                buf,
                text.x,
                text.y,
                width,
                &truncate_end(&ph, width as usize),
                Style::default()
                    .fg(ph_fg)
                    .bg(field_bg)
                    .add_modifier(Modifier::ITALIC),
            );
        }
        cursor
    } else if draft.as_str().is_empty() {
        let ph = format!("tell {target_label} · / actions");
        put_text(
            buf,
            text.x,
            text.y,
            width,
            &truncate_end(&ph, width as usize),
            Style::default()
                .fg(ph_fg)
                .bg(field_bg)
                .add_modifier(Modifier::ITALIC),
        );
        None
    } else {
        let style = Style::default()
            .fg(if selected { palette.subtext0 } else { ph_fg })
            .bg(field_bg);
        if text.height > 1 {
            crate::chrome::text_editor_wrap::render_multiline(buf, text, draft, style, false)
        } else {
            let flat = draft.as_str().replace(['\r', '\n'], " ");
            put_text(
                buf,
                text.x,
                text.y,
                width,
                &truncate_end(&flat, width as usize),
                style,
            );
            None
        }
    };
    if let Some((badge, fg)) = badge {
        put_text(
            buf,
            rect.x + rect.width.saturating_sub(1 + badge_w),
            rect.y,
            badge_w,
            &badge,
            Style::default().fg(fg).bg(field_bg),
        );
    }
    cursor
}

/// A finished studio's resting row: `│ ↺ reopen producer [o]    │`
/// — the row where a live studio's `›` line sits (R3-N7).
pub(super) fn draw_reopen(buf: &mut Buffer, rect: Rect, frame: Style, palette: &Palette) {
    draw_inner(buf, rect, frame);
    let width = rect.width.saturating_sub(3);
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        width,
        &truncate_end("↺ reopen producer [o]", width as usize),
        Style::default().fg(palette.teal),
    );
}

/// The mark before a talk line: the person's `›`, the producer's or
/// Hollywood's `✦`, and a fixed role's or an actor's one-cell badge in
/// its role colour.
fn sender_mark(who: &str, palette: &Palette) -> (&'static str, ratatui::style::Color) {
    match who {
        "user" => ("›", palette.subtext0),
        "producer" | "hollywood" => ("✦", palette.accent),
        other => match glyphs::RoleBadge::of_role(other) {
            Some(badge) => (badge.glyph(), badge.color(palette)),
            None => ("✦", palette.accent),
        },
    }
}

/// One user-facing exchange turn inside a block: the sender's mark,
/// the snippet (with a dim ` — <first clause>` when the body exists and
/// the line is only a title), a dim right-aligned age, a small accent
/// `?` chip for an ask and a dim `report` chip for a report.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_talk(
    buf: &mut Buffer,
    rect: Rect,
    line: &backlot_model::summary::StudioExchange,
    selected: bool,
    plain_chrome: bool,
    now_ms: u64,
    frame: Style,
    palette: &Palette,
) {
    if plain_chrome {
        draw_talk_plain(buf, rect, line, selected, frame, palette);
        return;
    }
    draw_inner(buf, rect, frame);
    let (glyph, glyph_fg) = sender_mark(&line.who, palette);
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        1,
        glyph,
        Style::default().fg(glyph_fg),
    );
    let left = rect.x + 4;
    let right = rect.x + rect.width.saturating_sub(1);
    if left >= right {
        return;
    }
    let dim = Style::default().fg(palette.overlay0);
    let age = line
        .ts_ms
        .map(|ts| backlot_model::event::age_short(now_ms.saturating_sub(ts)));
    let report = line.kind.as_deref() == Some("report");
    // Right-hand zone, right-aligned: dim age, then the accent `?` ask
    // chip, then the dim `report` kind chip. The age goes first when
    // the line is narrow.
    let mut suffix: Vec<(String, Style)> = Vec::new();
    if report {
        suffix.push(("report".into(), dim));
    }
    if line.ask {
        suffix.push((
            "?".into(),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(age) = age {
        suffix.push((age, dim));
    }
    let suffix_width = |parts: &[(String, Style)]| {
        parts
            .iter()
            .map(|(text, _)| display_width(text))
            .sum::<usize>()
            + parts.len().saturating_sub(1)
    };
    while left + 8 + suffix_width(&suffix) as u16 > right && !suffix.is_empty() {
        suffix.remove(0);
    }
    let suffix_w = suffix_width(&suffix) as u16;
    let text_right = right.saturating_sub(suffix_w + u16::from(suffix_w > 0));
    // Draw the suffix right-aligned.
    let mut x = right.saturating_sub(suffix_w);
    for (text, style) in &suffix {
        let w = display_width(text) as u16;
        put_text(buf, x, rect.y, w, text, *style);
        x += w + 1;
    }

    let mut style = match line.dropped_reason.as_deref() {
        Some(_) => dim,
        None if line.who == "user" && !selected => Style::default().fg(palette.subtext0),
        None => Style::default().fg(palette.text),
    };
    if selected {
        style = style.add_modifier(Modifier::BOLD);
    }
    let text_w = text_right.saturating_sub(left) as usize;
    if text_w == 0 {
        return;
    }
    let base_text = coach_text(line);
    let display = match line.dropped_reason.as_deref() {
        Some(reason) => format!("{base_text} (dropped: {reason})"),
        None => base_text,
    };
    // The resting row carries the body's first clause after ` — ` when
    // the snippet is only a title or bookkeeping.
    let clause = line
        .body
        .as_deref()
        .filter(|_| super::talk_expand::title_or_bookkeeping(&display))
        .and_then(super::talk_expand::first_clause)
        .filter(|clause| !display.contains(clause.as_str()));
    let (shown, clause_text) = match clause {
        Some(clause) => {
            let sep = 3usize;
            let clause_w = display_width(&clause);
            if sep + clause_w <= text_w / 2 {
                let cut = text_w.saturating_sub(sep + clause_w);
                (truncate_end(&display, cut), Some(clause))
            } else {
                (truncate_end(&display, text_w), None)
            }
        }
        None => (truncate_end(&display, text_w), None),
    };
    let shown_w = display_width(&shown) as u16;
    put_text(buf, left, rect.y, shown_w, &shown, style);
    if let Some(clause) = clause_text {
        let cx = left + shown_w;
        put_text(buf, cx, rect.y, 3, " — ", dim);
        let cw = text_right
            .saturating_sub(cx + 3)
            .min(display_width(&clause) as u16);
        put_text(
            buf,
            cx + 3,
            rect.y,
            cw,
            &truncate_end(&clause, cw as usize),
            dim,
        );
    }
}

/// A talk line's text: a coach turn names its recipient first, the
/// way the person reads it (`coach → director: …`).
fn coach_text(line: &backlot_model::summary::StudioExchange) -> String {
    let flat = line.text.replace(['\r', '\n'], " ");
    if line.kind.as_deref() == Some("coach") {
        let target = line.to.as_deref().unwrap_or("studio");
        format!("coach → {target}: {flat}")
    } else {
        flat
    }
}

/// The talk line under `--plain` / `[theme] source = "herdr"` — the
/// pre-Babylon one-line form, unchanged cell for cell.
fn draw_talk_plain(
    buf: &mut Buffer,
    rect: Rect,
    line: &backlot_model::summary::StudioExchange,
    selected: bool,
    frame: Style,
    palette: &Palette,
) {
    draw_inner(buf, rect, frame);
    let from_user = line.who == "user";
    let (glyph, glyph_fg, text_fg) = if from_user {
        (
            "›",
            palette.subtext0,
            if selected {
                palette.text
            } else {
                palette.subtext0
            },
        )
    } else {
        ("✦", palette.accent, palette.text)
    };
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        1,
        glyph,
        Style::default().fg(glyph_fg),
    );
    let width = rect.width.saturating_sub(5);
    if width > 0 {
        let mut style = Style::default().fg(text_fg);
        if selected {
            style = style.add_modifier(Modifier::BOLD);
        }
        let base_text = coach_text(line);
        let display = match line.dropped_reason.as_deref() {
            Some(reason) => format!("{base_text} (dropped: {reason})"),
            None => base_text,
        };
        put_text(
            buf,
            rect.x + 4,
            rect.y,
            width,
            &truncate_end(&display, width as usize),
            style,
        );
    }
}

/// One wrapped line of the selected talk entry's expansion, under its
/// row on the raised row background.
pub(super) fn draw_talk_expansion(
    buf: &mut Buffer,
    rect: Rect,
    text: &str,
    hint: bool,
    dim: bool,
    frame: Style,
    palette: &Palette,
) {
    let elev = palette.elevation();
    draw_inner(buf, rect, frame);
    if rect.width > 2 {
        buf.set_style(
            Rect::new(rect.x + 1, rect.y, rect.width.saturating_sub(2), 1),
            Style::default().bg(elev.raised_row),
        );
    }
    let width = rect.width.saturating_sub(5);
    let text_fg = if dim { palette.overlay0 } else { palette.text };
    put_text(
        buf,
        rect.x + 4,
        rect.y,
        width,
        &truncate_end(text, width as usize),
        Style::default().fg(text_fg).bg(elev.raised_row),
    );
    if hint {
        let hint_w = display_width(super::talk_expand::OPEN_HINT) as u16;
        let x = rect.x.saturating_add(rect.width).saturating_sub(1 + hint_w);
        if x > rect.x + 3 {
            put_text(
                buf,
                x,
                rect.y,
                hint_w,
                super::talk_expand::OPEN_HINT,
                Style::default().fg(palette.overlay0).bg(elev.raised_row),
            );
        }
    }
}

/// One note of the selected role row's trail: the kind's glyph, the
/// text and a dim age, on the raised row background.
pub(super) fn draw_trail_note(
    buf: &mut Buffer,
    rect: Rect,
    note: &backlot_model::summary::RoleProgress,
    now_ms: u64,
    frame: Style,
    palette: &Palette,
) {
    let elev = palette.elevation();
    draw_inner(buf, rect, frame);
    if rect.width > 2 {
        buf.set_style(
            Rect::new(rect.x + 1, rect.y, rect.width.saturating_sub(2), 1),
            Style::default().bg(elev.raised_row),
        );
    }
    let glyph = glyphs::progress_kind_glyph(note.kind);
    let glyph_w = display_width(glyph) as u16;
    if glyph_w > 0 {
        put_text(
            buf,
            rect.x + 4,
            rect.y,
            glyph_w,
            glyph,
            Style::default()
                .fg(glyphs::progress_kind_color(note.kind, palette))
                .bg(elev.raised_row),
        );
    }
    let left = rect.x + 4 + glyph_w + u16::from(glyph_w > 0);
    let right = rect.x + rect.width.saturating_sub(1);
    let age = backlot_model::event::age_short(now_ms.saturating_sub(note.ts_ms));
    let age_w = display_width(&age) as u16;
    let age_x = right.saturating_sub(age_w);
    put_text(
        buf,
        age_x,
        rect.y,
        age_w,
        &age,
        Style::default().fg(palette.overlay0).bg(elev.raised_row),
    );
    let text_w = age_x.saturating_sub(1 + left);
    if text_w > 0 {
        put_text(
            buf,
            left,
            rect.y,
            text_w,
            &truncate_end(&note.text, text_w as usize),
            Style::default().fg(palette.subtext0).bg(elev.raised_row),
        );
    }
}

/// The trail's closing `… +N` line.
pub(super) fn draw_trail_more(
    buf: &mut Buffer,
    rect: Rect,
    count: usize,
    frame: Style,
    palette: &Palette,
) {
    let elev = palette.elevation();
    draw_inner(buf, rect, frame);
    if rect.width > 2 {
        buf.set_style(
            Rect::new(rect.x + 1, rect.y, rect.width.saturating_sub(2), 1),
            Style::default().bg(elev.raised_row),
        );
    }
    let width = rect.width.saturating_sub(5);
    put_text(
        buf,
        rect.x + 4,
        rect.y,
        width,
        &truncate_end(&format!("… +{count}"), width as usize),
        Style::default().fg(palette.overlay0).bg(elev.raised_row),
    );
}

/// One open outward push/PR card inside an expanded block:
/// `│ ◆ c1 git push origin HEAD:main      a/y x/d ⏎ │` (shortening hints first).
pub(super) fn draw_outward_card(
    buf: &mut Buffer,
    rect: Rect,
    card: &OutwardCardSummary,
    frame: Style,
    palette: &Palette,
) {
    draw_inner(buf, rect, frame);
    if rect.width < 6 {
        return;
    }
    put_text(
        buf,
        rect.x + 2,
        rect.y,
        1,
        "◆",
        Style::default().fg(palette.accent),
    );
    let inner = rect.width.saturating_sub(5) as usize;
    let hint = "a/y x/d ⏎";
    let hint_w = display_width(hint);
    let label = format!("{} {}", card.id, card.command);
    if inner > display_width(&label) + hint_w {
        let label_w = inner - hint_w - 1;
        put_text(
            buf,
            rect.x + 4,
            rect.y,
            label_w as u16,
            &truncate_end(&label, label_w),
            Style::default().fg(palette.text),
        );
        put_text(
            buf,
            rect.x + 4 + (inner - hint_w) as u16,
            rect.y,
            hint_w as u16,
            hint,
            Style::default().fg(palette.overlay0),
        );
    } else {
        put_text(
            buf,
            rect.x + 4,
            rect.y,
            inner as u16,
            &truncate_end(&label, inner),
            Style::default().fg(palette.text),
        );
    }
}
