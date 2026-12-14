//! Stage-managed fresh-session context rotation.
//!
//! Runners without native compaction control (e.g. `devin`) accumulate
//! 150k–250k+ conversation histories on long-lived `director` and `producer`
//! seats, turning every idle wake past cache TTL into a full cold-input spike.
//! Similarly, a build actor entering repeated rework rounds (`delivery >= 3`)
//! on a bloated context compounds review churn and token waste.
//!
//! When such a role is cleanly idle (`Work::Waiting`, no in-flight send, no
//! open attention, within restart budget), this pass records a fresh
//! `role.restart` so `reconcile` flushes usage, stops the bloated terminal,
//! and launches a clean session.

use std::path::Path;

use backlot_model::caps::{self, RunnerCaps};
use backlot_model::compaction;
use backlot_model::event::EventKind;
use backlot_model::state::{Message, StudioState};
use backlot_model::summary::Work;

use crate::cli::Fail;
use crate::daemon::Stage;
use crate::usage_readers::{self, UsageRecord};

/// Default context-rotation ceiling for non-compacting fixed roles
/// (`director`/`producer`) when cast `[compaction]` sets no explicit value.
pub(crate) const DEFAULT_FIXED_ROTATE_TOKENS: u32 = 180_000;

/// Minimum context before an actor entering delivery 3+ (`deliveries.len() >= 2`)
/// gets an automatic fresh-session reset ahead of its queued rework notice.
pub(crate) const REWORK_REPEAT_CONTEXT_TOKENS: u64 = 120_000;

/// Cooldown between automatic fixed-role context rotations (30 minutes), so
/// a busy studio never thrashes restarts.
const FIXED_ROTATE_COOLDOWN_MS: u64 = 30 * 60_000;

fn mean_context(rec: &UsageRecord) -> Option<u64> {
    let calls = rec.llm_calls.filter(|&c| c > 0)?;
    let total = rec
        .input_tokens
        .saturating_add(rec.cache_read_tokens.unwrap_or(0))
        .saturating_add(rec.cache_write_tokens.unwrap_or(0));
    Some(total / calls)
}

/// Latest turn's mean per-call context tokens for `(role, session)`.
fn latest_session_mean_ctx(dir: &Path, role: &str, session: &str, runner: &str) -> Option<u64> {
    let mut records =
        usage_readers::stream_usage_file(&usage_readers::usage_path(dir, role), None)?;
    if runner == "pi" {
        records.extend(crate::usage_pi::read_role_pi_records(dir, role, None, ""));
    } else if runner == "omp" {
        records.extend(crate::usage_pi::read_role_omp_records(dir, role, None, ""));
    }
    records
        .into_iter()
        .filter(|r| r.session == session && r.llm_calls.is_some_and(|c| c > 0))
        .max_by_key(|r| r.ts_ms)
        .and_then(|r| mean_context(&r))
}

fn has_pending_mail(state: &StudioState, role: &str) -> bool {
    state.messages.iter().any(|m| {
        m.to == role && !m.delivered && !m.dropped && m.purpose.as_deref() != Some("repo_note")
    }) || state
        .reports
        .iter()
        .any(|rep| rep.to == role && !rep.delivered)
}

fn pending_rework_message<'a>(state: &'a StudioState, role: &str) -> Option<&'a Message> {
    state.messages.iter().rev().find(|m| {
        m.to == role
            && !m.delivered
            && !m.dropped
            && matches!(crate::notices::label(m), Some("rework" | "supervision"))
    })
}

fn append_restart(dir: &Path, role: String, reason: String) -> Result<bool, Fail> {
    match crate::act::record(
        dir,
        EventKind::RoleRestart {
            role,
            fresh: true,
            reason: Some(reason),
        },
    ) {
        Ok(_) => Ok(true),
        Err(Fail::Refused(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Inspect idle roles in a local studio and record `role.restart --fresh` when
/// context rotation or rework stop-loss triggers. Returns `true` when the
/// ledger changed and the caller must reload `StudioState`.
pub(crate) fn pass(
    stage: &Stage,
    studio: &str,
    dir: &Path,
    state: &StudioState,
    now_ms: u64,
) -> Result<bool, Fail> {
    let Some(cfg) = &state.studio else {
        return Ok(false);
    };
    if cfg.machine.is_some() || state.finished.is_some() || state.parked.is_some() {
        return Ok(false);
    }

    let mut pending: Vec<(String, String)> = Vec::new();
    for (role, r) in &state.roles {
        if !r.live || r.closed || r.restart.is_some() {
            continue;
        }
        let (Some(actor), Some(session)) = (r.actor.as_ref(), r.session_id.as_deref()) else {
            continue;
        };
        let pair = (studio.to_string(), role.clone());
        if stage.work.borrow().get(&pair).copied() != Some(Work::Waiting) {
            continue;
        }
        if stage.sending.borrow().contains_key(&pair) {
            continue;
        }
        if state.open_attention().any(|a| a.role == *role) {
            continue;
        }
        if !matches!(
            super::recover::restart_step(r, now_ms),
            super::recover::Restart::Go
        ) {
            continue;
        }
        let native_compact = caps::get(&actor.runner).is_some_and(RunnerCaps::supports_compaction);

        if matches!(role.as_str(), "director" | "producer") {
            if native_compact || has_pending_mail(state, role) {
                continue;
            }
            if r.restarts
                .iter()
                .any(|ts| now_ms.saturating_sub(*ts) < FIXED_ROTATE_COOLDOWN_MS)
            {
                continue;
            }
            let limit = u64::from(
                compaction::explicit_for_role(&cfg.compaction, role)
                    .unwrap_or(DEFAULT_FIXED_ROTATE_TOKENS),
            );
            let Some(ctx) = latest_session_mean_ctx(dir, role, session, &actor.runner) else {
                continue;
            };
            if ctx >= limit {
                pending.push((
                    role.clone(),
                    format!("context rotation ({}k >= {}k)", ctx / 1_000, limit / 1_000),
                ));
            }
            continue;
        }

        if let Some(task_id) = backlot_model::state::actor_task(role)
            && let Some(task) = state.tasks.get(task_id)
            && !task.is_readonly_or_audit()
            && let Some(rw) = pending_rework_message(state, role)
            && r.session_seq < rw.seq
        {
            let Some(ctx) = latest_session_mean_ctx(dir, role, session, &actor.runner) else {
                continue;
            };
            let non_compact_limit = u64::from(compaction::resolve_for_role(&cfg.compaction, role));
            let bloated_non_compact = !native_compact && ctx >= non_compact_limit;
            let repeated_rework = task.deliveries.len() >= 2 && ctx >= REWORK_REPEAT_CONTEXT_TOKENS;
            if bloated_non_compact || repeated_rework {
                pending.push((
                    role.clone(),
                    format!(
                        "rework context reset (d{}, {}k)",
                        task.deliveries.len() + 1,
                        ctx / 1_000
                    ),
                ));
            }
        }
    }

    let mut changed = false;
    for (role, reason) in pending {
        if append_restart(dir, role, reason)? {
            changed = true;
        }
    }
    Ok(changed)
}
