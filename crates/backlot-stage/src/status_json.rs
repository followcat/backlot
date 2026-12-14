//! The `status --json` default projection (S1-d).
//!
//! A whole `StudioState` is the ledger's full history — every target,
//! approval, queued and delivered message, closed attention, and
//! per-task record ever written. Its size grows with the ledger's
//! length (270–677 KB on real studios, the design v1 baseline), yet a
//! reader almost always wants the studio's *current* shape: the roles,
//! the tasks and their deliveries, the open attention and the pending
//! messages. [`slim`] keeps exactly that and drops pure bookkeeping
//! history, including each role's multi-note progress trail (the role's
//! latest `progress` note stays) and review findings nobody acts on any
//! more (see [`slim_task`]); every dropped field returns under
//! `status --json --full`.
//!
//! The projection works on the serialized value, never on
//! [`StudioState`]'s own serde: the ledger schema and every other
//! reader of the type stay byte-identical. Every dropped key is
//! `#[serde(default)]` on the type, so a panel that deserializes this
//! JSON back into `StudioState` still reads it whole.

use backlot_model::state::StudioState;

/// Top-level keys the default view drops — pure bookkeeping that grows
/// with ledger length and that no current reader of the default JSON
/// consumes.
const DROPPED_TOP: &[&str] = &[
    "targets",
    "approvals",
    "ask_answers",
    "recasts",
    "restarts",
    "corrections",
    "halts",
    "last_by_role",
    "role_stage_touch_seq",
    "outward_requests",
    "outward_completions",
    "design_history",
    "member_additions",
    "converted_from",
];

/// Per-task keys the default view drops: history of how a task got to
/// its state, not the state itself. `latest_supervision` and
/// `pending_supervision` stay — they say whether a task still waits on
/// an audit.
const DROPPED_TASK: &[&str] = &[
    "state_changes",
    "supervision_events",
    "audit_verdicts",
    "finding_reports",
    "disputed_audits",
];

/// Per-role keys the default view drops: the newest-note trail and the
/// crash-loop history grow with how long a role has run, while the
/// role's current shape — `progress` (its latest note), `live`,
/// `closed`, `actor`, `session_id` — stays. The trail returns under
/// `--full`.
const DROPPED_ROLE: &[&str] = &["recent_progress", "losses", "restarts"];

/// The default `status --json` value for one studio: the state with
/// bookkeeping history removed, `attention` narrowed to the open
/// entries and `messages` to the undelivered ones. `full` returns the
/// complete state unchanged (today's output).
pub fn slim(state: &StudioState, full: bool) -> serde_json::Value {
    let mut value = serde_json::to_value(state).unwrap_or(serde_json::Value::Null);
    if full {
        return value;
    }
    let Some(obj) = value.as_object_mut() else {
        return value;
    };
    for key in DROPPED_TOP {
        obj.remove(*key);
    }
    if let Some(serde_json::Value::Array(items)) = obj.get_mut("attention") {
        items.retain(|a| a.get("open").and_then(serde_json::Value::as_bool) == Some(true));
    }
    if let Some(serde_json::Value::Array(items)) = obj.get_mut("messages") {
        items.retain(|m| {
            m.get("delivered").and_then(serde_json::Value::as_bool) != Some(true)
                && m.get("dropped").and_then(serde_json::Value::as_bool) != Some(true)
        });
    }
    if let Some(serde_json::Value::Object(tasks)) = obj.get_mut("tasks") {
        for task in tasks.values_mut() {
            if let Some(t) = task.as_object_mut() {
                for key in DROPPED_TASK {
                    t.remove(*key);
                }
                slim_task(t);
            }
        }
    }
    if let Some(serde_json::Value::Object(roles)) = obj.get_mut("roles") {
        for role in roles.values_mut() {
            if let Some(r) = role.as_object_mut() {
                for key in DROPPED_ROLE {
                    r.remove(*key);
                }
            }
        }
    }
    value
}

/// Task statuses whose reviews are settled: nothing will be reworked.
const CLOSED_TASK: &[&str] = &["accepted", "abandoned"];

/// Trim a task's review history to what is still worked on. Review
/// findings were half of a long studio's default JSON (one task with six
/// rework rounds carried 49 KB), so:
/// - `reviews`: every review keeps its delivery and verdict. A review a
///   later one superseded drops its `conclusion` too; the newest keeps
///   its conclusion, and its `findings` only while the task is open. Left
///   out findings become `findings_count`.
/// - `latest_supervision`: a closed task's audit findings become
///   `findings_count`.
/// - `checked`: only the newest delivery's check runs stay.
fn slim_task(task: &mut serde_json::Map<String, serde_json::Value>) {
    let closed = task
        .get("status")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| CLOSED_TASK.contains(&s));
    if let Some(serde_json::Value::Array(reviews)) = task.get_mut("reviews") {
        let newest = reviews.len().checked_sub(1);
        for (i, review) in reviews.iter_mut().enumerate() {
            if Some(i) != newest {
                if let Some(r) = review.as_object_mut() {
                    r.remove("conclusion");
                }
                count_findings(review);
            } else if closed {
                count_findings(review);
            }
        }
    }
    if closed && let Some(sup) = task.get_mut("latest_supervision") {
        count_findings(sup);
    }
    if let Some(serde_json::Value::Array(runs)) = task.get_mut("checked") {
        let delivery =
            |r: &serde_json::Value| r.get("delivery").and_then(serde_json::Value::as_u64);
        if let Some(newest) = runs.iter().filter_map(delivery).max() {
            runs.retain(|r| delivery(r).is_none_or(|d| d == newest));
        }
    }
}

/// Replace a non-empty `findings` list with its `findings_count`.
fn count_findings(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let n = match obj.get("findings") {
        Some(serde_json::Value::Array(items)) if !items.is_empty() => items.len(),
        _ => return,
    };
    obj.remove("findings");
    obj.insert("findings_count".into(), n.into());
}
