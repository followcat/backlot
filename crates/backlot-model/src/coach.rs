//! Coaching model rules: signal names and append-time validation for
//! `message.queued { purpose: "coach", source_seq: Some(about) }`.

use crate::refusal::Refusal;
use crate::state::{RoleLifecycle, StudioState};

/// Allowed `--signal` values recorded on coach sends in Hollywood's ledger.
pub const COACH_SIGNALS: &[&str] = &[
    "unverified_delivery",
    "rework_spiral",
    "open_producer_ask",
    "other",
];

/// Returns `true` when `signal` is one of the allowed coach signal names.
pub fn is_valid_coach_signal(signal: &str) -> bool {
    COACH_SIGNALS.contains(&signal)
}

/// Validate a studio-ledger `message.queued` carrying `purpose = "coach"`.
pub(crate) fn validate_coach(
    state: &StudioState,
    to: &str,
    source_seq: Option<u64>,
) -> Result<(), Refusal> {
    if state.studio.is_none() {
        return Err(Refusal::NoStudio);
    }
    if state.finished.is_some() {
        return Err(Refusal::AlreadyFinished);
    }
    if state.coach_muted {
        return Err(Refusal::CoachMuted);
    }
    if !matches!(to, "producer" | "director" | "writer") {
        return Err(Refusal::InvalidCoach(format!(
            "coaching targets only 'producer', 'director' or 'writer', not '{to}'"
        )));
    }
    if state
        .roles
        .get(to)
        .is_some_and(|r| r.lifecycle() == RoleLifecycle::Closed)
    {
        return Err(Refusal::InvalidCoach(if to == "producer" {
            "role 'producer' is closed".into()
        } else {
            format!("role '{to}' is closed; coach the producer instead")
        }));
    }
    let Some(about) = source_seq else {
        return Err(Refusal::InvalidCoach(
            "a coach message requires an about seq".into(),
        ));
    };
    if !state.event_seqs.contains(&about) {
        return Err(Refusal::InvalidCoach(format!(
            "no event #{about} in this studio"
        )));
    }
    if state
        .messages
        .iter()
        .any(|m| m.purpose.as_deref() == Some("coach") && m.to == to && m.source_seq == Some(about))
    {
        return Err(Refusal::InvalidCoach(format!(
            "already coached '{to}' about #{about}"
        )));
    }
    Ok(())
}
