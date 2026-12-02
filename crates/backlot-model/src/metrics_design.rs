//! Design-quality counters (S0c). Facts only (D8): how much discussion a
//! signed design took, how many person inputs it absorbed, and what escaped
//! after sign-off — superseded ADs, halts, requirement bumps and design
//! revisions.
//!
//! Everything derives from the ledger this build already reads. The AD
//! supersession relation only lives in the decision message body, so the
//! caller parses it with [`crate::decisions::collect_decisions`] and passes
//! the superseding message seqs in; no new event is emitted.
//!
//! "After sign" means after the studio's **earliest** `design.signed`, not
//! after the latest one: a later sign must not erase escapes that already
//! happened after an earlier sign-off.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::design::{DesignEntryRecord, DesignPhase, DesignSlot, DesignState, EntrySource};
use crate::event::{Event, EventKind};
use crate::state::StudioState;

use super::{in_window, ratio};

/// Design-quality counters for one studio or the pool.
///
/// Raw counts sit beside every rate (D8). `rounds_to_sign_*` and
/// `person_inputs` count signed designs only; the `*_after_sign` counters
/// bound at the earliest `design.signed` seq in the ledger, so a later sign
/// never hides an earlier escape.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DesignMetrics {
    /// Signed design records counted (the current one plus history).
    pub signed_designs: usize,
    /// Rounds to sign-off, summed across signed designs.
    pub rounds_to_sign_total: usize,
    /// The most rounds any single signed design took.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounds_to_sign_max: Option<u32>,
    /// `rounds_to_sign_total / signed_designs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounds_to_sign_mean: Option<f64>,
    /// Person (`tell` or `hook`) `user_input` entries on signed designs.
    pub person_inputs: usize,
    /// `person_inputs / rounds_to_sign_total`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person_inputs_per_round: Option<f64>,
    /// ADs superseded by a `decision` message after the first sign-off and in
    /// the window (the caller parses the bodies and passes the message seqs).
    pub superseded_ads: usize,
    /// `studio.halted` events after the first sign-off, in the window.
    pub halts_after_sign: usize,
    /// `req.version` events after the first sign-off, in the window.
    pub req_version_after_sign: usize,
    /// Design entries recorded after the first sign-off, in the window.
    pub revisions_after_sign: usize,
}

impl DesignMetrics {
    /// Sum another bucket's raw counts (rates are recomputed afterwards).
    pub(crate) fn merge_from(&mut self, other: &Self) {
        self.signed_designs += other.signed_designs;
        self.rounds_to_sign_total += other.rounds_to_sign_total;
        self.rounds_to_sign_max = match (self.rounds_to_sign_max, other.rounds_to_sign_max) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.person_inputs += other.person_inputs;
        self.superseded_ads += other.superseded_ads;
        self.halts_after_sign += other.halts_after_sign;
        self.req_version_after_sign += other.req_version_after_sign;
        self.revisions_after_sign += other.revisions_after_sign;
    }

    /// Recompute every rate from the summed counts.
    pub(crate) fn recompute_rates(&mut self) {
        self.rounds_to_sign_mean = ratio(self.rounds_to_sign_total, self.signed_designs);
        self.person_inputs_per_round = ratio(self.person_inputs, self.rounds_to_sign_total);
    }
}

/// A person's own input: a tell or a hook, not the producer's relay note.
fn is_person_input(entry: &DesignEntryRecord) -> bool {
    entry.slot == DesignSlot::UserInput
        && matches!(
            entry.source,
            Some(EntrySource::Tell) | Some(EntrySource::Hook)
        )
}

/// Compute the design-quality counters for one studio.
///
/// `superseded_seqs` are the seqs of the `decision` messages that supersede an
/// AD; only those after the first sign-off and inside the window count.
pub(crate) fn compute_design(
    events: &[Event],
    state: &StudioState,
    since_ms: Option<u64>,
    superseded_seqs: &[u64],
) -> DesignMetrics {
    let mut out = DesignMetrics::default();

    let mut designs: Vec<&DesignState> = state.design.iter().collect();
    designs.extend(state.design_history.values());

    // The earliest sign-off is the studio's post-sign boundary: a later sign
    // must not erase escapes that already happened after an earlier one.
    let mut after_sign_seq: Option<u64> = None;
    for d in designs.iter().filter(|d| d.phase == DesignPhase::Signed) {
        if let Some(seq) = d.signed_seq {
            after_sign_seq = Some(after_sign_seq.map_or(seq, |b| b.min(seq)));
        }
        if !d.signed_ts_ms.is_some_and(|ts| in_window(ts, since_ms)) {
            continue;
        }
        out.signed_designs += 1;
        out.rounds_to_sign_total += d.round as usize;
        out.rounds_to_sign_max = Some(out.rounds_to_sign_max.map_or(d.round, |m| m.max(d.round)));
        for round in &d.rounds {
            out.person_inputs += round.entries.iter().filter(|e| is_person_input(e)).count();
        }
    }

    if let Some(boundary) = after_sign_seq {
        for e in events
            .iter()
            .filter(|e| e.seq > boundary && in_window(e.ts_ms, since_ms))
        {
            match &e.kind {
                EventKind::StudioHalted { .. } => out.halts_after_sign += 1,
                EventKind::ReqVersion { .. } => out.req_version_after_sign += 1,
                EventKind::DesignEntry { .. } => out.revisions_after_sign += 1,
                _ => {}
            }
        }

        let ts_by_seq: BTreeMap<u64, u64> = events.iter().map(|e| (e.seq, e.ts_ms)).collect();
        out.superseded_ads = superseded_seqs
            .iter()
            .filter(|seq| {
                **seq > boundary
                    && ts_by_seq
                        .get(seq)
                        .is_some_and(|ts| in_window(*ts, since_ms))
            })
            .count();
    }

    out.recompute_rates();
    out
}
