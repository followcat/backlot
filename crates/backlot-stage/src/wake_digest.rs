//! The `## Studio delta (since #<prev_seq>)` footer a stage wake carries
//! (S7-4a, Direction D): a compact orientation block so a role does not
//! have to run `backlot status` on waking. It is appended at send time to
//! the pre-send delivery wrapper (`messages/wake-<seq>.md`) and to merged
//! digest bodies (`messages/digest-<top>.md`) — every archived
//! `messages/<seq>-*.md`, `messages/<seq>-nudge.md` and `reports/<seq>-*.md`
//! file stays byte-immutable after queuing.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use backlot_model::event::{EventKind, Verdict};
use backlot_model::state::{StudioState, Task, TaskStatus};
use backlot_model::steps;

/// The heading every rendered block starts with.
pub(crate) const HEADER_PREFIX: &str = "## Studio delta (since #";
/// The hard cap on a rendered block, heading line included.
pub(crate) const MAX_LINES: usize = 15;

/// The highest seq at or before `state.last_seq` that woke `role`: a
/// delivered message/report addressed to it, or its own start/resume.
/// Uses the replayed `StudioState.role_last_wake_seq` map when available
/// to avoid re-reading `events.jsonl` on every wake; falls back to the
/// ledger only when `state` was deserialized without replay, and to the
/// reduced state's touch marks when `dir` is `None` (synthetic unit tests).
pub(crate) fn prev_seq(state: &StudioState, dir: Option<&Path>, role: &str) -> u64 {
    if let Some(dir) = dir {
        let replayed = !state.event_seqs.is_empty() || state.last_seq == 0;
        if replayed {
            if let Some(seq) = state.role_last_wake_seq.get(role).copied() {
                return seq;
            }
        } else if let Some(seq) = ledger_prev_seq(state, dir, role) {
            return seq;
        }
    }
    state
        .role_stage_touch_seq
        .get(role)
        .copied()
        .or_else(|| state.roles.get(role).map(|r| r.session_seq))
        .unwrap_or(0)
}

/// The ledger's answer for [`prev_seq`], `None` when it names nothing or
/// cannot be read (synthetic states in unit tests). The wake targets are
/// collected once so the scan stays linear in the number of events.
fn ledger_prev_seq(state: &StudioState, dir: &Path, role: &str) -> Option<u64> {
    let (events, _) = crate::store::load_events(dir).ok()?;
    let targets: BTreeSet<u64> = state
        .messages
        .iter()
        .filter(|m| m.to == role)
        .map(|m| m.seq)
        .chain(state.reports.iter().filter(|r| r.to == role).map(|r| r.seq))
        .collect();
    let mut best: Option<u64> = None;
    for ev in events {
        if ev.seq > state.last_seq {
            break;
        }
        let hit = match &ev.kind {
            EventKind::MessageDelivered { target } => targets.contains(target),
            EventKind::RoleStarted { role: r, .. } | EventKind::RoleResumed { role: r, .. } => {
                r == role
            }
            _ => false,
        };
        if hit {
            best = Some(best.map_or(ev.seq, |b: u64| b.max(ev.seq)));
        }
    }
    best
}

/// The rendered block for `role`, swapping nothing in the body it is
/// appended to.
pub(crate) fn render(state: &StudioState, dir: Option<&Path>, role: &str) -> String {
    let prev = prev_seq(state, dir, role);
    let mut head = vec![format!("{HEADER_PREFIX}{prev})"), summary(state)];
    let mut detail = detail_lines(state, role, prev);
    // The heading, the state summary and the last `next for` line always
    // survive; the middle shrinks with a `... +N more` marker.
    let budget = MAX_LINES.saturating_sub(head.len() + 1);
    if detail.len() > budget {
        let keep = budget.saturating_sub(1);
        let more = detail.len() - keep;
        detail.truncate(keep);
        detail.push(format!("... +{more} more"));
    }
    head.append(&mut detail);
    head.push(next_line(state, role));
    let mut out = head.join("\n");
    out.push('\n');
    out
}

/// Append the block to a pre-send body unless it already carries one —
/// a nudge file written with its own footer is never given a second.
pub(crate) fn attach_to(
    state: &StudioState,
    dir: Option<&Path>,
    role: &str,
    body: String,
) -> String {
    if body.contains(HEADER_PREFIX) {
        return body;
    }
    let mut out = body.trim_end().to_string();
    out.push_str("\n\n");
    out.push_str(&render(state, dir, role));
    out
}

fn summary(state: &StudioState) -> String {
    let phase = state.design.as_ref().map_or("off", |d| d.phase().as_str());
    let live = state
        .roles
        .iter()
        .filter(|(key, r)| key.starts_with("actor-") && r.live && !r.closed)
        .count();
    let max = state.studio.as_ref().map_or(0, |s| s.max_actors);
    format!(
        "state: req v{} | design {} | actors {live}/{max}",
        state.requirement_version, phase
    )
}

fn detail_lines(state: &StudioState, role: &str, prev: u64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in state.tasks.values() {
        if changed_since(t, prev) {
            out.push(task_line(t));
        }
    }
    let seqs = |purpose: &str| -> Vec<String> {
        state
            .messages
            .iter()
            .filter(|m| m.seq > prev && m.seq <= state.last_seq)
            .filter(|m| m.purpose.as_deref() == Some(purpose))
            .map(|m| format!("#{}", m.seq))
            .collect()
    };
    let decisions = seqs("decision");
    if !decisions.is_empty() {
        out.push(format!("decisions: {}", decisions.join(" ")));
    }
    let notes = seqs("repo_note");
    if !notes.is_empty() {
        out.push(format!("repo notes: {}", notes.join(" ")));
    }
    for a in attention_lines(state, role) {
        out.push(a);
    }
    out
}

/// Open attentions that concern `role`: its own, and — for the two wake
/// seats that answer for the whole studio — every open one.
fn attention_lines(state: &StudioState, role: &str) -> Vec<String> {
    let all = matches!(role, "director" | "producer");
    state
        .attention
        .iter()
        .filter(|a| a.open && (all || a.role == role))
        .map(|a| {
            format!(
                "attention: {} — {} ({})",
                a.reason,
                a.detail.replace(['\n', '\r'], " ").trim(),
                a.role
            )
        })
        .collect()
}

fn next_line(state: &StudioState, role: &str) -> String {
    match steps::next_steps(state)
        .into_iter()
        .find(|s| s.owner == role)
    {
        Some(step) => format!("next for {role}: {}", step.command),
        None => format!("next for {role}: none"),
    }
}

fn changed_since(t: &Task, prev: u64) -> bool {
    t.created_seq > prev
        || t.closed_seq.is_some_and(|s| s > prev)
        || t.casts.iter().any(|c| c.seq > prev)
        || t.deliveries.iter().any(|d| d.seq > prev)
        || t.reviews.iter().any(|r| r.seq > prev)
        || t.supervision_events.iter().any(|s| s.seq > prev)
        || t.audit_verdicts.iter().any(|a| a.seq > prev)
        || t.checked.iter().any(|c| c.seq > prev)
        || t.state_changes.iter().any(|c| c.seq > prev)
}

fn task_line(t: &Task) -> String {
    let title = t.title.replace(['\n', '\r'], " ");
    let mut s = format!("task {} {} · {}", t.id, status_word(t.status), title.trim());
    if let Some(d) = t.deliveries.last() {
        let _ = write!(s, " · d{}", d.n);
        let total = t.checked_of(d.n).count();
        if total > 0 {
            let pass = t.checked_of(d.n).filter(|c| c.passed()).count();
            let _ = write!(s, " · checks {pass}/{total}");
        }
        if let Some(r) = t.review_of(d.n) {
            let _ = write!(s, " · review {}", verdict_word(r.verdict));
        }
    }
    if t.status == TaskStatus::PendingSupervision {
        s.push_str(" · audit pending");
    }
    s
}

fn status_word(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Created => "created",
        TaskStatus::Running => "running",
        TaskStatus::Delivered => "delivered",
        TaskStatus::PendingSupervision => "pending-supervision",
        TaskStatus::Accepted => "accepted",
        TaskStatus::PartiallyAccepted => "partially-accepted",
        TaskStatus::Paused => "paused",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Abandoned => "abandoned",
        TaskStatus::AtCap => "at-cap",
        TaskStatus::TakenOver => "taken-over",
    }
}

fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Accepted => "accepted",
        Verdict::PartiallyAccepted => "partially-accepted",
        Verdict::ChangesRequested => "changes-requested",
        Verdict::Blocked => "blocked",
    }
}
