//! Capability scorecard: one studio's ledger reduced to the measures
//! that describe how well the studio worked (0.5.x D1). Read-only and
//! pure; every ratio is `None` when its denominator (or sample set) is
//! empty, and unrecognized events are skipped and counted as `metrics`
//! does.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::event::{Event, EventKind, PERMISSION_PROMPT, TaskStateChange, Verdict};
use crate::state::{self, TaskStatus};

use super::timing::percentile_ms;
use super::{MetricsInput, StudioEventsInput, compute_metrics};

/// Schema version for `Scorecard` JSON output.
pub const SCORECARD_SCHEMA_VERSION: u32 = 1;

/// Read-only input for [`compute_scorecard`]: one studio's ledger.
#[derive(Debug, Clone)]
pub struct ScorecardInput {
    pub studio: String,
    pub events: Vec<Event>,
}

/// One studio's capability scorecard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scorecard {
    pub schema_version: u32,
    pub studio: String,
    pub events_total: usize,
    pub unknown_events_skipped: usize,
    pub first_pass: FirstPassMetrics,
    pub interventions: InterventionMetrics,
    pub time_to_first_evidence: EvidenceTimingMetrics,
    pub refusals_and_prompts: RefusalPromptMetrics,
    pub cost: CostMetrics,
    pub defects_after_accept: DefectMetrics,
}

/// First-pass acceptance and rework rounds over delivered tasks.
///
/// `first_pass_accept_rate` keeps its key and its value: it is the
/// director-only rate, now also named `director_first_pass_rate` (AD-1,
/// no measured quantity silently redefined). The AD-2 measure is
/// `first_pass_rate`: a first delivery the director accepted with no
/// standing supervision `changes_requested` (an overruled dispute does
/// not count against it). `rework_rounds_*` count the task's total
/// across casts, so a re-cast after a send-back never resets it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FirstPassMetrics {
    pub delivered_tasks: usize,
    pub first_delivery_accepted: usize,
    pub first_pass_accept_rate: Option<f64>,
    /// Today's director-only rate under its explicit name (AD-2).
    #[serde(default)]
    pub director_first_pass_rate: Option<f64>,
    /// Delivery 1 accepted and no supervision `changes_requested` standing.
    #[serde(default)]
    pub first_pass_accepted: usize,
    /// `first_pass_accepted / delivered_tasks` (AD-2).
    #[serde(default)]
    pub first_pass_rate: Option<f64>,
    /// Delivery 1 received a standing supervision `changes_requested`.
    #[serde(default)]
    pub send_back_tasks: usize,
    /// `send_back_tasks / delivered_tasks`.
    #[serde(default)]
    pub send_back_rate: Option<f64>,
    /// `supervision.skipped` events.
    #[serde(default)]
    pub supervision_skipped: usize,
    /// Delivery-1 `changes_requested` later overruled by a dispute.
    #[serde(default)]
    pub overruled_disputes: usize,
    pub rework_rounds_mean: Option<f64>,
    pub rework_rounds_max: Option<u32>,
}

/// The person's interventions: asks, approvals, takeovers and
/// person-only commands.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InterventionMetrics {
    pub asks_to_user: usize,
    pub person_approvals: usize,
    pub takeovers: usize,
    pub person_only_commands: usize,
}

/// Median time from a task's dispatch to its first evidence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EvidenceTimingMetrics {
    pub dispatch_to_first_delivery_p50_ms: Option<u64>,
    pub dispatch_to_first_delivery_samples: usize,
    pub dispatch_to_first_passing_check_p50_ms: Option<u64>,
    pub dispatch_to_first_passing_check_samples: usize,
}

/// Guard refusals and permission prompts raised.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefusalPromptMetrics {
    pub guard_refusals: usize,
    pub permission_prompts: usize,
}

/// Delivery usage and its per-accepted-task share. Costs are integer
/// micro-dollars (USD × 1_000_000); the per-task shares are `None`
/// when there is no usage or no accepted task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CostMetrics {
    pub deliveries_with_usage: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cost_micros_usd: Option<u64>,
    pub accepted_tasks: usize,
    pub tokens_per_accepted_task: Option<f64>,
    pub cost_micros_per_accepted_task: Option<f64>,
}

/// Defects found after a delivery was accepted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DefectMetrics {
    pub findings_after_accept: usize,
    pub reopened_tasks: usize,
}

/// Reduce one studio's ledger to its scorecard.
pub fn compute_scorecard(input: &ScorecardInput) -> Scorecard {
    let events = &input.events;
    let unknown_events = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Unknown { .. }))
        .count();
    let events_total = events.len().saturating_sub(unknown_events);
    let now_ms = events.iter().map(|e| e.ts_ms).max().unwrap_or(0);

    // Reuse `compute_metrics` for the measures it already defines:
    // first-pass acceptance, guard refusals.
    let metrics = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: input.studio.clone(),
            events: events.clone(),
            signals: None,
            usage: None,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms,
    });
    let sm = &metrics.studios[0];

    let state = state::replay(events);
    let dispatch_ts = first_dispatch_ts(events);

    let mut delivered_rework: Vec<u32> = Vec::new();
    let mut delivery_samples: Vec<u64> = Vec::new();
    let mut passing_check_samples: Vec<u64> = Vec::new();
    let mut with_usage = 0usize;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cost_micros = 0u64;
    let mut accepted_tasks = 0usize;
    let mut findings_after_accept = 0usize;
    let mut reopened_tasks = 0usize;

    for t in state.tasks.values() {
        if t.status == TaskStatus::Accepted {
            accepted_tasks += 1;
        }
        if t.deliveries.is_empty() {
            continue;
        }
        delivered_rework.push(t.rework_rounds);

        if let Some(&dts) = dispatch_ts.get(&t.requirement_version) {
            if let Some(d) = t.deliveries.first()
                && d.ts_ms >= dts
            {
                delivery_samples.push(d.ts_ms - dts);
            }
            if let Some(c) = t
                .checked
                .iter()
                .filter(|c| c.passed())
                .min_by_key(|c| c.ts_ms)
                && c.ts_ms >= dts
            {
                passing_check_samples.push(c.ts_ms - dts);
            }
        }

        for d in &t.deliveries {
            if let Some(u) = &d.usage {
                with_usage += 1;
                input_tokens = input_tokens.saturating_add(u.input_tokens.unwrap_or(0));
                output_tokens = output_tokens.saturating_add(u.output_tokens.unwrap_or(0));
                cost_micros = cost_micros.saturating_add(u.cost_micros_usd.unwrap_or(0));
            }
        }

        let accepted: BTreeSet<u32> = t
            .reviews
            .iter()
            .filter(|r| r.verdict == Verdict::Accepted)
            .map(|r| r.delivery)
            .collect();
        for fr in &t.finding_reports {
            if accepted.contains(&fr.delivery) {
                findings_after_accept += fr.findings.len();
            }
        }
        // A task reopened after accept: a new delivery recorded after
        // the first accepting review.
        if let Some(first_accept_seq) = t
            .reviews
            .iter()
            .filter(|r| r.verdict == Verdict::Accepted)
            .map(|r| r.seq)
            .min()
            && t.deliveries.iter().any(|d| d.seq > first_accept_seq)
        {
            reopened_tasks += 1;
        }
    }

    let rework_sum: u32 = delivered_rework.iter().sum();
    let rework_rounds_mean = (!delivered_rework.is_empty())
        .then(|| f64::from(rework_sum) / delivered_rework.len() as f64);
    let rework_rounds_max = delivered_rework.iter().copied().max();

    let mut asks_to_user = 0usize;
    let mut person_approvals = 0usize;
    let mut takeovers = 0usize;
    let mut person_only_commands = 0usize;
    let mut permission_prompts = 0usize;
    for e in events {
        match &e.kind {
            EventKind::MessageQueued {
                to,
                purpose: Some(purpose),
                source_seq: None,
                ..
            } if to == "user" && purpose == "ask" => asks_to_user += 1,
            EventKind::RoleApproval { .. } if e.by.role == "user" => person_approvals += 1,
            EventKind::TaskState {
                state: TaskStateChange::TakenOver,
                ..
            } => takeovers += 1,
            EventKind::AttentionRaised { reason, .. } if reason == PERMISSION_PROMPT => {
                permission_prompts += 1;
            }
            _ => {}
        }
        if e.by.role == "user" && is_person_only_kind(&e.kind) {
            person_only_commands += 1;
        }
    }

    let total_tokens = input_tokens.saturating_add(output_tokens);
    let cost_micros_usd = (with_usage > 0).then_some(cost_micros);
    let per_task = with_usage > 0 && accepted_tasks > 0;
    let tokens_per_accepted_task = per_task.then(|| total_tokens as f64 / accepted_tasks as f64);
    let cost_micros_per_accepted_task =
        per_task.then(|| cost_micros as f64 / accepted_tasks as f64);

    Scorecard {
        schema_version: SCORECARD_SCHEMA_VERSION,
        studio: input.studio.clone(),
        events_total,
        unknown_events_skipped: unknown_events,
        first_pass: FirstPassMetrics {
            delivered_tasks: sm.quality.delivered_tasks,
            first_delivery_accepted: sm.quality.first_delivery_accepted,
            first_pass_accept_rate: sm.quality.first_delivery_pass_rate,
            director_first_pass_rate: sm.supervision.director_first_pass_rate,
            first_pass_accepted: sm.supervision.first_pass_accepted,
            first_pass_rate: sm.supervision.first_pass_rate,
            send_back_tasks: sm.supervision.send_back_tasks,
            send_back_rate: sm.supervision.send_back_rate,
            supervision_skipped: sm.supervision.skipped,
            overruled_disputes: sm.supervision.overruled_disputes,
            rework_rounds_mean,
            rework_rounds_max,
        },
        interventions: InterventionMetrics {
            asks_to_user,
            person_approvals,
            takeovers,
            person_only_commands,
        },
        time_to_first_evidence: EvidenceTimingMetrics {
            dispatch_to_first_delivery_p50_ms: percentile_ms(&delivery_samples, 0.50),
            dispatch_to_first_delivery_samples: delivery_samples.len(),
            dispatch_to_first_passing_check_p50_ms: percentile_ms(&passing_check_samples, 0.50),
            dispatch_to_first_passing_check_samples: passing_check_samples.len(),
        },
        refusals_and_prompts: RefusalPromptMetrics {
            guard_refusals: sm.refused.total,
            permission_prompts,
        },
        cost: CostMetrics {
            deliveries_with_usage: with_usage,
            input_tokens,
            output_tokens,
            total_tokens,
            cost_micros_usd,
            accepted_tasks,
            tokens_per_accepted_task,
            cost_micros_per_accepted_task,
        },
        defects_after_accept: DefectMetrics {
            findings_after_accept,
            reopened_tasks,
        },
    }
}

/// The first `dispatch` message's time per requirement version.
fn first_dispatch_ts(events: &[Event]) -> BTreeMap<u32, u64> {
    let mut version = None;
    let mut out = BTreeMap::new();
    for e in events {
        match &e.kind {
            EventKind::ReqVersion { version: v, .. } => version = Some(*v),
            EventKind::MessageQueued {
                purpose: Some(purpose),
                ..
            } if purpose == "dispatch" => {
                if let Some(v) = version {
                    out.entry(v).or_insert(e.ts_ms);
                }
            }
            _ => {}
        }
    }
    out
}

/// Event kinds only the person records in the course of the work — a
/// cast change (including check add/remove, which lands as
/// `studio.cast`), a studio kind, a reopen, a design sign-off, a
/// recast, a permit revocation or an ask acknowledgement. Studio
/// creation and finish are lifecycle bookends and never counted here.
fn is_person_only_kind(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::StudioCast { .. }
            | EventKind::StudioMemberAdded { .. }
            | EventKind::StudioConverted { .. }
            | EventKind::StudioKindSet { .. }
            | EventKind::StudioCoach { .. }
            | EventKind::StudioReopened { .. }
            | EventKind::RoleRecast { .. }
            | EventKind::PermitRevoked { .. }
            | EventKind::DesignSigned { .. }
            | EventKind::AskAcknowledged { .. }
    )
}
