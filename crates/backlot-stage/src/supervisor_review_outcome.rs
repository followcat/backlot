//! Supervisor Phase 2 (审片) failure retries and skip completion when an
//! audit task is abandoned, fails twice, or `[supervisor]` leaves the cast.

use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::{
    CANNOT_RESUME, EventKind, NewEvent, SUPERVISION_SKIPPED, TaskStateChange,
};
use backlot_model::state::{StudioState, Task, TaskStatus};

use crate::cli::Fail;
use crate::store::{self, Pending};

/// Whether an open attention on the audit actor means the audit failed.
/// `session id not found` counts only on a hub studio: session discovery
/// reads the hub's own runner stores, so every role of a machine studio
/// raises it a minute after it starts, however well its audit is going.
fn is_audit_failure_attention(live: &StudioState, reason: &str) -> bool {
    if reason == crate::watch::SESSION_NOT_FOUND {
        return live.studio.as_ref().is_none_or(|s| s.machine.is_none());
    }
    reason == crate::ratelimit::AGENT_ERROR
        || reason == crate::connerr::CONNECTION_ERROR
        || reason == crate::handoff_term::AUTH_ERROR
        || reason == crate::reasons::LAUNCH_REFUSED
        || reason == CANNOT_RESUME
        || reason == crate::watch::TRUST_REFUSED
        || reason == crate::runners::RUNNER_NOT_SUPPORTED
        || reason == crate::runners::PROFILE_NOT_SUPPORTED
        || reason == crate::runners::CONFIG_MALFORMED
        || reason == crate::runners::cline::MODEL_NOT_SUPPORTED
        || reason == crate::runners::cline::EFFORT_NOT_SUPPORTED
        || reason == crate::runners::cursor::CURSOR_DIR_OPEN
        || reason.ends_with(" prep failed")
}

fn audit_actor_role(audit_task: &Task) -> Option<String> {
    if audit_task.casts.is_empty() {
        return None;
    }
    Some(format!(
        "actor-{}-c{}",
        audit_task.id,
        audit_task.casts.len()
    ))
}

fn clear_audit_failure_attentions(
    live: &StudioState,
    audit_task: &Task,
    clear_reason: &str,
    out: &mut Vec<Pending>,
) {
    let Some(role) = audit_actor_role(audit_task) else {
        return;
    };
    for a in &live.attention {
        if a.open && a.role == role && is_audit_failure_attention(live, &a.reason) {
            out.push(Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::AttentionCleared {
                        target: a.seq,
                        reason: Some(clear_reason.to_string()),
                    },
                ),
                files: Vec::new(),
            });
        }
    }
}

fn push_skip_events(
    out: &mut Vec<Pending>,
    target_id: &str,
    delivery: u32,
    audit_ref: String,
    attention_detail: String,
    skip_reason: String,
) {
    out.push(Pending {
        event: NewEvent::new(
            EventBy::role("stage"),
            EventKind::AttentionRaised {
                role: "director".into(),
                reason: SUPERVISION_SKIPPED.into(),
                detail: attention_detail,
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        ),
        files: Vec::new(),
    });
    out.push(Pending {
        event: NewEvent::new(
            EventBy::role("stage"),
            EventKind::SupervisionSkipped {
                task: target_id.to_string(),
                delivery,
                audit_task: Some(audit_ref),
                reason: skip_reason,
            },
        ),
        files: Vec::new(),
    });
}

/// Complete supervision with `supervision.skipped` if `[supervisor]` was removed
/// from the studio cast while an accept was waiting on an audit.
pub(super) fn skip_removed_supervisor(dir: &Path, target_id: &str) -> Result<bool, Fail> {
    let target_owned = target_id.to_string();
    let mut keep = None;
    let events = store::append_many(dir, |live, first_seq| {
        if live
            .studio
            .as_ref()
            .and_then(|s| s.roles.supervisor.as_ref())
            .is_some()
        {
            return Ok(Vec::new());
        }
        let Some(bt) = live.tasks.get(&target_owned) else {
            return Ok(Vec::new());
        };
        let Some(pending) = bt.pending_supervision.as_ref() else {
            return Ok(Vec::new());
        };
        if bt.status != TaskStatus::PendingSupervision {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut audit_ref = format!("no-audit-{}", bt.id);
        if let Some(audit_id) = &pending.audit_task
            && let Some(at) = live.tasks.get(audit_id)
        {
            audit_ref = audit_id.clone();
            clear_audit_failure_attentions(live, at, "supervisor removed from cast", &mut out);
            if !at.status.is_terminal() {
                out.push(Pending {
                    event: NewEvent::new(
                        EventBy::role("stage"),
                        EventKind::TaskState {
                            task: audit_id.clone(),
                            state: TaskStateChange::Abandoned,
                            reason: "supervisor removed from studio cast".into(),
                        },
                    ),
                    files: Vec::new(),
                });
            }
        }
        let bt_id = bt.id.clone();
        let delivery = pending.delivery;
        let review_seq = pending.review_seq;
        push_skip_events(
            &mut out,
            &bt_id,
            delivery,
            audit_ref,
            format!(
                "supervisor removed from cast while '{bt_id}' awaited audit; director review stands"
            ),
            "supervisor removed from studio cast".into(),
        );
        let items = crate::follow_up_spawn::director_items(bt, review_seq);
        let create_seq = first_seq + out.len() as u64;
        crate::follow_up_spawn::spawn(&mut keep, &mut out, live, bt, items, create_seq)?;
        Ok(out)
    })
    .map_err(Fail::from)?;

    Ok(!events.is_empty())
}

/// Complete supervision with `supervision.skipped` if its audit task ended
/// via `abandoned` or `taken_over`.
pub(super) fn skip_abandoned_audit(
    dir: &Path,
    target_id: &str,
    audit_id: &str,
) -> Result<bool, Fail> {
    let target_owned = target_id.to_string();
    let audit_owned = audit_id.to_string();
    let mut keep = None;
    let events = store::append_many(dir, |live, first_seq| {
        let Some(bt) = live.tasks.get(&target_owned) else {
            return Ok(Vec::new());
        };
        let Some(pending) = bt.pending_supervision.as_ref() else {
            return Ok(Vec::new());
        };
        if bt.status != TaskStatus::PendingSupervision
            || pending.audit_task.as_deref() != Some(audit_owned.as_str())
        {
            return Ok(Vec::new());
        }
        let Some(at) = live.tasks.get(&audit_owned) else {
            return Ok(Vec::new());
        };
        if !matches!(at.status, TaskStatus::Abandoned | TaskStatus::TakenOver) {
            return Ok(Vec::new());
        }
        let why = at
            .state_changes
            .last()
            .map(|c| c.reason.as_str())
            .filter(|r| !r.is_empty())
            .unwrap_or("audit ended without verdict");
        let status_label = backlot_model::hollywood::status_str(at.status);
        let reason_text = format!("audit {audit_owned} {status_label}: {why}");
        let mut out = Vec::new();
        let bt_id = bt.id.clone();
        let delivery = pending.delivery;
        let review_seq = pending.review_seq;
        push_skip_events(
            &mut out,
            &bt_id,
            delivery,
            audit_owned.clone(),
            format!(
                "supervision audit '{audit_owned}' for '{bt_id}' skipped ({status_label}); original accept stands"
            ),
            reason_text,
        );
        let items = crate::follow_up_spawn::director_items(bt, review_seq);
        let create_seq = first_seq + out.len() as u64;
        crate::follow_up_spawn::spawn(&mut keep, &mut out, live, bt, items, create_seq)?;
        Ok(out)
    })
    .map_err(Fail::from)?;

    Ok(!events.is_empty())
}

/// Retry once with a fresh readonly `supervisor` cast when an audit task is
/// blocked or hits a terminal/runner failure; abandon & skip on second failure.
pub(super) fn handle_audit_failure(
    dir: &Path,
    target_id: &str,
    audit_id: &str,
) -> Result<bool, Fail> {
    let target_owned = target_id.to_string();
    let audit_owned = audit_id.to_string();
    let mut keep = None;
    let events = store::append_many(dir, |live, first_seq| {
        let Some(sup) = live.studio.as_ref().and_then(|s| s.roles.supervisor.as_ref()) else {
            return Ok(Vec::new());
        };
        let Some(bt) = live.tasks.get(&target_owned) else {
            return Ok(Vec::new());
        };
        let Some(pending) = bt.pending_supervision.as_ref() else {
            return Ok(Vec::new());
        };
        if bt.status != TaskStatus::PendingSupervision
            || pending.audit_task.as_deref() != Some(audit_owned.as_str())
        {
            return Ok(Vec::new());
        }
        let Some(at) = live.tasks.get(&audit_owned) else {
            return Ok(Vec::new());
        };
        if at.status.is_terminal() {
            return Ok(Vec::new());
        }
        let role = audit_actor_role(at);
        let failure_attns: Vec<String> = role
            .as_deref()
            .map(|r| {
                live.attention
                    .iter()
                    .filter(|a| a.open && a.role == r && is_audit_failure_attention(live, &a.reason))
                    .map(|a| a.reason.clone())
                    .collect()
            })
            .unwrap_or_default();
        let blocked = at.status == TaskStatus::Blocked;
        if !blocked && failure_attns.is_empty() {
            return Ok(Vec::new());
        }
        let reason_text = failure_attns
            .first()
            .cloned()
            .unwrap_or_else(|| "audit task blocked".into());

        let mut out = Vec::new();
        let clear_msg = if pending.audit_failures == 0 {
            "retrying supervision audit with fresh session"
        } else {
            "abandoning supervision audit after second failure"
        };
        clear_audit_failure_attentions(live, at, clear_msg, &mut out);

        if pending.audit_failures == 0 {
            if blocked {
                out.push(Pending {
                    event: NewEvent::new(
                        EventBy::role("stage"),
                        EventKind::TaskState {
                            task: audit_owned.clone(),
                            state: TaskStateChange::Resumed,
                            reason: "retry supervision audit after failure".into(),
                        },
                    ),
                    files: Vec::new(),
                });
            }
            let sup_actor = crate::supervisor_review::audit_actor(live, sup.actor());
            out.push(Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::TaskCast {
                        task: audit_owned.clone(),
                        candidate: "supervisor".into(),
                        actor: sup_actor,
                        reason: "retry supervision audit after failure".into(),
                        tier_override: false,
                        priority: at.cast.as_ref().and_then(|c| c.priority),
                    },
                ),
                files: Vec::new(),
            });
            out.push(Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::SupervisionRetry {
                        task: bt.id.clone(),
                        delivery: pending.delivery,
                        audit_task: audit_owned.clone(),
                        reason: reason_text,
                    },
                ),
                files: Vec::new(),
            });
        } else {
            out.push(Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::TaskState {
                        task: audit_owned.clone(),
                        state: TaskStateChange::Abandoned,
                        reason: format!("supervision audit failed twice ({reason_text})"),
                    },
                ),
                files: Vec::new(),
            });
            let bt_id = bt.id.clone();
            let delivery = pending.delivery;
            let review_seq = pending.review_seq;
            push_skip_events(
                &mut out,
                &bt_id,
                delivery,
                audit_owned.clone(),
                format!(
                    "supervision audit '{audit_owned}' for '{bt_id}' failed twice ({reason_text}); original accept stands"
                ),
                format!("supervision audit failed twice: {reason_text}"),
            );
            let items = crate::follow_up_spawn::director_items(bt, review_seq);
            let create_seq = first_seq + out.len() as u64;
            crate::follow_up_spawn::spawn(&mut keep, &mut out, live, bt, items, create_seq)?;
        }
        Ok(out)
    })
    .map_err(Fail::from)?;

    Ok(!events.is_empty())
}
