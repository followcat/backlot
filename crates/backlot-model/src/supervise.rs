//! Supervisor Phase 2: Review (审片) types, selection predicate, and
//! evidence validation.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::event::ActorIdentity;
use crate::state::{DeliveryRecord, StudioState, Task};

/// Which deliveries trigger a supervisor audit after the director accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewMode {
    /// Every non-readonly / non-audit task delivery accepted under `[supervisor]`.
    #[default]
    All,
    /// Only tasks at `high` priority.
    High,
    /// Only tasks flagged via `task new --supervised` or `task supervise`.
    Requested,
    /// Disabled; supervisor consults stay active without automatic accept audits.
    Off,
}

impl ReviewMode {
    pub fn is_default(&self) -> bool {
        *self == Self::All
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::High => "high",
            Self::Requested => "requested",
            Self::Off => "off",
        }
    }
}

impl fmt::Display for ReviewMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ReviewMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "all" => Ok(Self::All),
            "high" => Ok(Self::High),
            "requested" => Ok(Self::Requested),
            "off" => Ok(Self::Off),
            _ => Err(format!(
                "invalid supervisor.review '{s}'; expected all, high, requested, or off"
            )),
        }
    }
}

/// Verdict delivered by a supervision audit actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditVerdict {
    Pass,
    ChangesRequested,
}

impl AuditVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::ChangesRequested => "changes-requested",
        }
    }

    pub fn parse_cli(s: &str) -> Option<Self> {
        match s {
            "pass" => Some(Self::Pass),
            "changes-requested" | "changes_requested" => Some(Self::ChangesRequested),
            _ => None,
        }
    }
}

impl fmt::Display for AuditVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Person decision on a director's dispute against a `changes-requested` audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisputeDecision {
    Uphold,
    Overrule,
}

impl DisputeDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Uphold => "uphold",
            Self::Overrule => "overrule",
        }
    }
}

impl fmt::Display for DisputeDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Concrete evidence required on blocking `changes-requested` audit findings:
/// a failing check/command with output, a reproduction, or a quoted
/// acceptance line paired with the violating code (or plain text summary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Evidence {
    Command { command: String, output: String },
    Check { check: String, output: String },
    Reproduction { reproduction: String },
    Acceptance { acceptance: String, code: String },
    Text(String),
}

impl Evidence {
    /// True when the evidence carries non-empty backing details.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Command { command, output } => {
                !command.trim().is_empty() && !output.trim().is_empty()
            }
            Self::Check { check, output } => !check.trim().is_empty() && !output.trim().is_empty(),
            Self::Reproduction { reproduction } => !reproduction.trim().is_empty(),
            Self::Acceptance { acceptance, code } => {
                !acceptance.trim().is_empty() && !code.trim().is_empty()
            }
            Self::Text(text) => !text.trim().is_empty(),
        }
    }

    /// One-line readable rendering for notices, reports, and dispute cards.
    pub fn display_line(&self) -> String {
        match self {
            Self::Command { command, output } => format!("{command} -> {output}"),
            Self::Check { check, output } => format!("check {check} -> {output}"),
            Self::Reproduction { reproduction } => format!("repro: {reproduction}"),
            Self::Acceptance { acceptance, code } => {
                format!("acceptance \"{acceptance}\" vs `{code}`")
            }
            Self::Text(text) => text.trim().to_string(),
        }
    }
}

/// Whether `actor` matches the supervisor's current identity (`sup`,
/// from [`StudioState::fixed_identity`]: its newest `role.recast`, else
/// the studio cast) for a `--readonly` audit cast.
pub fn matches_supervisor_readonly(sup: &ActorIdentity, actor: &ActorIdentity) -> bool {
    let sa = sup;
    actor.runner == sa.runner
        && actor.model == sa.model
        && actor.effort == sa.effort
        && actor.permission_profile == "readonly"
}

/// True when `delivery` was made under the supervisor's own identity
/// (take-over or supervisor-cast task), so the supervisor never audits its own work.
pub fn delivered_by_supervisor(
    sup: &ActorIdentity,
    task: &Task,
    delivery: &DeliveryRecord,
) -> bool {
    delivery.by == "supervisor"
        || delivery.candidate.as_deref() == Some("supervisor")
        || task
            .cast
            .as_ref()
            .is_some_and(|c| c.candidate == "supervisor")
        || crate::recast::same_identity(&delivery.actor, sup)
}

/// Whether an accepting director review of `(task, delivery)` triggers
/// supervisor audit under the active studio configuration.
pub fn should_supervise(state: &StudioState, task: &Task, delivery: &DeliveryRecord) -> bool {
    let Some(sup) = state
        .studio
        .as_ref()
        .and_then(|s| s.roles.supervisor.as_ref())
    else {
        return false;
    };
    let current = state.fixed_identity("supervisor").unwrap_or(sup.actor());
    if task.is_readonly_or_audit() || delivered_by_supervisor(current, task, delivery) {
        return false;
    }
    match sup.review {
        ReviewMode::All => true,
        ReviewMode::High => task.priority == crate::event::Priority::High,
        ReviewMode::Requested => task.supervised,
        ReviewMode::Off => false,
    }
}

/// Whether a newly recorded `task.reviewed` on `(task, delivery)` with `verdict`
/// must carry `supervised = true` under the pre-event `StudioState`.
pub fn review_should_supervise(
    state: &StudioState,
    task: &str,
    delivery: u32,
    verdict: crate::event::Verdict,
) -> bool {
    matches!(
        verdict,
        crate::event::Verdict::Accepted | crate::event::Verdict::PartiallyAccepted
    ) && state
        .tasks
        .get(task)
        .filter(|t| {
            t.status != crate::state::TaskStatus::AtCap
                && t.latest_supervision
                    .as_ref()
                    .is_none_or(|o| o.delivery != delivery)
        })
        .and_then(|t| {
            t.deliveries
                .iter()
                .find(|d| d.n == delivery)
                .map(|d| should_supervise(state, t, d))
        })
        .unwrap_or(false)
}
