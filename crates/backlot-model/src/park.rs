//! Studio parking: the pure ledger half of the idle-studio feature.
//! The stage owns screens, hook files and process handles; this module
//! owns the durable configuration, the events' payload types, and the
//! ledger-only obligations that mean a studio is not quiet.

use serde::{Deserialize, Serialize};

use crate::state::{StudioState, TaskStatus};

/// The `role.closed` reason a deliberately parked fixed seat carries.
pub const PARKED: &str = "parked";

/// Default seconds of quiet before the stage parks a studio (`[idle]`).
pub const DEFAULT_PARK_AFTER_S: u32 = 1800;
/// The shortest accepted non-zero automatic park delay.
pub const MIN_PARK_AFTER_S: u32 = 300;
/// The longest accepted automatic park delay.
pub const MAX_PARK_AFTER_S: u32 = 86400;

/// Serde default for ledgers written before `[idle]`.
pub fn default_park_after_s() -> u32 {
    DEFAULT_PARK_AFTER_S
}
/// How long a wake-on-tell seat must read idle after writing before it
/// closes again.
pub const PARK_WAKE_IDLE_MS: u64 = 300_000;

/// `0` disables automatic parking; a non-zero delay must be a real
/// quiet window, not a same-tick close.
pub fn validate_park_after_s(value: u32) -> bool {
    value == 0 || (MIN_PARK_AFTER_S..=MAX_PARK_AFTER_S).contains(&value)
}

/// The reduced active parked mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedRecord {
    pub seq: u64,
    pub by: String,
    pub since_ms: u64,
    /// The oldest activity timestamp the quiet window covered, when the
    /// automatic predicate measured one. Manual parks need no clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_since_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One park/unpark cycle, kept for metrics and audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkEpisode {
    pub parked_seq: u64,
    pub by: String,
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_since_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unparked_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unparked_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unparked_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unparked_cause: Option<String>,
}

/// One ledger-visible reason parking must refuse or wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkBlocker {
    pub detail: String,
}

impl ParkBlocker {
    fn new(detail: impl Into<String>) -> Self {
        ParkBlocker {
            detail: detail.into(),
        }
    }
}

/// The first actor key the ledger still wants, if any.
pub fn actor_wanted(state: &StudioState) -> Option<String> {
    state
        .tasks
        .values()
        .filter(|t| {
            t.cast.is_some()
                && !t.status.is_terminal()
                && t.status != TaskStatus::PendingSupervision
        })
        .map(|t| format!("actor-{}-c{}", t.id, t.casts.len()))
        .next()
}

/// The first message the stage would deliver now: the same set its
/// outbox sends (no `user` mail, no repo-note proposal, which waits for
/// its card), addressed to a role the studio keeps up. Mail for a role
/// that is not wanted, such as a decision for a closed writer or a
/// notice for an actor whose task is gone, waits for that role's next
/// start, and starting it is work that blocks or unparks on its own.
fn pending_message(state: &StudioState) -> Option<String> {
    let wanted = crate::wanted::wanted_roles(state);
    state
        .messages
        .iter()
        .find(|m| {
            !m.delivered
                && !m.dropped
                && m.to != "user"
                && m.purpose.as_deref() != Some("repo_note")
                && wanted.iter().any(|w| w.role == m.to)
        })
        .map(|m| format!("message {} for {}", m.seq, m.to))
}

/// The first role-owned next step, if any.
pub fn role_step(state: &StudioState) -> Option<String> {
    crate::steps::next_steps(state)
        .into_iter()
        .find(|s| s.owner != "user")
        .map(|s| format!("{} owed by {}", s.label, s.owner))
}

fn role_attention(state: &StudioState) -> Option<String> {
    state
        .attention
        .iter()
        .find(|a| {
            a.open && !matches!(a.role.as_str(), "user" | "stage" | "hollywood") && !a.needs_user
        })
        .map(|a| format!("{} attention for {}", a.reason, a.role))
}

/// Ledger obligations that prove a studio is not parkable. This does
/// not include live screen readings, hook activity, running checks or
/// in-memory outward executions — the stage adds those at the point it
/// evaluates the full predicate.
pub fn ledger_blockers(state: &StudioState) -> Vec<ParkBlocker> {
    if state.finished.is_some() || state.studio.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(actor) = actor_wanted(state) {
        out.push(ParkBlocker::new(format!("{actor} is wanted")));
    }
    if crate::wanted::writer_wanted(state) {
        out.push(ParkBlocker::new("writer is wanted"));
    }
    if let Some(consult) = crate::wanted::owed_consults(state).first() {
        out.push(ParkBlocker::new(format!(
            "supervisor owes an answer to consult {}",
            consult.seq
        )));
    }
    if let Some(message) = pending_message(state) {
        out.push(ParkBlocker::new(format!("{message} is undelivered")));
    }
    if let Some(step) = role_step(state) {
        out.push(ParkBlocker::new(step));
    }
    if let Some(attention) = role_attention(state) {
        out.push(ParkBlocker::new(format!("open {attention}")));
    }
    // Only a live role's `job:` line is running work; a closed role's
    // last line is history.
    if let Some((role, text)) = state
        .roles
        .iter()
        .filter(|(_, r)| r.live)
        .find_map(|(role, r)| {
            r.progress
                .as_ref()
                .filter(|p| crate::progress::is_job_progress(&p.text))
                .map(|p| (role, p.text.clone()))
        })
    {
        out.push(ParkBlocker::new(format!(
            "{role} has running work recorded: {text}"
        )));
    }
    out
}

/// The newest timestamp of ledger activity written by a role or the
/// person. Stage bookkeeping is deliberately excluded. This is the
/// ledger half of the quiet clock; hook evidence is added by the stage.
pub fn last_role_or_person_activity_ms(state: &StudioState) -> u64 {
    state
        .last_by_role
        .iter()
        .filter(|(role, _)| role.as_str() != "stage")
        .map(|(_, last)| last.ts_ms)
        .max()
        .unwrap_or(0)
}

/// Whether the fixed-seat runner supports session resume. The stage
/// additionally requires a recorded session id for the concrete seat.
pub fn resumable_runner(runner: &str) -> bool {
    crate::caps::get(runner).is_some_and(|c| !matches!(c.resume, crate::caps::Resume::None))
}
