//! The shared glyph and colour vocabulary (interaction spec §1): one
//! glyph and one palette token per state on every surface — the lot
//! pill, the Hollywood frames, the studio dock and the sidebar cast.
//! Only single-width codepoints; only `working` animates.

use backlot_model::attention::AttentionClass;
use backlot_model::event::{PERMISSION_PROMPT, Priority, ProgressKind};
use backlot_model::state::TaskStatus;
use backlot_model::summary::{RoleSummary, Work};
use ratatui::style::{Color, Modifier, Style};

use crate::chrome::palette::Palette;

/// Spinner frames for a `working` mark (~8.3 fps at the 120 ms
/// tick). Every other state is static.
/// The client-wide animation quantum: spinners, queued cues and the
/// one-time opening card all advance on this ≤4 Hz clock.
pub(crate) const ANIMATION_TICK: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(test)]
static PANEL_SPIN_OVERRIDE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn set_panel_spin_override_ms(ms: u64) {
    PANEL_SPIN_OVERRIDE_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// The panel spinner interval. Tests can temporarily restore the
/// pre-round-2 cadence so the same harness can measure before/after.
pub(crate) fn panel_spin_interval() -> std::time::Duration {
    #[cfg(test)]
    {
        let override_ms = PANEL_SPIN_OVERRIDE_MS.load(std::sync::atomic::Ordering::Relaxed);
        if override_ms != 0 {
            return std::time::Duration::from_millis(override_ms);
        }
    }
    ANIMATION_TICK
}
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The lot pill's own mark — the studio header's pill uses it.
#[allow(dead_code)]
pub(crate) const LOT: &str = "✦";
/// The pill's all-clear dot and a live health mark.
#[allow(dead_code)]
pub(crate) const LIVE: &str = "●";
/// The selected row's left-edge bar.
pub(crate) const SELECTION_BAR: &str = "▌";
/// The mark the studio header and the dock put before the studio
/// whose terminal is currently focused (A7.2).
pub(crate) const FOCUSED_STUDIO: &str = "▸";

/// A person's state as the whole interaction layer shows it — the
/// same role reads the same on every surface (A11.1). Exactly one
/// state shows, in this priority: needs you, asks you, stuck,
/// working, waiting, ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Person {
    /// Actively producing — the only animated glyph (`⠋`..`⠏`,
    /// `◐` in static contexts).
    Working,
    /// Live and quiet — `○` `overlay1`, never green.
    Idle,
    /// Live, idle, nothing assigned — `○` `overlay1`.
    Ready,
    /// Wanted but held for a runner slot — `◌` `peach`.
    Slot,
    /// A prompt only the user may answer — `×` `red` `BOLD`.
    UserPrompt,
    /// A prompt the director answers — `×` `peach`.
    DirPrompt,
    /// A `needs_you` attention that is not a prompt — `×` `red`.
    NeedsYou,
    /// The role's unanswered `tell user` — `?` `peach`.
    Asks,
    /// Something wrong while the stage still retries — `!` `peach`.
    Stuck,
    /// A recorded `StopFailure` — `!` `red` `BOLD`.
    Failed,
    /// The terminal vanished — `!` `red` `BOLD`.
    Lost,
    /// Closed with a resumable session — `✓` `teal`.
    Resumable,
    /// Closed, nothing to reopen — `✓` `overlay0`.
    Closed,
    /// Closed because the studio is parked — dim `parked`, like standby.
    Parked,
    /// Fixed role cast on the studio but not started yet — blank `overlay0`.
    Standby,
}

impl Person {
    /// The open attention's class: the document's own field when the
    /// stage wrote one, else the shared rule over the reason.
    pub(crate) fn attention_class(role: &RoleSummary) -> Option<AttentionClass> {
        role.attention_class.or_else(|| {
            role.attention
                .as_deref()
                .map(|reason| AttentionClass::of(reason, role.attention_user))
        })
    }

    /// A role row → its glyph state. `closed`/`lost`/held override the
    /// sampled screen; a needs-you attention and an unanswered
    /// question then outrank a stuck one, a failure, and the sample.
    /// `info` attentions never decide a state.
    pub(crate) fn of(role: &RoleSummary) -> Person {
        match role.state.as_str() {
            "closed" => {
                return if role.resumable {
                    Person::Resumable
                } else {
                    Person::Closed
                };
            }
            "lost" => return Person::Lost,
            "waiting" | "paused" => return Person::Slot,
            "standby" => return Person::Standby,
            "parked" => return Person::Parked,
            _ => {}
        }
        if let Some(attention) = role.attention.as_deref() {
            match Self::attention_class(role) {
                Some(AttentionClass::Info) => {}
                Some(AttentionClass::NeedsYou) => {
                    let user_marked = role.attention_user || attention.ends_with("needs the user");
                    return if attention.starts_with(PERMISSION_PROMPT) {
                        let non_actor = role.task.is_none() && !role.role.starts_with("actor-");
                        if user_marked || non_actor {
                            Person::UserPrompt
                        } else {
                            Person::DirPrompt
                        }
                    } else if user_marked {
                        Person::UserPrompt
                    } else {
                        Person::NeedsYou
                    };
                }
                Some(AttentionClass::Stuck) => return Person::Stuck,
                None => {}
            }
        }
        if role.asks.is_some() {
            return Person::Asks;
        }
        if role.failed.is_some() {
            return Person::Failed;
        }
        match role.work {
            Some(Work::Working) => Person::Working,
            // A blocked screen with no attention row: the stage's own
            // rule — a non-actor's prompt is the user's (D9).
            Some(Work::Blocked) => {
                if role.task.is_some() || role.role.starts_with("actor-") {
                    Person::DirPrompt
                } else {
                    Person::UserPrompt
                }
            }
            _ if role.task.is_none() && role.doing.as_deref().is_none_or(|d| d == "idle") => {
                Person::Ready
            }
            _ => Person::Idle,
        }
    }

    /// The mark's symbol for spinner frame `spin`.
    pub(crate) fn glyph(self, spin: usize) -> &'static str {
        match self {
            Person::Working => SPINNER[spin % SPINNER.len()],
            Person::Idle | Person::Ready => "○",
            Person::Slot => "◌",
            Person::Standby => " ",
            Person::Parked => "◦",
            Person::UserPrompt | Person::DirPrompt => "×",
            Person::NeedsYou => "■",
            Person::Asks => "?",
            Person::Stuck | Person::Failed | Person::Lost => "!",
            Person::Resumable | Person::Closed => "✓",
        }
    }

    /// The glyph for a surface that never animates — `working` reads
    /// `◐` (the spec's static/reduced-motion form).
    pub(crate) fn still(self) -> &'static str {
        match self {
            Person::Working => "◐",
            _ => self.glyph(0),
        }
    }

    /// The mark's palette token.
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            Person::Working => palette.yellow,
            Person::Idle | Person::Ready => palette.overlay1,
            Person::Slot | Person::DirPrompt | Person::Asks | Person::Stuck => palette.peach,
            Person::UserPrompt | Person::NeedsYou | Person::Failed | Person::Lost => palette.red,
            Person::Resumable => palette.teal,
            Person::Closed | Person::Standby | Person::Parked => palette.overlay0,
        }
    }

    /// The mark's full style — `red` marks of a prompt or a failure
    /// are bold.
    pub(crate) fn style(self, palette: &Palette) -> Style {
        let style = Style::default().fg(self.color(palette));
        match self {
            Person::UserPrompt | Person::NeedsYou | Person::Failed | Person::Lost => {
                style.add_modifier(Modifier::BOLD)
            }
            _ => style,
        }
    }

    /// The state word for a role — unified [`Person::word`], except
    /// a live idle role that has sat at its prompt past `IDLE_SHOWN_MS`
    /// reads `idle <n>m`.
    #[allow(dead_code)]
    pub(crate) fn role_word(self, role: &RoleSummary, now_ms: u64) -> String {
        if matches!(self, Person::Idle | Person::Ready)
            && let Some(since) = role.idle_since_ms
            && now_ms.saturating_sub(since) >= backlot_model::summary::IDLE_SHOWN_MS
        {
            return format!("idle {}", backlot_model::event::age_short(now_ms - since));
        }
        self.word().to_string()
    }

    /// The short state word shared by Cast and Lot rows.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Person::Working => "working",
            Person::Idle | Person::Ready => "idle",
            Person::Slot => "queued",
            Person::UserPrompt => "USER",
            Person::DirPrompt => "dir",
            Person::NeedsYou => "needs you",
            Person::Asks => "asks",
            Person::Stuck => "stuck",
            Person::Failed => "failed",
            Person::Lost => "lost",
            Person::Resumable | Person::Closed => "closed",
            Person::Parked => "parked",
            Person::Standby => "standby",
        }
    }
}

pub(crate) use super::role_row::{RoleBadge, role_label};

/// The short model form for top headers and drawers: drop a
/// `<provider>/` prefix and a leading `claude-`, cut to at most 10
/// cells with `…`.
#[allow(dead_code)]
pub(crate) fn short_model(model: &str) -> String {
    let tail = model.rsplit('/').next().unwrap_or(model);
    crate::chrome::text::truncate_end(tail.strip_prefix("claude-").unwrap_or(tail), 10)
}

/// A task's glyph — defined and tested now, drawn from S2 on.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Task {
    /// `created` or waiting on an open dependency — `·` `overlay0`.
    Open,
    /// `running` — `◐` `yellow`.
    Running,
    /// `delivered`, awaiting check/review — `◈` `blue`.
    Review,
    /// `pending_supervision`, awaiting supervisor audit — `◈` `rose`.
    PendingSupervision,
    /// `accepted` clean — `✓` `green`.
    Accepted,
    /// `partially_accepted` — `✓` `teal`.
    Partial,
    /// `paused` — `=` `overlay1`.
    Paused,
    /// `blocked` — `×` `red`.
    Blocked,
    /// `at_cap` — `×` `peach`.
    AtCap,
    /// `abandoned`/`taken_over` — `-` `overlay0`.
    Abandoned,
}

#[allow(dead_code)]
impl Task {
    /// The ledger status → its glyph state.
    pub(crate) fn of(status: TaskStatus) -> Task {
        match status {
            TaskStatus::Created => Task::Open,
            TaskStatus::Running => Task::Running,
            TaskStatus::Delivered => Task::Review,
            TaskStatus::PendingSupervision => Task::PendingSupervision,
            TaskStatus::Accepted => Task::Accepted,
            TaskStatus::PartiallyAccepted => Task::Partial,
            TaskStatus::Paused => Task::Paused,
            TaskStatus::Blocked => Task::Blocked,
            TaskStatus::AtCap => Task::AtCap,
            TaskStatus::Abandoned | TaskStatus::TakenOver => Task::Abandoned,
        }
    }

    /// The task's symbol — never animated.
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Task::Open => "·",
            Task::Running => "◐",
            Task::Review | Task::PendingSupervision => "◈",
            Task::Accepted | Task::Partial => "✓",
            Task::Paused => "=",
            Task::Blocked | Task::AtCap => "×",
            Task::Abandoned => "-",
        }
    }

    /// The task's palette token.
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            Task::Open | Task::Abandoned => palette.overlay0,
            Task::Running => palette.yellow,
            Task::Review => palette.blue,
            Task::PendingSupervision => palette.rose,
            Task::Accepted => palette.green,
            Task::Partial => palette.teal,
            Task::Paused => palette.overlay1,
            Task::Blocked => palette.red,
            Task::AtCap => palette.peach,
        }
    }
}

/// A task's priority flag — `↑`/`↓` after its id, `normal` draws
/// nothing (D11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PriorityMark {
    High,
    Low,
}

impl PriorityMark {
    /// The priority's mark, or `None` for `normal`.
    pub(crate) fn of(priority: Priority) -> Option<PriorityMark> {
        match priority {
            Priority::High => Some(PriorityMark::High),
            Priority::Low => Some(PriorityMark::Low),
            Priority::Normal => None,
        }
    }

    /// The flag's symbol.
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            PriorityMark::High => "↑",
            PriorityMark::Low => "↓",
        }
    }

    /// The flag's palette token.
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            PriorityMark::High => palette.peach,
            PriorityMark::Low => palette.overlay0,
        }
    }
}

/// A machine + `backlot-stage` status mark (the health dot a frame or
/// header shows) — defined and tested now, drawn from S1/S2 on.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Health {
    /// Stage answering — `●` `green`.
    Live,
    /// The machine answers but the stage is down — `◌` `peach`.
    StageDown,
    /// No answer at all, or the ledger is broken — `×` `red`.
    Offline,
    /// Ready to finish or finished — `✓` `teal`.
    Ready,
}

#[allow(dead_code)]
impl Health {
    /// The mark's symbol.
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Health::Live => "●",
            Health::StageDown => "◌",
            Health::Offline => "×",
            Health::Ready => "✓",
        }
    }

    /// The mark's palette token.
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            Health::Live => palette.green,
            Health::StageDown => palette.peach,
            Health::Offline => palette.red,
            Health::Ready => palette.teal,
        }
    }
}

/// A progress note's kind mark: a plain note has none, a finding is
/// `◆`, a decision `■` and a milestone `▣` — squares, never circles.
pub(crate) fn progress_kind_glyph(kind: ProgressKind) -> &'static str {
    match kind {
        ProgressKind::Note => "",
        ProgressKind::Finding => "◆",
        ProgressKind::Decision => "■",
        ProgressKind::Milestone => "▣",
    }
}

/// A progress kind's palette token for its mark.
#[allow(dead_code)]
pub(crate) fn progress_kind_color(kind: ProgressKind, palette: &Palette) -> Color {
    match kind {
        ProgressKind::Note => palette.overlay0,
        ProgressKind::Finding => palette.blue,
        ProgressKind::Decision => palette.accent,
        ProgressKind::Milestone => palette.green,
    }
}

/// The contrast foreground for text on `panel_bg` / the urgent pill —
/// the reference's `panel_contrast_fg`.
#[allow(dead_code)]
pub(crate) fn contrast_fg(palette: &Palette) -> Color {
    match palette.panel_bg {
        Color::Reset => palette.surface_dim,
        color => color,
    }
}

/// Style for the 1-cell-padded current-studio capsule (` <id> ` / ` ▸ <id> `):
/// bold `palette.text` on `elevation.raised_row` for RGB themes, falling back
/// to bold + reverse on 16-color terminals where background fills drop.
pub(crate) fn studio_capsule_style(palette: &Palette) -> Style {
    let elev = palette.elevation();
    if elev.is_terminal_16 {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(palette.text)
            .bg(elev.raised_row)
            .add_modifier(Modifier::BOLD)
    }
}

/// The lot dock's sign for the studio the person is on (` ▸ <id> `): lit
/// like a marquee sign — bold text on the frame bulbs' warm `bulb_warm`, so
/// it reads apart from every other frame's plain title at a glance (the
/// raised-row capsule was too faint to find). The text takes whichever of
/// the theme's own background and text colours contrasts more with the bulb.
/// 16-color terminals, where background fills drop, reverse a `bulb_warm`
/// foreground instead.
pub(crate) fn studio_sign_style(palette: &Palette) -> Style {
    let elev = palette.elevation();
    if elev.is_terminal_16 {
        Style::default()
            .fg(elev.bulb_warm)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(sign_fg(palette, elev.bulb_warm))
            .bg(elev.bulb_warm)
            .add_modifier(Modifier::BOLD)
    }
}

/// The theme colour — its background or its text — that reads best on `bg`.
pub(crate) fn sign_fg(palette: &Palette, bg: Color) -> Color {
    let dark = contrast_fg(palette);
    let light = palette.text;
    match (luminance(bg), luminance(dark), luminance(light)) {
        (Some(b), Some(d), Some(l)) if contrast_ratio(b, l) > contrast_ratio(b, d) => light,
        _ => dark,
    }
}

/// WCAG relative luminance of an RGB colour; `None` for named colours.
pub(crate) fn luminance(color: Color) -> Option<f64> {
    let Color::Rgb(r, g, b) = color else {
        return None;
    };
    let channel = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b))
}

/// WCAG contrast ratio between two relative luminances.
pub(crate) fn contrast_ratio(a: f64, b: f64) -> f64 {
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// The selected-row style: `selection_bg` + `text` `BOLD`, or
/// `REVERSED` when the theme leaves `selection_bg` unset (terminal
/// theme).
pub(crate) fn selection(palette: &Palette) -> Style {
    if palette.selection_bg == Color::Reset {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default()
            .bg(palette.selection_bg)
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
#[path = "glyphs_tests.rs"]
mod tests;
