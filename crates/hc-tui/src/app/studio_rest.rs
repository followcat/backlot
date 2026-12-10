//! The studio-at-rest surface: a current studio with no live member
//! covers the main pane instead of leaking the previously focused
//! terminal. The old attach is deliberately kept hidden underneath:
//! leaving the view is instant and no resize storm reaches the program.

use backlot_model::summary::StudioSummary;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::App;
use crate::chrome::intertitle::{Flank, Part, draw_intertitle, intertitle};
use crate::chrome::palette::Palette;
use crate::chrome::text::truncate_end;
use crate::chrome::text_draw::put_text;
use crate::studio::StudioKey;

/// Client-local state for the rest view. `covered` is the terminal
/// attach left connected underneath the card; any focus move away
/// clears the view. `wake_sent` deduplicates the one person action a
/// committed switch may issue before the ledger publish catches up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudioRest {
    pub key: StudioKey,
    pub covered: Option<String>,
    pub wake_sent: bool,
    /// The last wake's refusal (first line), shown on the card until the
    /// person retries with Enter or leaves the view.
    pub wake_failed: Option<String>,
}

impl App {
    pub(crate) fn studio_rest_active(&self) -> Option<&StudioRest> {
        self.studio_rest.as_ref()
    }

    /// Show `key` at rest. A newly selected studio replaces any older
    /// rest view but keeps the same hidden terminal attach.
    pub(crate) fn show_studio_rest_with(
        &mut self,
        key: &StudioKey,
        machines: &[crate::panel::data::MachineSummary],
    ) {
        let covered = self
            .studio_rest
            .as_ref()
            .and_then(|rest| rest.covered.clone())
            .or_else(|| self.focused.clone());
        self.studio_rest = Some(StudioRest {
            key: key.clone(),
            covered,
            wake_sent: false,
            wake_failed: None,
        });
        self.pane_mouse_gesture = None;
        self.selection = None;
        // The rest card is the studio row's own focus: without a live
        // terminal there is no role focus to derive, and the hidden old
        // attach must not keep the Lot frame on its studio.
        self.studio.set_studio_focus(key.clone());
        // Rest changes what the bare studio header must name even when
        // the hidden terminal attach does not move, so rebuild the latch.
        self.sync_lot(machines);
        self.sched.mark_dirty(std::time::Instant::now());
    }

    /// Every terminal-focus path lands here through projection sync:
    /// once the focused address no longer is the hidden attach, the
    /// rest view is gone. This covers keys, clicks, notifications,
    /// workspace jumps and the publish that seats a woken producer.
    pub(crate) fn clear_rest_on_focus_move(&mut self) {
        let clear = match (&self.studio_rest, self.focused.as_deref()) {
            (Some(rest), Some(focused)) => rest.covered.as_deref() != Some(focused),
            (Some(_), None) => true,
            (None, _) => false,
        };
        if clear {
            self.studio_rest = None;
        }
    }

    /// A deliberate focus call clears the card even when it names the
    /// same terminal that happens to remain covered underneath it.
    pub(crate) fn clear_rest_for_terminal_focus(&mut self) {
        self.studio_rest = None;
    }

    /// If a member of the resting studio appears — because its wake
    /// seated or because another person/stage request reopened one —
    /// the rest view leaves through the same terminal-focus path as any
    /// other exit. A wake lands on the producer itself rather than on a
    /// remembered actor.
    pub(crate) fn land_rest_member_if_seated(&mut self) {
        let Some(rest) = self.studio_rest_active().cloned() else {
            return;
        };
        let machines = self.panel_summaries_shared();
        let Some(studio) = crate::panel::data::studio(&machines, &rest.key) else {
            return;
        };
        let terminal = if rest.wake_sent {
            studio
                .studio
                .roles
                .iter()
                .find(|role| role.role == "producer")
                .and_then(crate::studio::live_terminal)
                .map(str::to_owned)
        } else {
            None
        }
        .or_else(|| self.studio_landing(&rest.key, &studio));
        if let Some(terminal) = terminal {
            self.ns_pending_focus = None;
            self.focus_pane(terminal);
            self.nav_leave_overlays();
        }
    }

    /// Producer-only wake is possible only for a live, parked studio
    /// whose producer kept a resumable session. Finished studios and
    /// unresumable seats are never woken.
    pub(crate) fn rest_can_wake(&self, studio: &StudioSummary) -> bool {
        studio.state != "finished"
            && studio.parked.is_some()
            && studio
                .roles
                .iter()
                .any(|role| role.role == "producer" && role.state != "live" && role.resumable)
    }

    /// Wake the rest studio's fixed seats through the existing person
    /// action. The command is issued once per rest view; the stage's
    /// unpark path resumes the recorded producer session without
    /// typing synthetic text into the agent.
    pub(crate) fn wake_rest_producer(&mut self, key: &StudioKey) {
        if self
            .studio_rest
            .as_ref()
            .is_none_or(|rest| rest.key != *key || rest.wake_sent)
        {
            return;
        }
        let machines = self.panel_summaries_shared();
        let Some(studio) = crate::panel::data::studio(&machines, key) else {
            return;
        };
        if !self.rest_can_wake(studio.studio) {
            return;
        }
        if let Some(rest) = self.studio_rest.as_mut() {
            rest.wake_sent = true;
            rest.wake_failed = None;
        }
        self.run_action(crate::studio_cmds::unpark(key));
    }

    /// A refused wake (a server that cannot carry it, a stage refusal)
    /// must not leave the card saying `waking producer…` forever: the
    /// rest view shows why and Enter may try again.
    pub(crate) fn rest_wake_reply(
        &mut self,
        action: &crate::action::Action,
        result: &Result<String, String>,
    ) {
        let Err(error) = result else {
            return;
        };
        let Some(rest) = self.studio_rest.as_mut() else {
            return;
        };
        if !rest.wake_sent
            || action.mark != crate::action::mark::studio(&rest.key)
            || action.name != format!("wake {}", rest.key.id)
        {
            return;
        }
        rest.wake_sent = false;
        rest.wake_failed = Some(error.lines().next().unwrap_or(error).trim().to_owned());
        if self.ns_pending_focus.as_ref() == Some(&rest.key) {
            self.ns_pending_focus = None;
        }
    }
}

fn center_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn line(buf: &mut Buffer, rect: Rect, y: u16, text: &str, style: Style) {
    if y >= rect.bottom() || rect.width <= 2 {
        return;
    }
    let width = rect.width.saturating_sub(4);
    put_text(
        buf,
        rect.x + 2,
        y,
        width,
        &truncate_end(text, width as usize),
        style,
    );
}

pub(crate) fn state_line(studio: &StudioSummary, waking: bool, now_ms: u64) -> String {
    if waking {
        return "waking producer…".into();
    }
    state_line_at_rest(studio, now_ms)
}

/// The card's state line when a wake failed: the reason first.
pub(crate) fn failed_line(reason: &str) -> String {
    format!("wake failed: {reason}")
}

fn state_line_at_rest(studio: &StudioSummary, now_ms: u64) -> String {
    if studio.state == "finished" {
        return "finished".into();
    }
    if let Some(parked) = &studio.parked {
        let age = backlot_model::event::age_short(now_ms.saturating_sub(parked.since_ms));
        let mode = if parked.mode == "auto" { " (auto)" } else { "" };
        return format!("parked since {age}{mode}");
    }
    if studio.ready_to_finish {
        return "ready to finish".into();
    }
    if !studio.roles.is_empty()
        && studio
            .roles
            .iter()
            .all(|role| matches!(role.state.as_str(), "closed" | "standby"))
    {
        return "settled".into();
    }
    "seating…".into()
}

fn draw_frame(buf: &mut Buffer, rect: Rect, experimental: bool, palette: &Palette) {
    let edge = Style::default().fg(palette.overlay0);
    let ground = if experimental {
        crate::chrome::elevation::experimental_wash(palette, true)
            .unwrap_or(palette.elevation().surface)
    } else {
        palette.elevation().surface
    };
    let bg = Style::default().bg(ground);
    buf.set_style(rect, bg);
    if rect.width < 2 || rect.height < 2 {
        return;
    }
    put_text(buf, rect.x, rect.y, 1, "┌", edge);
    put_text(buf, rect.right() - 1, rect.y, 1, "┐", edge);
    put_text(buf, rect.x, rect.bottom() - 1, 1, "└", edge);
    put_text(buf, rect.right() - 1, rect.bottom() - 1, 1, "┘", edge);
    for x in rect.x + 1..rect.right() - 1 {
        put_text(buf, x, rect.y, 1, "─", edge);
        put_text(buf, x, rect.bottom() - 1, 1, "─", edge);
    }
    for y in rect.y + 1..rect.bottom() - 1 {
        put_text(buf, rect.x, y, 1, "│", edge);
        put_text(buf, rect.right() - 1, y, 1, "│", edge);
    }
}

/// Draw the centred studio-at-rest card over the main pane. It reuses
/// the cast's exact role-row renderer and the shared Babylon intertitle;
/// every colour comes from the active palette.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_studio_rest(
    buf: &mut Buffer,
    area: Rect,
    studio: &StudioSummary,
    can_wake: bool,
    waking: bool,
    failed: Option<&str>,
    spin: usize,
    now_ms: u64,
    studio_chrome: bool,
    palette: &Palette,
) {
    // The card replaces the terminal surface, it does not float over
    // it: clear every cell first so no pixels of the hidden studio leak
    // around the centred card.
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &mut buf[(x, y)];
            cell.reset();
            cell.set_bg(palette.elevation().surface);
        }
    }
    if area.width < 18 || area.height < 7 {
        let text = match failed {
            _ if waking => format!("{} — waking producer…", studio.id),
            Some(reason) => format!("{} — {}", studio.id, failed_line(reason)),
            None => format!("{} — {}", studio.id, state_line(studio, false, now_ms)),
        };
        line(
            buf,
            area,
            area.y + area.height / 2,
            &text,
            Style::default().fg(palette.subtext0),
        );
        return;
    }
    let roles = crate::studio::cast_order(studio);
    let want_h = (roles.len() as u16 + 8).clamp(10, area.height.min(22));
    let want_w = area.width.saturating_sub(8).clamp(24, 64).min(area.width);
    let rect = center_rect(area, want_w, want_h);
    draw_frame(
        buf,
        rect,
        studio_chrome && studio.mode == backlot_model::event::StudioMode::Experimental,
        palette,
    );
    if rect.height < 6 || rect.width < 16 {
        return;
    }

    let title_y = rect.y + 1;
    let title = format!(" {} ", studio.id);
    let segs = intertitle(&title, rect.width.saturating_sub(4), Flank::Chevron);
    draw_intertitle(
        buf,
        rect.x + 2,
        title_y,
        rect.width - 4,
        &segs,
        |part| match part {
            Part::Rule => Style::default().fg(palette.overlay0),
            Part::Clasp => Style::default().fg(palette.accent),
            Part::Star => Style::default().fg(palette.accent),
            Part::Label => Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        },
    );

    let mut y = title_y + 2;
    let (state, state_fg) = match failed {
        Some(reason) if !waking => (failed_line(reason), palette.red),
        _ if waking => (state_line(studio, true, now_ms), palette.peach),
        _ => (state_line(studio, false, now_ms), palette.subtext0),
    };
    line(buf, rect, y, &state, Style::default().fg(state_fg));
    y += 2;

    let rows_end = rect.bottom().saturating_sub(4);
    for role in roles {
        if y >= rows_end {
            break;
        }
        let row = Rect::new(rect.x + 1, y, rect.width.saturating_sub(2), 1);
        crate::studio::role_row::render_role_row(
            buf,
            row,
            rect.x + 2,
            rect.x + 4,
            rect.right().saturating_sub(2),
            role,
            spin,
            now_ms,
            None,
            palette,
        );
        y += 1;
    }

    let footer_y = rect.bottom().saturating_sub(3);
    if y < footer_y {
        y = footer_y;
    }
    if let Some(next) = studio.next.as_deref() {
        line(
            buf,
            rect,
            y,
            &format!("next: {next}"),
            Style::default().fg(palette.subtext0),
        );
        y += 1;
    }
    if y < rect.bottom() - 1 {
        let hint = if can_wake {
            if waking {
                "producer is seating… · alt+pgup/pgdn step studios"
            } else if failed.is_some() {
                "⏎ retry wake · tell producer in the Lot · alt+pgup/pgdn step"
            } else {
                "⏎ wake producer · tell producer in the Lot · f finish when ready · alt+pgup/pgdn step"
            }
        } else if studio.state == "finished" {
            "finished studios are not woken · alt+pgup/pgdn step studios"
        } else if studio.parked.is_some() {
            "producer has no resumable session · alt+pgup/pgdn step studios"
        } else {
            "tell producer in the Lot · f finish when ready · alt+pgup/pgdn step"
        };
        line(
            buf,
            rect,
            rect.bottom() - 2,
            hint,
            Style::default().fg(palette.overlay0),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_lines_cover_the_three_rest_states() {
        let mut studio: StudioSummary = serde_json::from_value(serde_json::json!({
            "id": "acme-shop", "title": "Acme", "state": "live",
            "requirement_version": 1, "mode": "standard", "open_reviews": 0,
            "waiting": 0, "roles": []
        }))
        .unwrap();
        assert_eq!(state_line(&studio, false, 0), "seating…");
        studio.ready_to_finish = true;
        assert_eq!(state_line(&studio, false, 0), "ready to finish");
        studio.ready_to_finish = false;
        studio.parked = Some(backlot_model::summary::ParkedSummary {
            by: "stage".into(),
            since_ms: 0,
            quiet_since_ms: None,
            reason: None,
            mode: "auto".into(),
        });
        assert_eq!(
            state_line(&studio, false, 3_600_000),
            "parked since 1h (auto)"
        );
        assert_eq!(state_line(&studio, true, 0), "waking producer…");
    }
    #[test]
    fn an_experimental_rest_card_uses_the_teal_ground() {
        let mut studio: StudioSummary = serde_json::from_value(serde_json::json!({
            "id": "acme-shop", "title": "Acme", "state": "live",
            "requirement_version": 1, "mode": "experimental", "open_reviews": 0,
            "waiting": 0, "roles": []
        }))
        .unwrap();
        let palette = Palette::from_name("catppuccin").unwrap();
        let area = Rect::new(0, 0, 60, 20);
        let mut buf = Buffer::empty(area);
        draw_studio_rest(
            &mut buf, area, &studio, false, false, None, 0, 0, true, &palette,
        );
        assert_eq!(
            buf[(30, 10)].bg,
            crate::chrome::elevation::experimental_wash(&palette, true).unwrap()
        );
        studio.mode = backlot_model::event::StudioMode::Standard;
        let mut standard = Buffer::empty(area);
        draw_studio_rest(
            &mut standard,
            area,
            &studio,
            false,
            false,
            None,
            0,
            0,
            true,
            &palette,
        );
        assert_eq!(standard[(30, 10)].bg, palette.elevation().surface);
    }
}
