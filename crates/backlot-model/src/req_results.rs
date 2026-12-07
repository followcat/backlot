//! Typed result structs returned by person verb handlers (B1a).
//!
//! Both `plugin.backlot.res` ack payloads and CLI stdout formatters
//! construct and read these structs so the two paths stay aligned.

use serde::{Deserialize, Serialize};

use crate::event::{ActorIdentity, Priority, TaskStateChange};
use crate::hollywood::{CardAction, CardBase};

/// Result of `tell` (studio role message queued).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TellResult {
    pub studio: String,
    pub role: String,
    pub seq: u64,
    pub file: String,
}

/// Result of `tell-hollywood`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TellHollywoodResult {
    pub seq: u64,
    pub to: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marked_seen: Vec<u64>,
}

/// Result of `card-apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardApplyResult {
    pub id: String,
    pub seq: u64,
    pub outcome_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
    pub summary: String,
}

/// Result of `card-cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardCancelResult {
    pub id: String,
    pub seq: u64,
    pub outcome_seq: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Result of `hollywood withdraw <card> --reason <text>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardWithdrawResult {
    /// The card's `c<seq>` id.
    pub id: String,
    /// The card's own seq.
    pub seq: u64,
    /// The `card.withdrawn` event's seq.
    pub outcome_seq: u64,
    pub reason: String,
}

/// Old -> new actor identity pair for `recast` and `setup` cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<ActorIdentity>,
    pub new: ActorIdentity,
    pub old_label: String,
    pub new_label: String,
}

/// Draft details attached to a `studio-new` card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioNewDraft {
    pub studio: String,
    pub title: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_git: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members_plan: Vec<String>,
    pub cast_path: String,
    pub brief_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_error: Option<String>,
}

/// Structured result of `card-show`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardShowResult {
    pub id: String,
    pub seq: u64,
    pub state: String,
    pub action_label: String,
    pub action: CardAction,
    pub base: CardBase,
    pub why: String,
    pub by: String,
    pub ts_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_change: Option<IdentityChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio_new: Option<StudioNewDraft>,
    /// A `cast` card's draft diff against the live cast, when the card
    /// is proposed against a studio that exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_diff: Option<crate::cast::CastDiff>,
    /// The roles a cast or studio-new card carries, read from the
    /// card's own snapshot — `producer=claude/opus-5-5 …`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles_summary: Option<String>,
}

/// Result of `ask-acknowledge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskAcknowledgeResult {
    pub studio: String,
    pub role: String,
    pub target: u64,
    pub seq: u64,
}

/// Result of `attention-clear`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionClearResult {
    pub studio: String,
    pub target: u64,
    pub seq: u64,
    pub cleared_role: String,
    pub cleared_reason: String,
}

/// Result of `recast`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecastResult {
    pub studio: String,
    pub person: String,
    pub seq: u64,
    pub old: ActorIdentity,
    pub new: ActorIdentity,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Result of `restart` (studio role or `hollywood`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio: Option<String>,
    pub person: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_hollywood: bool,
}

/// Result of `close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseResult {
    pub studio: String,
    pub person: String,
    pub seq: u64,
}

/// Result of `reopen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReopenResult {
    pub studio: String,
    pub person: String,
    pub seq: u64,
}

/// Result of `task-priority`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPriorityResult {
    pub studio: String,
    pub task: String,
    pub seq: u64,
    pub level: Priority,
}

/// Result of `task-pause`, `task-resume`, or `task-abandon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStateResult {
    pub studio: String,
    pub task: String,
    pub seq: u64,
    pub state: TaskStateChange,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Result of `studio new` — the ledger line the CLI prints, or the
/// dry run's verdict. `seq`/`ask_seq` are `None` on a dry run;
/// `first_message` is the dry run's one-line restatement of `--ask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioNewResult {
    pub studio: String,
    pub title: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members_plan: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Result of `studio kind` — the `studio.kind` event the CLI prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioKindResult {
    pub studio: String,
    pub seq: u64,
    pub kind: crate::event::StudioKind,
}

/// Result of `studio finish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioFinishResult {
    pub studio: String,
    pub seq: u64,
    pub reason: String,
}

/// Result of `studio reopen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioReopenResult {
    pub studio: String,
    pub seq: u64,
    pub reason: String,
}

/// Result of `studio hold`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioHoldResult {
    pub studio: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of `studio unhold`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioUnholdResult {
    pub studio: String,
    pub seq: u64,
}

/// Result of `studio cast show`: the effective cast as a cast file
/// (`cast`), or the same settings structured (`settings`, when `--json`).
/// `cast` is always the printable form — the CLI prints `cast` verbatim
/// and the JSON flag only changes which one the caller asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioCastShowResult {
    pub studio: String,
    pub cast: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<crate::cast::CastSettings>,
}

/// Result of `studio cast set` — the same shape [`crate::cast::CastDiff`]
/// prints, with the settings event's seq (`None` on a dry run) and the
/// fixed roles carried out as `role.recast`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioCastSetResult {
    pub studio: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub diff: crate::cast::CastDiff,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recasts: Vec<(String, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A destructive commit that arrived without the dry run's token.
pub const ERR_NEEDS_REVIEW: &str = "confirm this from a dry run first";

/// A destructive commit whose fresh dry run differs from the reviewed
/// report.
pub const ERR_STALE_PLAN: &str = "the studio changed since you reviewed it; run it again";

/// A destructive verb's dry run: the report the person reviewed and
/// the token the commit must echo (`sha256` of the report's canonical
/// JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioPlan<T> {
    pub report: T,
    pub confirm_token: String,
}

/// Result of `hollywood-setup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HollywoodSetupResult {
    pub runner: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cast: Option<String>,
    pub action: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restarted: bool,
}

/// Result of `hollywood-switch` / `hollywood-switch-cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HollywoodSwitchResult {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::hollywood_summary::HandoffSummary>,
}

/// Result of `hollywood-switch-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HollywoodSwitchStatusResult {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::hollywood_summary::HandoffSummary>,
}

/// Result of `design-sign` (`backlot design sign`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignSignResult {
    pub studio: String,
    pub version: u32,
    pub round: u32,
    pub mode: crate::design::SignMode,
    pub doc_file: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activated_checks: Vec<String>,
}

/// Result of `design-start-round` (or `backlot design open`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignStartRoundResult {
    pub studio: String,
    pub version: u32,
    pub round: u32,
    pub doc_file: String,
    pub seq: u64,
}

/// Result of `skill.install` / `skill.uninstall`: the command's text
/// plus the refreshed machine-local status the stage republishes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResult {
    pub action: String,
    pub output: String,
    pub skill: crate::skill_summary::AgentSkillSummary,
}

/// Read-only viewer stdout carried over the server request queue.
/// `truncated` is true when the hub clipped the text to the result
/// byte cap; the text itself remains valid UTF-8 (and valid JSON for
/// JSON viewer requests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerTextResult {
    pub text: String,
    #[serde(default)]
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::ViewerTextResult;
    use crate::req_wire::parse_action_value;

    #[test]
    fn req_wire_read_only_viewer_actions_ignore_unknown_fields() {
        for (raw, kind) in [
            (
                json!({"kind": "hollywood-show", "seq": 7, "future": true}),
                "hollywood-show",
            ),
            (
                json!({"kind": "report-show", "studio": "acme-shop", "file": "reports/x.md", "future": 1}),
                "report-show",
            ),
            (
                json!({"kind": "records", "json": true, "all": true, "task_kind": "feature", "future": []}),
                "records",
            ),
        ] {
            let action = parse_action_value(&raw).unwrap_or_else(|e| panic!("{kind}: {e}"));
            let wire = serde_json::to_value(&action).unwrap();
            assert_eq!(wire["kind"], kind);
            if kind == "records" {
                assert_eq!(wire["task_kind"], "feature");
            }
        }

        let records = parse_action_value(&json!({"kind": "records", "future": true})).unwrap();
        let wire = serde_json::to_value(&records).unwrap();
        assert_eq!(wire["kind"], "records");
        assert!(wire.get("studio").is_none() || wire["studio"].is_null());
        assert_eq!(wire["json"], false);
        assert_eq!(wire["all"], false);
    }

    #[test]
    fn req_wire_viewer_text_result_ignores_unknown_fields() {
        let result: ViewerTextResult = serde_json::from_value(
            json!({"text": "hello", "truncated": true, "future": {"nested": true}}),
        )
        .unwrap();
        assert_eq!(result.text, "hello");
        assert!(result.truncated);

        let defaulted: ViewerTextResult =
            serde_json::from_value(json!({"text": "hello", "future": 1})).unwrap();
        assert!(!defaulted.truncated);
    }
}
