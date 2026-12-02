//! Supervision-aware first-pass metrics (AD-2). Facts only: delivery 1
//! accepted by the director, a standing supervision `changes_requested`
//! on delivery 1 (an overruled dispute does not count against it), and
//! `supervision.skipped` events. Rework rounds stay the task's own
//! cross-cast total (`Task::rework_rounds`), so a re-cast after a
//! send-back never resets the count.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::event::{AuditVerdict, DisputeDecision, Event, EventKind, Verdict};
use crate::state::StudioState;

use super::{in_window, ratio};

/// AD-2 supervision counters and rates for one studio or the pool.
///
/// Every rate has its raw counts beside it (D8). `director_first_pass_rate`
/// is today's number under its explicit name; `first_pass_rate` is the new
/// AD-2 measure. Both use `delivered_tasks` (a first delivery in the
/// window) as the denominator, so the two rates are directly comparable.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SupervisionMetrics {
    /// Delivered tasks whose first delivery falls in the window.
    pub delivered_tasks: usize,
    /// Delivery 1 accepted by the director — today's first-pass numerator.
    pub director_first_pass_accepted: usize,
    /// `director_first_pass_accepted / delivered_tasks`.
    pub director_first_pass_rate: Option<f64>,
    /// Delivery 1 accepted and no supervision `changes_requested` standing.
    pub first_pass_accepted: usize,
    /// `first_pass_accepted / delivered_tasks` (AD-2).
    pub first_pass_rate: Option<f64>,
    /// Delivery 1 received a supervision `changes_requested` that still stands.
    pub send_back_tasks: usize,
    /// `send_back_tasks / delivered_tasks`.
    pub send_back_rate: Option<f64>,
    /// Delivery-1 supervision `changes_requested` later overruled by a dispute.
    pub overruled_disputes: usize,
    /// `supervision.skipped` events in the window.
    pub skipped: usize,
}

impl SupervisionMetrics {
    /// Sum another bucket's raw counts (rates are recomputed afterwards).
    pub(crate) fn merge_from(&mut self, other: &Self) {
        self.delivered_tasks += other.delivered_tasks;
        self.director_first_pass_accepted += other.director_first_pass_accepted;
        self.first_pass_accepted += other.first_pass_accepted;
        self.send_back_tasks += other.send_back_tasks;
        self.overruled_disputes += other.overruled_disputes;
        self.skipped += other.skipped;
    }

    /// Recompute every rate from the summed counts.
    pub(crate) fn recompute_rates(&mut self) {
        self.director_first_pass_rate =
            ratio(self.director_first_pass_accepted, self.delivered_tasks);
        self.first_pass_rate = ratio(self.first_pass_accepted, self.delivered_tasks);
        self.send_back_rate = ratio(self.send_back_tasks, self.delivered_tasks);
    }
}

/// What one audit task said about a build task's delivery 1.
#[derive(Debug, Default)]
struct AuditFacts {
    build_task: Option<String>,
    changes_requested: bool,
    overruled: bool,
}

/// Map each delivery-1 audit task to its build task and outcome.
fn delivery_one_audits(events: &[Event]) -> BTreeMap<String, AuditFacts> {
    let mut audits: BTreeMap<String, AuditFacts> = BTreeMap::new();
    for e in events {
        match &e.kind {
            EventKind::SupervisionStarted {
                task,
                delivery,
                audit_task,
                ..
            } if *delivery == 1 => {
                audits.entry(audit_task.clone()).or_default().build_task = Some(task.clone());
            }
            EventKind::SupervisionVerdict { task, verdict, .. } => {
                if *verdict == AuditVerdict::ChangesRequested
                    && let Some(f) = audits.get_mut(task)
                {
                    f.changes_requested = true;
                }
            }
            EventKind::DisputeDecided {
                audit_task,
                decision,
                ..
            } => {
                if *decision == DisputeDecision::Overrule
                    && let Some(f) = audits.get_mut(audit_task)
                {
                    f.overruled = true;
                }
            }
            _ => {}
        }
    }
    audits
}

/// Compute the AD-2 counters for one studio from its replayed state and
/// raw events.
pub(crate) fn compute_supervision(
    events: &[Event],
    state: &StudioState,
    since_ms: Option<u64>,
) -> SupervisionMetrics {
    let audits = delivery_one_audits(events);
    let mut standing: BTreeSet<String> = BTreeSet::new();
    let mut overruled: BTreeSet<String> = BTreeSet::new();
    for f in audits.values() {
        let Some(build) = &f.build_task else { continue };
        if f.changes_requested {
            if f.overruled {
                overruled.insert(build.clone());
            } else {
                standing.insert(build.clone());
            }
        }
    }

    let mut out = SupervisionMetrics {
        skipped: events
            .iter()
            .filter(|e| {
                matches!(e.kind, EventKind::SupervisionSkipped { .. })
                    && in_window(e.ts_ms, since_ms)
            })
            .count(),
        ..Default::default()
    };

    for t in state.tasks.values() {
        let Some(d1) = t.deliveries.first() else {
            continue;
        };
        if !in_window(d1.ts_ms, since_ms) {
            continue;
        }
        out.delivered_tasks += 1;
        let director_accepted = t
            .reviews
            .iter()
            .any(|r| r.delivery == d1.n && r.verdict == Verdict::Accepted);
        if director_accepted {
            out.director_first_pass_accepted += 1;
        }
        let sent_back = standing.contains(&t.id);
        if sent_back {
            out.send_back_tasks += 1;
        }
        if director_accepted && !sent_back {
            out.first_pass_accepted += 1;
        }
        if overruled.contains(&t.id) {
            out.overruled_disputes += 1;
        }
    }
    out.recompute_rates();
    out
}
