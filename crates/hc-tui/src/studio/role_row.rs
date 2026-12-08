//! Role badges, unified inline status vocabulary, and the shared 1-line
//! role row renderer used identically by both the left Cast and right Lot.

use backlot_model::event::age_short;
use backlot_model::summary::{IDLE_SHOWN_MS, RoleSummary};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::chrome::palette::Palette;
use crate::chrome::render::{put_role_badged_text, put_text};
use crate::chrome::text::{display_width, truncate_end};

use super::glyphs::{Person, PriorityMark, contrast_fg};

/// A role's one-cell circled badge. The glyph is the same everywhere
/// the TUI labels a role; the colour is the role's fixed theme token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleBadge {
    Producer,
    Director,
    Writer,
    Supervisor,
    Actor,
}

/// One palette token name in the badge table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BadgeToken {
    Mauve,
    Blue,
    Teal,
    Rose,
    Peach,
}

impl BadgeToken {
    fn color(self, palette: &Palette) -> Color {
        match self {
            BadgeToken::Mauve => palette.mauve,
            BadgeToken::Blue => palette.blue,
            BadgeToken::Teal => palette.teal,
            BadgeToken::Rose => palette.rose,
            BadgeToken::Peach => palette.peach,
        }
    }
}

struct BadgeSpec {
    key: &'static str,
    badge: RoleBadge,
    glyph: &'static str,
    token: BadgeToken,
    title: &'static str,
}

/// The one badge table: role key → glyph, palette token and title.
/// Actor keys are prefixes (`actor-<task>-c<n>`); fixed keys exact.
const BADGES: &[BadgeSpec] = &[
    BadgeSpec {
        key: "producer",
        badge: RoleBadge::Producer,
        glyph: "Ⓟ",
        token: BadgeToken::Mauve,
        title: "Producer",
    },
    BadgeSpec {
        key: "director",
        badge: RoleBadge::Director,
        glyph: "Ⓓ",
        token: BadgeToken::Blue,
        title: "Director",
    },
    BadgeSpec {
        key: "writer",
        badge: RoleBadge::Writer,
        glyph: "Ⓦ",
        token: BadgeToken::Teal,
        title: "Writer",
    },
    BadgeSpec {
        key: "supervisor",
        badge: RoleBadge::Supervisor,
        glyph: "Ⓢ",
        token: BadgeToken::Rose,
        title: "Supervising Producer · 监制",
    },
    BadgeSpec {
        key: "actor",
        badge: RoleBadge::Actor,
        glyph: "Ⓐ",
        token: BadgeToken::Peach,
        title: "Actor",
    },
];

impl RoleBadge {
    /// The ledger role key's badge — fixed roles exactly, actors by prefix.
    pub(crate) fn of_role(role: &str) -> Option<RoleBadge> {
        BADGES
            .iter()
            .find(|s| s.key == role || (s.key == "actor" && role.starts_with("actor")))
            .map(|s| s.badge)
    }

    /// The badge for a `RoleSummary`: actors cast under candidate `supervisor`
    /// (supervision audits) wear `RoleBadge::Supervisor` (`Ⓢ`).
    pub(crate) fn of_summary(role: &RoleSummary) -> Option<RoleBadge> {
        if role.role.starts_with("actor-") && role.name == "supervisor" {
            return Some(RoleBadge::Supervisor);
        }
        Self::of_role(&role.role)
    }

    /// The badge a glyph stands for — the drawing helper reads a label
    /// back to the role it colours.
    pub(crate) fn of_glyph(glyph: char) -> Option<RoleBadge> {
        BADGES
            .iter()
            .find(|s| s.glyph.starts_with(glyph))
            .map(|s| s.badge)
    }

    pub(crate) fn glyph(self) -> &'static str {
        BADGES
            .iter()
            .find(|s| s.badge == self)
            .map(|s| s.glyph)
            .unwrap_or("")
    }

    /// The role's fixed theme token from the badge table.
    pub(crate) fn color(self, palette: &Palette) -> Color {
        BADGES
            .iter()
            .find(|s| s.badge == self)
            .map(|s| s.token.color(palette))
            .unwrap_or(palette.text)
    }

    /// The role title used where a menu or drawer has room.
    pub(crate) fn title(self) -> &'static str {
        BADGES
            .iter()
            .find(|s| s.badge == self)
            .map(|s| s.title)
            .unwrap_or("Role")
    }
}

#[cfg(test)]
mod badge_table_tests {
    #[test]
    fn badge_glyphs_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in super::BADGES {
            assert!(
                seen.insert(spec.glyph),
                "duplicate badge glyph {}",
                spec.glyph
            );
        }
    }

    #[test]
    fn supervisor_label_carries_the_cjk_credit() {
        let role: backlot_model::summary::RoleSummary = serde_json::from_value(serde_json::json!({
            "role": "supervisor",
            "name": "supervisor",
            "runner": "fake",
            "model": "m",
            "state": "live"
        }))
        .unwrap();
        let label = super::role_label(&role);
        assert!(label.contains('Ⓢ'), "{label}");
        assert!(label.contains("监制"), "{label}");
    }
}

/// A role's compact label: `Ⓟ`/`Ⓓ`/`Ⓦ` for fixed roles, `Ⓢ` for supervisor
/// (title for the fixed seat, `Ⓢ <task>` for a supervisor-cast audit actor),
/// `Ⓐ <task>` (or `Ⓐ <name>` when uncast/closed without task) for actors, and the
/// role's own name otherwise.
pub(crate) fn role_label(role: &RoleSummary) -> String {
    let Some(badge) = RoleBadge::of_summary(role) else {
        return role.name.clone();
    };
    if role.role.starts_with("actor-") && role.name == "supervisor" {
        return match role.task.as_deref() {
            Some(task) => format!("{} {task}", badge.glyph()),
            None => format!("{} {}", badge.glyph(), role.name),
        };
    }
    match (badge, role.task.as_deref()) {
        (RoleBadge::Actor, Some(task)) => format!("{} {task}", badge.glyph()),
        (RoleBadge::Actor, None) => format!("{} {}", badge.glyph(), role.name),
        (RoleBadge::Supervisor, _) => format!("{} {}", badge.glyph(), badge.title()),
        _ => badge.glyph().to_string(),
    }
}

/// The single resolved inline status for any role row: highest-priority
/// semantic mark, unified state word, optional elapsed age, and optional
/// one-line detail tail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InlineState {
    pub(crate) mark: Person,
    pub(crate) word: &'static str,
    pub(crate) age: Option<String>,
    pub(crate) detail: Option<String>,
}

fn first_sentence(text: &str) -> &str {
    let end = text
        .char_indices()
        .find(|(_, c)| matches!(c, '.' | '?' | '!' | '。' | '？' | '！' | '\n'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(text.len());
    text[..end].trim()
}

fn prompt_advice_prefix(advice: &backlot_model::summary::PromptAdviceSummary) -> String {
    let badge = RoleBadge::of_role(&advice.advisor)
        .map(|b| b.glyph().to_string())
        .unwrap_or_else(|| advice.advisor.clone());
    let decision = match advice.advise {
        backlot_model::event::ApprovalDecision::Allow => "allow",
        backlot_model::event::ApprovalDecision::Deny => "deny",
    };
    format!("{badge} advises {decision}")
}

/// The complete prompt-linked advice, for peek where truncation would
/// hide the reason the adviser wrote.
pub(crate) fn prompt_advice_full_text(role: &RoleSummary) -> Option<String> {
    let advice = role.prompt_advice.as_ref()?;
    Some(format!("{} — {}", prompt_advice_prefix(advice), advice.why))
}

/// The one-line form of prompt-linked advice: the adviser's badge,
/// its decision, and the first sentence of its complete reason.
pub(crate) fn prompt_advice_text(role: &RoleSummary) -> Option<String> {
    let advice = role.prompt_advice.as_ref()?;
    Some(format!(
        "{} — {}",
        prompt_advice_prefix(advice),
        first_sentence(&advice.why)
    ))
}

fn clean_single_line(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = ch == ' ';
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn elapsed_age(since_ms: u64, now_ms: u64) -> Option<String> {
    (since_ms > 0).then(|| age_short(now_ms.saturating_sub(since_ms)))
}

impl Person {
    /// Single authoritative inline state resolver shared across Cast and Lot.
    pub(crate) fn inline_state(role: &RoleSummary, now_ms: u64) -> InlineState {
        let mark = Person::of(role);
        let attention = clean_single_line(
            role.attention_detail
                .as_deref()
                .or(role.attention.as_deref()),
        );
        let advice = prompt_advice_text(role);
        let (age, detail) = match mark {
            Person::UserPrompt => (elapsed_age(role.since_ms, now_ms), advice.or(attention)),
            Person::NeedsYou | Person::Stuck => {
                (elapsed_age(role.since_ms, now_ms), advice.or(attention))
            }
            Person::Failed => (
                elapsed_age(role.since_ms, now_ms),
                clean_single_line(role.failed.as_deref()),
            ),
            Person::Lost => (
                elapsed_age(role.since_ms, now_ms),
                attention.or_else(|| Some("terminal gone".into())),
            ),
            Person::Asks => (
                elapsed_age(role.since_ms, now_ms),
                clean_single_line(role.asks.as_deref()),
            ),
            Person::DirPrompt => (
                elapsed_age(role.since_ms, now_ms),
                advice
                    .or(attention)
                    .or_else(|| Some("director reviewing".into())),
            ),
            Person::Working => {
                let progress = role.progress.as_ref().map(|p| {
                    let mark = super::glyphs::progress_kind_glyph(p.kind);
                    if mark.is_empty() {
                        p.text.clone()
                    } else {
                        format!("{mark} {}", p.text)
                    }
                });
                (
                    elapsed_age(role.since_ms, now_ms),
                    clean_single_line(
                        progress
                            .as_deref()
                            .or_else(|| role.running.as_ref().map(|r| r.cmd.as_str()))
                            .or_else(|| role.doing.as_deref().filter(|d| *d != "idle")),
                    ),
                )
            }
            Person::Slot => (
                elapsed_age(role.since_ms, now_ms),
                clean_single_line(
                    role.doing
                        .as_deref()
                        .filter(|d| !d.is_empty() && *d != "waiting"),
                )
                .or_else(|| Some("waiting for a slot".into())),
            ),
            Person::Idle | Person::Ready => {
                let age = role
                    .idle_since_ms
                    .filter(|&since| since > 0 && now_ms.saturating_sub(since) >= IDLE_SHOWN_MS)
                    .map(|since| age_short(now_ms - since));
                let detail = clean_single_line(
                    role.doing
                        .as_deref()
                        .filter(|d| !d.is_empty() && *d != "idle"),
                );
                (age, detail)
            }
            Person::Standby | Person::Parked | Person::Resumable | Person::Closed => (None, None),
        };
        let word = if mark == Person::Slot && role.state == "paused" {
            "paused"
        } else {
            mark.word()
        };
        InlineState {
            mark,
            word,
            age,
            detail,
        }
    }
}

/// Semantic style of the inline state word (`USER` red pill, `dir` peach
/// on `surface0`, otherwise `mark.style`).
pub(super) fn inline_word_style(mark: Person, palette: &Palette) -> Style {
    match mark {
        Person::UserPrompt => Style::default()
            .fg(contrast_fg(palette))
            .bg(palette.red)
            .add_modifier(Modifier::BOLD),
        Person::DirPrompt => Style::default().fg(palette.peach).bg(palette.surface0),
        _ => mark.style(palette),
    }
}

/// Paint a strict 1-line role row:
/// `[focus] <glyph> <role_label>[ <priority>]  <state>[ <age>][ · <detail…>]`
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_role_row(
    buf: &mut Buffer,
    row: Rect,
    glyph_x: u16,
    content_x: u16,
    right_limit: u16,
    role: &RoleSummary,
    spin: usize,
    now_ms: u64,
    fallback_detail: Option<&str>,
    palette: &Palette,
) {
    if row.height == 0 {
        return;
    }
    let inline = Person::inline_state(role, now_ms);
    let mark = inline.mark;
    put_text(
        buf,
        glyph_x,
        row.y,
        1,
        mark.glyph(spin),
        mark.style(palette),
    );
    let content_w = right_limit.saturating_sub(content_x) as usize;
    if content_w == 0 {
        return;
    }

    let dim = matches!(
        mark,
        Person::Standby | Person::Parked | Person::Closed | Person::Resumable
    );
    let label = role_label(role);
    let flag = role.priority.and_then(PriorityMark::of);
    let detail = inline.detail.clone().or_else(|| {
        matches!(mark, Person::Idle | Person::Ready)
            .then(|| clean_single_line(fallback_detail.filter(|d| *d != "idle")))?
    });

    // Narrow rows switch `working` to `work` (< 24 cols total row).
    let mut word = if mark == Person::Working && row.width < 24 {
        "work"
    } else {
        inline.word
    };
    let mut age_part = inline.age.as_deref().map(|a| format!(" {a}"));
    let mut show_flag = flag.is_some();
    let base_gap = if content_w >= 28 && !show_flag {
        2usize
    } else {
        1usize
    };

    let state_len = |w: &str, a: Option<&str>| display_width(w) + a.map_or(0, display_width);
    if state_len(word, age_part.as_deref()) >= content_w {
        if mark == Person::Working {
            word = "work";
        }
        if state_len(word, age_part.as_deref()) >= content_w {
            age_part = None;
        }
    }

    let mut gap_w = base_gap;
    let label_w = display_width(&label);
    let flag_w = |show: bool| {
        if show {
            flag.map_or(0, |f| 1 + display_width(f.glyph()))
        } else {
            0
        }
    };
    let mut st_w = state_len(word, age_part.as_deref());
    let mut need = label_w + flag_w(show_flag) + gap_w + st_w;
    if need > content_w && mark == Person::Working && word != "work" {
        word = "work";
        st_w = state_len(word, age_part.as_deref());
        need = label_w + flag_w(show_flag) + gap_w + st_w;
    }
    if need > content_w && age_part.is_some() {
        age_part = None;
        st_w = state_len(word, None);
        need = label_w + flag_w(show_flag) + gap_w + st_w;
    }
    if need > content_w && gap_w > 1 {
        gap_w = 1;
        need = label_w + flag_w(show_flag) + gap_w + st_w;
    }
    if need > content_w && show_flag {
        show_flag = false;
    }

    let fw = flag_w(show_flag);
    let max_label = content_w.saturating_sub(fw + gap_w + st_w);
    let shown_label = truncate_end(&label, max_label);
    let shown_label_w = display_width(&shown_label);
    let name_fg = if dim { palette.overlay0 } else { palette.text };

    let mut x = content_x;
    let drawn = put_role_badged_text(
        buf,
        x,
        row.y,
        (shown_label_w as u16).min(right_limit.saturating_sub(x)),
        &shown_label,
        Style::default().fg(name_fg),
        palette,
    );
    x += drawn;

    if show_flag && let Some(flag) = flag {
        let fg_w = display_width(flag.glyph()) as u16;
        if x + 1 + fg_w <= right_limit {
            put_text(
                buf,
                x + 1,
                row.y,
                fg_w,
                flag.glyph(),
                Style::default().fg(flag.color(palette)),
            );
            x += 1 + fg_w;
        }
    }

    x = (x + gap_w as u16).min(right_limit);
    let word_w = (display_width(word) as u16).min(right_limit.saturating_sub(x));
    let shown_word = truncate_end(word, word_w as usize);
    put_text(
        buf,
        x,
        row.y,
        display_width(&shown_word) as u16,
        &shown_word,
        inline_word_style(mark, palette),
    );
    x += display_width(&shown_word) as u16;

    if let Some(age) = &age_part {
        let age_w = display_width(age) as u16;
        if x + age_w <= right_limit {
            let age_style = if mark == Person::DirPrompt {
                Style::default().fg(palette.peach)
            } else {
                mark.style(palette)
            };
            put_text(buf, x, row.y, age_w, age, age_style);
            x += age_w;
        }
    }

    let rem = right_limit.saturating_sub(x) as usize;
    if let Some(detail_text) = detail
        && rem >= 5
    {
        let cut = truncate_end(&detail_text, rem - 3);
        if !cut.is_empty() && (cut != "…" || detail_text.starts_with('…')) {
            let tail_fg = if matches!(mark, Person::Idle | Person::Ready) {
                palette.overlay0
            } else {
                palette.subtext0
            };
            put_text(
                buf,
                x,
                row.y,
                3,
                " · ",
                Style::default().fg(palette.overlay0),
            );
            put_text(
                buf,
                x + 3,
                row.y,
                display_width(&cut) as u16,
                &cut,
                Style::default().fg(tail_fg),
            );
        }
    }
}
