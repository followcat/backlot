//! Per-role token usage aggregation for metrics (AD-3).
//!
//! Input is numeric `usage.jsonl` data only. Unsupported or unreadable
//! runners remain missing, so their token fields serialize as null rather
//! than a fabricated zero.

use std::collections::{BTreeMap, BTreeSet};

use crate::event::{Event, EventKind};
use crate::state::{self, actor_task};

use super::{
    AggregateTokensMetrics, RoleUsageLine, StudioTokensMetrics, TokenPrice, TokenUsageBucket,
};

pub(super) fn runner_map(events: &[Event]) -> BTreeMap<(String, String), String> {
    let mut out = BTreeMap::new();
    for e in events {
        match &e.kind {
            EventKind::RoleStarted {
                role,
                actor: Some(actor),
                session_id: Some(session),
                ..
            }
            | EventKind::RoleResumed {
                role,
                actor: Some(actor),
                session_id: Some(session),
                ..
            } => {
                out.insert((role.clone(), session.clone()), actor.runner.clone());
            }
            _ => {}
        }
    }
    out
}

pub(super) fn runner_for(
    line: &RoleUsageLine,
    runners: &BTreeMap<(String, String), String>,
    state: &state::StudioState,
) -> Option<String> {
    runners
        .get(&(line.role.clone(), line.session.clone()))
        .cloned()
        .or_else(|| {
            state
                .roles
                .get(&line.role)
                .and_then(|r| r.actor.as_ref())
                .map(|a| a.runner.clone())
        })
}

pub(super) fn line_cost(
    line: &RoleUsageLine,
    runner: Option<String>,
    prices: &BTreeMap<String, TokenPrice>,
) -> Option<u64> {
    let key = format!("{}/{}", runner?, line.model);
    let price = prices.get(&key)?;
    // Values are USD per million tokens. Because one dollar is 1e6 micros,
    // the same number is micro-USD per token.
    let mut micros =
        line.input_tokens as f64 * price.input + line.output_tokens as f64 * price.output;
    if let Some(n) = line.cache_read_tokens.filter(|n| *n > 0) {
        micros += n as f64 * price.cache_read?;
    }
    if let Some(n) = line.cache_write_tokens.filter(|n| *n > 0) {
        micros += n as f64 * price.cache_write?;
    }
    (micros.is_finite() && micros >= 0.0).then(|| micros.round() as u64)
}

fn bucket_for<'a>(
    tokens: &'a mut StudioTokensMetrics,
    role: &str,
    state: &state::StudioState,
) -> Option<&'a mut TokenUsageBucket> {
    match role {
        "producer" => Some(&mut tokens.producer),
        "director" => Some(&mut tokens.director),
        "writer" => Some(&mut tokens.writer),
        "supervisor" => Some(&mut tokens.supervisor),
        other => {
            let task_id = actor_task(other)?;
            if state
                .tasks
                .get(task_id)
                .is_some_and(|t| t.is_readonly_or_audit())
            {
                Some(&mut tokens.audit_actor)
            } else {
                Some(&mut tokens.build_actor)
            }
        }
    }
}

fn add_missing_role(tokens: &mut StudioTokensMetrics, role: &str) {
    if tokens.roles.contains_key(role) {
        return;
    }
    tokens.roles.insert(
        role.to_string(),
        TokenUsageBucket {
            roles_missing: 1,
            ..Default::default()
        },
    );
}

/// Roles whose activity in the window means usage was expected, independent
/// of whether the runner has a `UserPromptSubmit` hook. Ledger lifecycle
/// events cover hookless runners; role-written ledger events cover active
/// roles whose usage files are unreadable or unsupported.
fn ledger_active_roles(
    events: &[Event],
    state: &state::StudioState,
    since_ms: Option<u64>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for event in events {
        if !super::in_window(event.ts_ms, since_ms) {
            continue;
        }
        match &event.kind {
            EventKind::RoleStarted { role, .. }
            | EventKind::RoleResumed { role, .. }
            | EventKind::RoleSession { role, .. } => {
                out.insert(role.clone());
            }
            _ => {}
        }
        if state.roles.contains_key(&event.by.role) {
            out.insert(event.by.role.clone());
        }
    }
    out
}

/// Compute per-role and role-bucket token metrics for one studio.
pub(super) fn compute_tokens(
    events: &[Event],
    usage: Option<&[RoleUsageLine]>,
    signals: Option<&[super::RoleSignalCounts]>,
    state: &state::StudioState,
    prices: &BTreeMap<String, TokenPrice>,
    since_ms: Option<u64>,
) -> Option<StudioTokensMetrics> {
    let lines = usage?;
    let mut out = StudioTokensMetrics::default();
    let runners = runner_map(events);

    for line in lines {
        if !super::in_window(line.ts_ms, since_ms) {
            continue;
        }
        let runner = runner_for(line, &runners, state);
        let cost = line_cost(line, runner, prices);
        out.roles.entry(line.role.clone()).or_default().add_usage(
            line.input_tokens,
            line.output_tokens,
            line.cache_read_tokens,
            line.cache_write_tokens,
            cost,
        );
    }

    let mut expected = ledger_active_roles(events, state, since_ms);
    if let Some(signals) = signals {
        for sig in signals {
            if sig.turns > 0 || sig.tool_calls > 0 || sig.activity > 0 {
                expected.insert(sig.role.clone());
            }
        }
    }
    for role in expected {
        add_missing_role(&mut out, &role);
    }

    // Fold each literal role exactly once into its bucket and the total.
    // This avoids double-counting a role with several turns while still
    // making unsupported or unreadable roles visible as missing/null.
    let roles: Vec<(String, TokenUsageBucket)> = out
        .roles
        .iter()
        .map(|(role, bucket)| (role.clone(), bucket.clone()))
        .collect();
    for (role, bucket) in roles {
        if let Some(dst) = bucket_for(&mut out, &role, state) {
            dst.merge(&bucket);
        }
        out.total.merge(&bucket);
    }
    Some(out)
}

fn merge_slot(dst: &mut TokenUsageBucket, src: &TokenUsageBucket) {
    dst.merge(src);
}

/// Pool token totals over studios with locally available usage files.
pub(super) fn aggregate_tokens(studios: &[super::StudioMetrics]) -> Option<AggregateTokensMetrics> {
    let mut available = 0usize;
    let mut unavailable = 0usize;
    let mut pooled = StudioTokensMetrics::default();
    for studio in studios {
        let Some(tokens) = &studio.tokens else {
            unavailable += 1;
            continue;
        };
        available += 1;
        merge_slot(&mut pooled.total, &tokens.total);
        merge_slot(&mut pooled.build_actor, &tokens.build_actor);
        merge_slot(&mut pooled.audit_actor, &tokens.audit_actor);
        merge_slot(&mut pooled.producer, &tokens.producer);
        merge_slot(&mut pooled.director, &tokens.director);
        merge_slot(&mut pooled.writer, &tokens.writer);
        merge_slot(&mut pooled.supervisor, &tokens.supervisor);
    }
    if available == 0 {
        return None;
    }
    Some(AggregateTokensMetrics {
        studios_available: available,
        studios_unavailable: unavailable,
        total: Some(pooled.total),
        build_actor: Some(pooled.build_actor),
        audit_actor: Some(pooled.audit_actor),
        producer: Some(pooled.producer),
        director: Some(pooled.director),
        writer: Some(pooled.writer),
        supervisor: Some(pooled.supervisor),
    })
}
