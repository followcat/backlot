//! Per-machine hub↔machine line state for `Stage` (B4 slice 9).
//!
//! Tracks when a named machine's line went down (`down_since`), when it most
//! recently reconnected (`line_up_since` for flooring idleness/stall clocks),
//! whether the reconnect version handshake is due, and recent outage windows so
//! role requests written during an outage are aged only by connected time.
//! The local hub machine (`None`) is never marked down.

use std::collections::{BTreeMap, BTreeSet};

const MAX_OUTAGE_HISTORY_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_OUTAGE_INTERVALS: usize = 32;

/// Hub-side tracker for named remote machine lines.
#[derive(Debug, Default)]
pub(crate) struct MachineLines {
    down_since: BTreeMap<String, u64>,
    line_up_since: BTreeMap<String, u64>,
    last_outage: BTreeMap<String, (u64, u64)>,
    outages: BTreeMap<String, Vec<(u64, u64)>>,
    reconnect_handshake_due: BTreeSet<String>,
}

impl MachineLines {
    /// Timestamp when `machine` went down, or `None` if local or currently up.
    pub(crate) fn down_since(&self, machine: Option<&str>) -> Option<u64> {
        let name = machine?;
        self.down_since.get(name).copied()
    }

    /// Whether `machine` is currently considered down. Local (`None`) is never down.
    pub(crate) fn is_down(&self, machine: Option<&str>) -> bool {
        self.down_since(machine).is_some()
    }

    /// Floor timestamp for idleness/stall/nudge clocks: latest reconnect time for
    /// `machine`, or `0` if local or never disconnected.
    pub(crate) fn line_up_since(&self, machine: Option<&str>) -> u64 {
        machine
            .and_then(|name| self.line_up_since.get(name).copied())
            .unwrap_or(0)
    }

    /// Outage duration `(reconnect_ms - down_ms)` of the most recent completed outage.
    pub(crate) fn last_outage_duration_ms(&self, machine: &str) -> Option<u64> {
        self.last_outage
            .get(machine)
            .map(|&(down, up)| up.saturating_sub(down))
    }

    /// Transition `machine` to down at `now_ms` if it is not already down.
    /// Returns `true` when `machine` newly transitioned from up to down.
    pub(crate) fn mark_down(&mut self, machine: Option<&str>, now_ms: u64) -> bool {
        let Some(name) = machine else {
            return false;
        };
        if self.down_since.contains_key(name) {
            return false;
        }
        self.down_since.insert(name.to_string(), now_ms);
        self.reconnect_handshake_due.remove(name);
        true
    }

    /// Transition `machine` back to up at `now_ms` if it was down.
    /// Records the closed outage interval, advances `line_up_since`, and flags
    /// a reconnect version handshake. Returns `true` on down → up transition.
    pub(crate) fn mark_up(&mut self, machine: Option<&str>, now_ms: u64) -> bool {
        let Some(name) = machine else {
            return false;
        };
        let Some(down_ms) = self.down_since.remove(name) else {
            return false;
        };
        let up_ms = now_ms.max(down_ms);
        self.line_up_since.insert(name.to_string(), up_ms);
        self.last_outage.insert(name.to_string(), (down_ms, up_ms));
        self.record_outage(name, down_ms, up_ms);
        self.reconnect_handshake_due.insert(name.to_string());
        true
    }

    /// Whether a reconnect version handshake must run for `machine` before
    /// sampling or delivering queued messages.
    pub(crate) fn needs_reconnect_handshake(&self, machine: Option<&str>) -> bool {
        machine.is_some_and(|name| self.reconnect_handshake_due.contains(name))
    }

    /// Clear the pending reconnect handshake flag after handshake verification passes.
    pub(crate) fn clear_reconnect_handshake(&mut self, machine: &str) {
        self.reconnect_handshake_due.remove(machine);
    }

    /// Elapsed time between `ts_ms` and `now_ms` excluding outage intervals for
    /// `machine` so requests written before/during an outage do not expire while dark.
    pub(crate) fn connected_age_ms(&self, machine: Option<&str>, ts_ms: u64, now_ms: u64) -> u64 {
        let raw = now_ms.saturating_sub(ts_ms);
        let Some(name) = machine else {
            return raw;
        };
        let mut outage_overlap = 0u64;
        if let Some(intervals) = self.outages.get(name) {
            for &(a, b) in intervals {
                outage_overlap = outage_overlap.saturating_add(overlap(ts_ms, now_ms, a, b));
            }
        }
        if let Some(&down_ms) = self.down_since.get(name) {
            outage_overlap = outage_overlap.saturating_add(overlap(ts_ms, now_ms, down_ms, now_ms));
        }
        raw.saturating_sub(outage_overlap)
    }

    fn record_outage(&mut self, name: &str, start: u64, end: u64) {
        let list = self.outages.entry(name.to_string()).or_default();
        if let Some((_, prev_end)) = list.last_mut()
            && *prev_end >= start
        {
            *prev_end = (*prev_end).max(end);
        } else {
            list.push((start, end));
        }
        list.retain(|&(_, up)| end.saturating_sub(up) <= MAX_OUTAGE_HISTORY_MS);
        if list.len() > MAX_OUTAGE_INTERVALS {
            let excess = list.len() - MAX_OUTAGE_INTERVALS;
            list.drain(..excess);
        }
    }
}

fn overlap(start: u64, end: u64, a: u64, b: u64) -> u64 {
    end.min(b).saturating_sub(start.max(a))
}
