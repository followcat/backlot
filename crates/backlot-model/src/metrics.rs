//! Read-only studio metrics and rate/percentile calculations over ledgers.
//!
//! Pure functions only: callers load events and pass wall-clock `now_ms`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::event::{EventKind, Verdict};
use crate::hollywood;
use crate::state::{self, TaskStatus, actor_task};

#[path = "metrics_design.rs"]
mod design_metrics;
#[path = "metrics_detail.rs"]
mod detail;
#[path = "metrics_digest.rs"]
pub mod digest;
#[path = "metrics_digest_types.rs"]
mod digest_types;
#[path = "metrics_scorecard.rs"]
pub mod scorecard;
#[path = "metrics_supervision.rs"]
mod supervision;
#[path = "metrics_timing.rs"]
mod timing;
#[path = "metrics_token_types.rs"]
mod token_types;
#[path = "metrics_tokens.rs"]
mod tokens;
#[path = "metrics_types.rs"]
mod types;
#[path = "metrics_wakes.rs"]
mod wakes;

pub use design_metrics::DesignMetrics;
pub use supervision::SupervisionMetrics;

pub use scorecard::{
    CostMetrics, DefectMetrics, EvidenceTimingMetrics, FirstPassMetrics, InterventionMetrics,
    RefusalPromptMetrics, SCORECARD_SCHEMA_VERSION, Scorecard, ScorecardInput, compute_scorecard,
};

pub use detail::is_209_probe;
pub use digest::{compute_digest, extract_design_refs};
pub use digest_types::{
    BlockedTaskItem, CoverageCheck, CoverageRow, DIGEST_SCHEMA_VERSION, DeliveredItem, DigestInput,
    DigestRateLimitState, DigestReport, FinishItem, OpenAskItem, OpenAttentionItem,
    RateLimitOpenItem, ReturnedItem, StudioDigest, StudioDigestInput, WaitingOnUser,
};
pub use token_types::{
    AggregateTokensMetrics, RoleUsageLine, StudioTokensMetrics, TokenPrice, TokenUsageBucket,
};
pub use types::{
    AcceptedTasksEconomy, AggregateCallsMetrics, AggregateMetrics, AggregateTimingMetrics,
    ApprovalMetrics, AttentionByClass, AttentionClassBucket, AttentionMetrics, BuildActorTaskCalls,
    CallTurnCounts, ChecksCounts, ContinuityMetrics, CountOpenMs, EconomyStageSummary,
    FindingsMetrics, HaltMetrics, HollywoodMetrics, METRICS_SCHEMA_VERSION, MetricDist,
    MetricsInput, MetricsReport, QualityMetrics, RateLimitedMetrics, RefusedMetrics,
    RefusedRuleCounts, RoleSignalCounts, StudioCallsMetrics, StudioChecksMetrics,
    StudioEventsInput, StudioMetrics, StudioTimingMetrics, StudioWakesMetrics,
};
pub use wakes::{WakeReason, WakeReasonBucket};

/// Classification of one line in a role's `signals.jsonl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalKind {
    /// One tool invocation (`PreToolUse` or cursor's `beforeShellExecution`).
    ToolCall,
    /// One prompt turn (`UserPromptSubmit`; for agy only the first model
    /// call after a message, `invocation` 0).
    Turn,
    /// One extra model call inside an active agy turn (`UserPromptSubmit`
    /// with `invocation` above 0).
    LlmStep,
}

/// Fine-grained sample classification retained for wake attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalSampleKind {
    LlmCall,
    ToolCall { is_status: bool },
    Turn,
}

/// One in-window or full-history role signal sample extracted by the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleSignalSample {
    pub ts_ms: u64,
    pub kind: SignalSampleKind,
}

#[derive(Deserialize)]
struct ToolInputCmd<'a> {
    #[serde(borrow, default)]
    command: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct SignalLine<'a> {
    #[serde(default)]
    ts_ms: u64,
    #[serde(borrow, default)]
    event: Cow<'a, str>,
    /// agy's `invocationNum`: 0 for the first model call after a
    /// message, then one more per call in the same turn.
    #[serde(default)]
    invocation: Option<u64>,
    #[serde(default)]
    is_status: bool,
    /// `pi-signals.jsonl` logs `tool_input.command` without pre-setting
    /// `is_status`; infer `backlot status` calls when `is_status` is absent.
    #[serde(default)]
    tool_input: Option<ToolInputCmd<'a>>,
}

fn command_is_backlot_status(cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace().peekable();
    while let Some(tok) = tokens.peek() {
        if tok.contains('=') && !tok.starts_with('-') {
            tokens.next();
        } else {
            break;
        }
    }
    let Some(prog) = tokens.next() else {
        return false;
    };
    if prog.rsplit(['/', '\\']).next() != Some("backlot") {
        return false;
    }
    while let Some(arg) = tokens.next() {
        if arg == "status" {
            return true;
        }
        if matches!(arg, "--studio" | "--session" | "--state-dir" | "-s") {
            let _ = tokens.next();
        } else if !arg.starts_with('-') {
            return false;
        }
    }
    false
}

fn parse_signal_line(line: &str, since_ms: Option<u64>) -> Option<SignalLine<'_>> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: SignalLine<'_> = serde_json::from_str(trimmed).ok()?;
    in_window(parsed.ts_ms, since_ms).then_some(parsed)
}

/// Parse one line from `signals.jsonl` into a [`RoleSignalSample`], retaining
/// agy extra LLM steps (`invocation` > 0) and tool `is_status` hints.
pub fn parse_signal_sample(line: &str, since_ms: Option<u64>) -> Option<RoleSignalSample> {
    let parsed = parse_signal_line(line, since_ms)?;
    let kind = match parsed.event.as_ref() {
        "PreToolUse" | "beforeShellExecution" => SignalSampleKind::ToolCall {
            is_status: parsed.is_status
                || parsed
                    .tool_input
                    .as_ref()
                    .and_then(|ti| ti.command.as_deref())
                    .is_some_and(command_is_backlot_status),
        },
        "UserPromptSubmit" if parsed.invocation.is_none_or(|n| n == 0) => SignalSampleKind::Turn,
        "UserPromptSubmit" => SignalSampleKind::LlmCall,
        _ => return None,
    };
    Some(RoleSignalSample {
        ts_ms: parsed.ts_ms,
        kind,
    })
}

/// Classify a single `signals.jsonl` line within `since_ms`. Ignores
/// `PermitAutoAllow`, `Stop` (agy writes two per turn), blank lines, and
/// malformed trailing lines. Maps agy's later model calls within one turn
/// (`invocation` above 0) to [`SignalKind::LlmStep`].
pub fn classify_signal_line(line: &str, since_ms: Option<u64>) -> Option<SignalKind> {
    Some(match parse_signal_sample(line, since_ms)?.kind {
        SignalSampleKind::ToolCall { .. } => SignalKind::ToolCall,
        SignalSampleKind::Turn => SignalKind::Turn,
        SignalSampleKind::LlmCall => SignalKind::LlmStep,
    })
}

/// Whether a line is any parseable in-window hook activity. This is wider
/// than call/turn counting so runners without `UserPromptSubmit` still
/// prove that a role was active and therefore expected to report usage.
pub fn classify_signal_activity(line: &str, since_ms: Option<u64>) -> bool {
    parse_signal_line(line, since_ms).is_some_and(|parsed| !parsed.event.is_empty())
}

fn add_counts(dst: &mut CallTurnCounts, tool_calls: usize, turns: usize) {
    dst.tool_calls += tool_calls;
    dst.turns += turns;
}

fn summarize_task_calls(samples: &[u64]) -> BuildActorTaskCalls {
    BuildActorTaskCalls {
        samples: samples.len(),
        p50: timing::percentile_ms(samples, 0.50),
        p90: timing::percentile_ms(samples, 0.90),
        max: samples.iter().copied().max(),
    }
}

fn compute_studio_calls(
    signals: Option<&[RoleSignalCounts]>,
    state: &state::StudioState,
    since_ms: Option<u64>,
) -> (Option<StudioCallsMetrics>, Vec<u64>) {
    let Some(role_counts) = signals else {
        return (None, Vec::new());
    };
    let mut out = StudioCallsMetrics::default();
    let mut by_task: BTreeMap<&str, u64> = BTreeMap::new();
    for entry in role_counts {
        match entry.role.as_str() {
            "producer" => add_counts(&mut out.producer, entry.tool_calls, entry.turns),
            "director" => add_counts(&mut out.director, entry.tool_calls, entry.turns),
            "writer" => add_counts(&mut out.writer, entry.tool_calls, entry.turns),
            "supervisor" => add_counts(&mut out.supervisor, entry.tool_calls, entry.turns),
            other => {
                let Some(task_id) = actor_task(other) else {
                    continue;
                };
                if state
                    .tasks
                    .get(task_id)
                    .is_some_and(|t| t.is_readonly_or_audit())
                {
                    add_counts(&mut out.audit_actor, entry.tool_calls, entry.turns);
                } else {
                    add_counts(&mut out.build_actor, entry.tool_calls, entry.turns);
                    *by_task.entry(task_id).or_default() += entry.tool_calls as u64;
                }
            }
        }
        add_counts(&mut out.total, entry.tool_calls, entry.turns);
    }

    let mut task_samples = Vec::new();
    for t in state.tasks.values() {
        if t.status == TaskStatus::Accepted
            && !t.is_readonly_or_audit()
            && t.closed_ts_ms.is_some_and(|ts| in_window(ts, since_ms))
            && let Some(&calls) = by_task.get(t.id.as_str())
        {
            task_samples.push(calls);
        }
    }
    out.build_actor_per_accepted_task = summarize_task_calls(&task_samples);
    (Some(out), task_samples)
}

/// Check whether `ts_ms` falls at or after `since_ms`.
pub(crate) fn in_window(ts_ms: u64, since_ms: Option<u64>) -> bool {
    since_ms.is_none_or(|cutoff| ts_ms >= cutoff)
}

/// Safe `num / den` returning `None` on zero denominator.
pub(crate) fn ratio(num: usize, den: usize) -> Option<f64> {
    (den > 0).then(|| num as f64 / den as f64)
}

fn compute_studio(
    input: &StudioEventsInput,
    hstate: &hollywood::HollywoodState,
    since_ms: Option<u64>,
    now_ms: u64,
    superseded_seqs: &[u64],
    prices: &BTreeMap<String, TokenPrice>,
    signal_samples: Option<&BTreeMap<String, Vec<RoleSignalSample>>>,
) -> (
    StudioMetrics,
    timing::StudioTimingSamples,
    Option<Vec<wakes::TaskLifecycleEconomy>>,
) {
    let state = state::replay(&input.events);
    let supervision = supervision::compute_supervision(&input.events, &state, since_ms);
    let design = design_metrics::compute_design(&input.events, &state, since_ms, superseded_seqs);
    let unknown_events = input
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Unknown { .. }))
        .count();
    let events_total = input.events.len().saturating_sub(unknown_events);
    let events_in_window = input
        .events
        .iter()
        .filter(|e| !matches!(e.kind, EventKind::Unknown { .. }) && in_window(e.ts_ms, since_ms))
        .count();

    let first_dispatches = timing::first_dispatch_by_req_version(&state, &input.events);
    let mut quality = QualityMetrics::default();
    let configured_checks = state.studio.as_ref().map_or(0, |s| s.checks.len());
    let mut checks = StudioChecksMetrics {
        configured: configured_checks > 0,
        configured_checks,
        ..Default::default()
    };
    let mut findings = FindingsMetrics::default();

    for t in state.tasks.values() {
        if in_window(t.created_ts_ms, since_ms) {
            quality.created_tasks += 1;
            if first_dispatches
                .get(&t.requirement_version)
                .is_some_and(|&dseq| t.created_seq < dseq)
            {
                quality.early_tasks += 1;
            }
        }
        if let Some(d1) = t.deliveries.first()
            && in_window(d1.ts_ms, since_ms)
        {
            quality.delivered_tasks += 1;
            if t.reviews
                .iter()
                .any(|r| r.delivery == d1.n && r.verdict == Verdict::Accepted)
            {
                quality.first_delivery_accepted += 1;
            }
        }
        for d in &t.deliveries {
            if in_window(d.ts_ms, since_ms) {
                quality.deliveries += 1;
            }
        }
        for r in &t.reviews {
            if r.verdict == Verdict::ChangesRequested && in_window(r.ts_ms, since_ms) {
                quality.changes_requested_reviews += 1;
            }
        }
        for c in &t.checked {
            if in_window(c.ts_ms, since_ms) {
                checks.task_checked += 1;
                if c.passed() {
                    checks.task_checked_passed += 1;
                } else {
                    checks.task_checked_failed += 1;
                }
            }
        }
        for fr in &t.finding_reports {
            if in_window(fr.ts_ms, since_ms) {
                findings.task_finding_events += 1;
                findings.findings += fr.findings.len();
            }
        }
    }
    quality.first_delivery_pass_rate =
        ratio(quality.first_delivery_accepted, quality.delivered_tasks);
    quality.changes_requested_rate = ratio(quality.changes_requested_reviews, quality.deliveries);

    let tells = state
        .messages
        .iter()
        .filter(|m| {
            m.from == "director"
                && actor_task(&m.to).is_some()
                && m.purpose.is_none()
                && m.source_seq.is_none()
                && in_window(m.ts_ms, since_ms)
        })
        .count();
    let continuity = ContinuityMetrics {
        director_actor_tells: tells,
        created_tasks: quality.created_tasks,
        tells_per_task: ratio(tells, quality.created_tasks),
    };

    let (timing_metrics, mut timing_samples) =
        timing::compute_timing(&state, &input.events, since_ms);
    let (calls, build_task_calls) =
        compute_studio_calls(input.signals.as_deref(), &state, since_ms);
    let token_metrics = tokens::compute_tokens(
        &input.events,
        input.usage.as_deref(),
        input.signals.as_deref(),
        &state,
        prices,
        since_ms,
    );
    timing_samples.build_task_calls = build_task_calls;
    let (wakes_metrics, accepted_tasks, accepted_economy_tasks) =
        match wakes::compute_studio_wakes(input, &state, signal_samples, since_ms, prices) {
            Some((w, t)) => {
                let refs: Vec<&_> = t.iter().collect();
                (Some(w), Some(summarize_economy(&refs)), Some(t))
            }
            None => (None, None, None),
        };
    let (parked_ms, park_wakes) = detail::compute_parking(&state, &input.events, since_ms, now_ms);
    let metrics = StudioMetrics {
        studio: input.studio.clone(),
        events_total,
        events_in_window,
        unknown_events,
        quality,
        supervision,
        design,
        checks,
        findings,
        continuity,
        attention: detail::compute_attention(&state, &input.events, since_ms, now_ms),
        approvals: detail::compute_approvals(&state, since_ms),
        refused: detail::compute_refused(&input.events, since_ms),
        hollywood: detail::compute_hollywood(hstate, Some(&input.studio), since_ms),
        timing: timing_metrics,
        halts: detail::compute_halts(&state, since_ms, now_ms),
        parked_ms,
        park_wakes,
        calls,
        tokens: token_metrics,
        wakes: wakes_metrics,
        accepted_tasks,
    };
    (metrics, timing_samples, accepted_economy_tasks)
}

fn aggregate(
    studios: &[StudioMetrics],
    samples: &[timing::StudioTimingSamples],
    economy_tasks: &[Option<Vec<wakes::TaskLifecycleEconomy>>],
    hstate: &hollywood::HollywoodState,
    hollywood_include_unscoped: bool,
    hollywood_signals: Option<CallTurnCounts>,
    since_ms: Option<u64>,
) -> AggregateMetrics {
    let mut all = AggregateMetrics {
        studios_total: studios.len(),
        ..Default::default()
    };
    let mut opening_ms = Vec::new();
    let mut review_ms = Vec::new();
    let mut wall_ms = Vec::new();

    for (s, smp) in studios.iter().zip(samples.iter()) {
        all.studios_with_checks += usize::from(s.checks.configured);
        all.events_total += s.events_total;
        all.events_in_window += s.events_in_window;
        all.unknown_events += s.unknown_events;

        all.quality.delivered_tasks += s.quality.delivered_tasks;
        all.quality.first_delivery_accepted += s.quality.first_delivery_accepted;
        all.quality.deliveries += s.quality.deliveries;
        all.quality.changes_requested_reviews += s.quality.changes_requested_reviews;
        all.quality.created_tasks += s.quality.created_tasks;
        all.quality.early_tasks += s.quality.early_tasks;
        all.supervision.merge_from(&s.supervision);
        all.design.merge_from(&s.design);

        all.checks.task_checked += s.checks.task_checked;
        all.checks.task_checked_passed += s.checks.task_checked_passed;
        all.checks.task_checked_failed += s.checks.task_checked_failed;

        all.findings.task_finding_events += s.findings.task_finding_events;
        all.findings.findings += s.findings.findings;
        all.continuity.director_actor_tells += s.continuity.director_actor_tells;
        all.continuity.created_tasks += s.continuity.created_tasks;

        all.attention.total += s.attention.total;
        all.attention.open += s.attention.open;
        all.attention.open_ms += s.attention.open_ms;
        all.attention.needs_user_count += s.attention.needs_user_count;
        all.attention.permission_prompts_not_needs_user.count +=
            s.attention.permission_prompts_not_needs_user.count;
        all.attention.permission_prompts_not_needs_user.open_ms +=
            s.attention.permission_prompts_not_needs_user.open_ms;

        for (dst, src) in [
            (
                &mut all.attention.by_class.needs_you,
                &s.attention.by_class.needs_you,
            ),
            (
                &mut all.attention.by_class.stuck,
                &s.attention.by_class.stuck,
            ),
            (&mut all.attention.by_class.info, &s.attention.by_class.info),
        ] {
            dst.count += src.count;
            dst.open += src.open;
            dst.open_ms += src.open_ms;
        }

        all.attention.rate_limited.total += s.attention.rate_limited.total;
        all.attention.rate_limited.windows += s.attention.rate_limited.windows;
        all.attention.rate_limited.max_per_window = all
            .attention
            .rate_limited
            .max_per_window
            .max(s.attention.rate_limited.max_per_window);

        all.approvals.total += s.approvals.total;
        all.approvals.allow += s.approvals.allow;
        all.approvals.deny += s.approvals.deny;

        all.refused.total += s.refused.total;
        all.refused.without_probes += s.refused.without_probes;
        all.refused.probes_dropped_by_209 += s.refused.probes_dropped_by_209;
        detail::merge_rule_counts(&mut all.refused.by_rule, &s.refused.by_rule);

        if let Some(o) = smp.opening_ms {
            opening_ms.push(o);
        }
        review_ms.extend_from_slice(&smp.review_latencies_ms);
        wall_ms.extend_from_slice(&smp.wall_clocks_ms);
        all.timing.pause_clusters += smp.pause_clusters;
        all.timing.paused_tasks_in_clusters += smp.paused_tasks_in_clusters;

        all.halts.halts += s.halts.halts;
        all.halts.resumes += s.halts.resumes;
        all.halts.false_positives += s.halts.false_positives;
        all.halts.halted_ms += s.halts.halted_ms;
        all.parked_ms += s.parked_ms;
        all.park_wakes += s.park_wakes;

        if !hollywood_include_unscoped {
            all.hollywood.notices_sent += s.hollywood.notices_sent;
            all.hollywood.notices_dropped += s.hollywood.notices_dropped;
        }
    }

    all.checks_coverage_rate = ratio(all.studios_with_checks, all.studios_total);
    all.supervision.recompute_rates();
    all.design.recompute_rates();
    all.quality.first_delivery_pass_rate = ratio(
        all.quality.first_delivery_accepted,
        all.quality.delivered_tasks,
    );
    all.quality.changes_requested_rate = ratio(
        all.quality.changes_requested_reviews,
        all.quality.deliveries,
    );
    all.continuity.tells_per_task = ratio(
        all.continuity.director_actor_tells,
        all.continuity.created_tasks,
    );
    all.attention.rate_limited.avg_per_window = ratio(
        all.attention.rate_limited.total,
        all.attention.rate_limited.windows,
    );

    if hollywood_include_unscoped {
        all.hollywood = detail::compute_hollywood(hstate, None, since_ms);
    } else {
        all.hollywood.drop_rate = ratio(all.hollywood.notices_dropped, all.hollywood.notices_sent);
    }

    all.timing.opening_samples = opening_ms.len();
    all.timing.opening_p50_ms = timing::percentile_ms(&opening_ms, 0.50);
    all.timing.review_latency_samples = review_ms.len();
    all.timing.review_latency_p50_ms = timing::percentile_ms(&review_ms, 0.50);
    all.timing.review_latency_p90_ms = timing::percentile_ms(&review_ms, 0.90);
    all.timing.task_wall_clock_samples = wall_ms.len();
    all.timing.task_wall_clock_p50_ms = timing::percentile_ms(&wall_ms, 0.50);
    all.halts.false_positive_share = ratio(all.halts.false_positives, all.halts.resumes);
    all.calls = aggregate_calls(studios, samples, hollywood_signals);
    all.tokens = tokens::aggregate_tokens(studios);
    let studio_wakes: Vec<&StudioWakesMetrics> =
        studios.iter().filter_map(|s| s.wakes.as_ref()).collect();
    all.wakes = (!studio_wakes.is_empty()).then(|| aggregate_wakes(&studio_wakes));
    if economy_tasks.iter().any(Option::is_some) {
        let pooled: Vec<&wakes::TaskLifecycleEconomy> =
            economy_tasks.iter().flatten().flatten().collect();
        all.accepted_tasks = Some(summarize_economy(&pooled));
    }
    all
}

fn dist(mut v: Vec<u64>) -> MetricDist {
    if v.is_empty() {
        return MetricDist::default();
    }
    v.sort_unstable();
    let (n, tot) = (v.len(), v.iter().sum::<u64>());
    MetricDist {
        samples: n,
        p50: timing::percentile_ms(&v, 0.50),
        p90: timing::percentile_ms(&v, 0.90),
        mean: Some(tot as f64 / n as f64),
        total: Some(tot),
    }
}

fn stage_sum(tasks: &[&wakes::TaskLifecycleEconomy], i: usize) -> EconomyStageSummary {
    let d = |f: fn(&WakeReasonBucket) -> Option<u64>| {
        dist(tasks.iter().filter_map(|t| f(&t.1[i])).collect())
    };
    EconomyStageSummary {
        llm_calls: d(|b| b.llm_calls),
        tool_calls: d(|b| Some(b.tool_calls)),
        total_tokens: d(|b| {
            Some(b.input_tokens + b.output_tokens + b.cache_read_tokens + b.cache_write_tokens)
        }),
        cost_micros_usd: d(|b| b.cost_micros_usd),
    }
}

fn summarize_economy(tasks: &[&wakes::TaskLifecycleEconomy]) -> AcceptedTasksEconomy {
    let n = tasks.len();
    AcceptedTasksEconomy {
        samples: n,
        deliveries_mean: (n > 0).then(|| tasks.iter().map(|t| t.0).sum::<u64>() as f64 / n as f64),
        accepted_with_follow_ups: 0,
        total: stage_sum(tasks, 0),
        build: stage_sum(tasks, 1),
        director_review: stage_sum(tasks, 2),
        supervision_audit: stage_sum(tasks, 3),
        verdict_overhead: stage_sum(tasks, 4),
    }
}

fn aggregate_wakes(studios: &[&StudioWakesMetrics]) -> StudioWakesMetrics {
    let mut out = StudioWakesMetrics::default();
    for sw in studios {
        out.unattributed_records += sw.unattributed_records;
        out.total.merge(&sw.total);
        for (reason, b) in &sw.by_reason {
            out.by_reason.entry(*reason).or_default().merge(b);
        }
    }
    out
}

fn aggregate_calls(
    studios: &[StudioMetrics],
    samples: &[timing::StudioTimingSamples],
    hollywood: Option<CallTurnCounts>,
) -> Option<AggregateCallsMetrics> {
    let mut studios_available = 0usize;
    let mut studios_unavailable = 0usize;
    let mut total = CallTurnCounts::default();
    let mut build_actor = CallTurnCounts::default();
    let mut audit_actor = CallTurnCounts::default();
    let mut producer = CallTurnCounts::default();
    let mut director = CallTurnCounts::default();
    let mut writer = CallTurnCounts::default();
    let mut supervisor = CallTurnCounts::default();
    let mut task_samples = Vec::new();

    for (s, smp) in studios.iter().zip(samples.iter()) {
        let Some(calls) = &s.calls else {
            studios_unavailable += 1;
            continue;
        };
        studios_available += 1;
        add_counts(&mut total, calls.total.tool_calls, calls.total.turns);
        add_counts(
            &mut build_actor,
            calls.build_actor.tool_calls,
            calls.build_actor.turns,
        );
        add_counts(
            &mut audit_actor,
            calls.audit_actor.tool_calls,
            calls.audit_actor.turns,
        );
        add_counts(
            &mut producer,
            calls.producer.tool_calls,
            calls.producer.turns,
        );
        add_counts(
            &mut director,
            calls.director.tool_calls,
            calls.director.turns,
        );
        add_counts(&mut writer, calls.writer.tool_calls, calls.writer.turns);
        add_counts(
            &mut supervisor,
            calls.supervisor.tool_calls,
            calls.supervisor.turns,
        );
        task_samples.extend_from_slice(&smp.build_task_calls);
    }

    if studios_available == 0 && hollywood.is_none() {
        return None;
    }

    let available = studios_available > 0;
    Some(AggregateCallsMetrics {
        studios_available,
        studios_unavailable,
        total: available.then_some(total),
        build_actor: available.then_some(build_actor),
        audit_actor: available.then_some(audit_actor),
        producer: available.then_some(producer),
        director: available.then_some(director),
        writer: available.then_some(writer),
        supervisor: available.then_some(supervisor),
        hollywood,
        build_actor_per_accepted_task: available.then(|| summarize_task_calls(&task_samples)),
    })
}

/// Compute exact metrics across one or more studios and Hollywood's ledger.
pub fn compute_metrics(input: &MetricsInput) -> MetricsReport {
    compute_metrics_with_decisions(input, &BTreeMap::new())
}

/// Like [`compute_metrics`], but with each studio's AD supersessions.
///
/// The AD supersession relation lives only in a decision message's body, so
/// a caller that can read the ledger directory parses it with
/// [`crate::decisions::collect_decisions`] and passes the seq of each
/// superseding message here. The model keeps only those after the studio's
/// first sign-off and inside the window. A missing studio reads as `0`.
pub fn compute_metrics_with_decisions(
    input: &MetricsInput,
    superseded_seqs: &BTreeMap<String, Vec<u64>>,
) -> MetricsReport {
    compute_metrics_with_signals(input, superseded_seqs, &BTreeMap::new())
}

/// Like [`compute_metrics_with_decisions`], plus per-role raw `signals.jsonl`
/// samples used for wake-reason attribution and accepted-task economy metrics.
pub fn compute_metrics_with_signals(
    input: &MetricsInput,
    superseded_seqs: &BTreeMap<String, Vec<u64>>,
    signal_samples: &BTreeMap<String, BTreeMap<String, Vec<RoleSignalSample>>>,
) -> MetricsReport {
    let hstate = hollywood::replay(&input.hollywood_events);
    let mut rows: Vec<(
        StudioMetrics,
        timing::StudioTimingSamples,
        Option<Vec<wakes::TaskLifecycleEconomy>>,
    )> = input
        .studios
        .iter()
        .map(|s| {
            let superseded = superseded_seqs
                .get(&s.studio)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            compute_studio(
                s,
                &hstate,
                input.since_ms,
                input.now_ms,
                superseded,
                &input.prices,
                signal_samples.get(&s.studio),
            )
        })
        .collect();
    rows.sort_by(|a, b| a.0.studio.cmp(&b.0.studio));

    let (mut studios, mut samples, mut economy_tasks) = (Vec::new(), Vec::new(), Vec::new());
    for (m, s, e) in rows {
        studios.push(m);
        samples.push(s);
        economy_tasks.push(e);
    }
    let hw_signals = input
        .hollywood_include_unscoped
        .then_some(input.hollywood_signals.unwrap_or_default());
    let all = aggregate(
        &studios,
        &samples,
        &economy_tasks,
        &hstate,
        input.hollywood_include_unscoped,
        hw_signals,
        input.since_ms,
    );

    MetricsReport {
        schema_version: METRICS_SCHEMA_VERSION,
        since_ms: input.since_ms,
        now_ms: input.now_ms,
        unknown_events_skipped: all.unknown_events,
        studios,
        all,
    }
}
