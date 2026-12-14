//! Producer inbox discipline (S1-c): routine task-progress notices
//! for the producer do not each buy a producer turn. They are held
//! out of the queued-message ledger while any non-audit task is open,
//! ride an already-owed producer turn when one exists, and otherwise
//! queue together once the build wave is terminal.
//!
//! The hold is recomputed from the source events on every pass, so a
//! stage restart loses nothing and no ledger fact is invented. The
//! one-way `producer-inbox` marker only records the newest terminal
//! close whose small-notice batch was already released; without it a
//! late audit/check fact could buy a second routine wake.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use backlot_model::event::Verdict;
use backlot_model::state::{Message, StudioState, Task};

use crate::notices::Notice;

/// The per-studio marker of the newest terminal batch already released.
pub(crate) const FILE: &str = "producer-inbox";

/// The only current stage notice that is routine producer progress
/// with no person-needed decision or owed step. A producer-bound
/// `delivered` notice is the light-path review request itself, and a
/// producer-bound `supervision` notice carries the one-time dispute
/// opening, so neither is small.
fn small_label(label: &str) -> bool {
    matches!(label, "verdict")
}

/// Whether this generated notice is a small producer notice.
pub(crate) fn small_notice(n: &Notice) -> bool {
    n.to == "producer" && small_label(n.label)
}

/// Whether this already-queued message is a small producer notice.
pub(crate) fn small_message(m: &Message) -> bool {
    m.to == "producer"
        && crate::notices::label(m).is_some_and(small_label)
        && m.source_seq.is_some()
}

/// The seq of the event that closed `task`, including logs written
/// before `closed_seq` existed.
fn close_seq(task: &Task) -> u64 {
    task.closed_seq.unwrap_or_else(|| {
        task.casts
            .iter()
            .map(|c| c.seq)
            .chain(task.deliveries.iter().map(|d| d.seq))
            .chain(task.reviews.iter().map(|r| r.seq))
            .chain(task.state_changes.iter().map(|s| s.seq))
            .chain(task.supervision_events.iter().map(|s| s.seq))
            .chain(task.audit_verdicts.iter().map(|a| a.seq))
            .max()
            .unwrap_or(task.created_seq)
    })
}

/// Build-work tasks gate the producer's quiet inbox; audit and
/// supervision bookkeeping tasks do not.
fn build_task(task: &Task) -> bool {
    task.audit_for.is_none() && task.task_kind != "audit"
}

/// The newest close seq when every non-audit build task is terminal.
/// `None` while any such task is open, and when the studio has no
/// build work yet (so an audit-only studio cannot release notices).
pub(crate) fn terminal_close(state: &StudioState) -> Option<u64> {
    let mut saw_build = false;
    let mut newest = 0;
    for task in state.tasks.values().filter(|t| build_task(t)) {
        if !task.status.is_terminal() {
            return None;
        }
        saw_build = true;
        newest = newest.max(close_seq(task));
    }
    saw_build.then_some(newest)
}

/// Read the newest close seq whose small-notice batch was released.
fn released_close(dir: &Path) -> Option<u64> {
    fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

/// Write the release marker atomically enough for a stage control
/// file: same-directory temporary file, then rename.
pub(crate) fn mark_released(dir: &Path, close: u64) -> io::Result<()> {
    let path = dir.join(FILE);
    let tmp = path.with_file_name(format!(".{FILE}.tmp-{}", std::process::id()));
    fs::write(&tmp, format!("{close}\n"))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// An undelivered message or report that is not already on the wire
/// owes the producer a turn a small notice can still join. A
/// still-queued small notice counts too: it is evidence that the
/// terminal batch (or an earlier ride) is already going to the producer,
/// so a late small can join that send without buying another wake. Once
/// every queued small is delivered it no longer releases anything.
fn immediate_pending(state: &StudioState, unjoinable: &BTreeSet<u64>) -> bool {
    state.messages.iter().any(|m| {
        m.to == "producer"
            && !m.delivered
            && !m.dropped
            && !unjoinable.contains(&m.seq)
            && m.purpose.as_deref() != Some("repo_note")
    }) || state
        .reports
        .iter()
        .any(|r| r.to == "producer" && !r.delivered && !unjoinable.contains(&r.seq))
}

/// What the notice pass does with one freshly computed notice list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selection {
    /// Notices to queue this pass, immediate notices first and then
    /// the released small ones.
    pub(crate) queue: Vec<Notice>,
    /// Small notices recomputed but intentionally not queued yet.
    pub(crate) held: Vec<Notice>,
    /// The terminal close epoch to mark once `queue` is recorded.
    pub(crate) terminal_release: Option<u64>,
}

/// Whether a producer `verdict` notice points at an intermediate
/// `ChangesRequested` review that has already been superseded by a newer
/// delivery, newer review, or terminal task status — obsolete noise that
/// would otherwise bloat the producer's wake digest.
fn superseded_cr_verdict(state: &StudioState, n: &Notice) -> bool {
    if n.to != "producer" || n.label != "verdict" {
        return false;
    }
    state.tasks.values().any(|t| {
        t.reviews.iter().any(|r| {
            r.seq == n.source_seq
                && r.verdict == Verdict::ChangesRequested
                && (t.status.is_terminal()
                    || t.deliveries.iter().any(|d| d.seq > r.seq)
                    || t.reviews.iter().any(|o| o.seq > r.seq))
        })
    })
}

/// Whether this generated notice is an FYI director notice (`consult-copy`)
/// that should piggyback on a real director turn instead of buying its own wake.
fn director_small_notice(n: &Notice) -> bool {
    n.to == "director" && n.label == "consult-copy"
}

fn director_immediate_pending(state: &StudioState, unjoinable: &BTreeSet<u64>) -> bool {
    state.messages.iter().any(|m| {
        m.to == "director"
            && !m.delivered
            && !m.dropped
            && !unjoinable.contains(&m.seq)
            && m.purpose.as_deref() != Some("repo_note")
            && crate::notices::label(m) != Some("consult-copy")
    }) || state
        .reports
        .iter()
        .any(|r| r.to == "director" && !r.delivered && !unjoinable.contains(&r.seq))
}

/// Split freshly owed notices into what may queue now and what stays
/// logically held. Small producer notices queue only when an immediate
/// producer turn already exists in the ledger or in this same notice batch,
/// or when the build wave is terminal and its one routine batch has not
/// been released. FYI `consult-copy` notices to the director never buy a
/// standalone wake and ride the next real director turn instead.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn select(state: &StudioState, dir: &Path, owed: Vec<Notice>) -> Selection {
    select_with_unjoinable(state, dir, owed, &BTreeSet::new())
}

/// [`select`] with unjoinable seqs: sends already on the wire or stale
/// mail cannot be joined, so they are not a turn a small notice can ride.
pub(crate) fn select_with_unjoinable(
    state: &StudioState,
    dir: &Path,
    owed: Vec<Notice>,
    unjoinable: &BTreeSet<u64>,
) -> Selection {
    let mut queue = Vec::new();
    let mut small = Vec::new();
    let mut director_small = Vec::new();
    let mut immediate_in_batch = false;
    let mut director_immediate_in_batch = false;
    for notice in owed {
        if superseded_cr_verdict(state, &notice) {
            continue;
        }
        if small_notice(&notice) {
            small.push(notice);
        } else if director_small_notice(&notice) {
            director_small.push(notice);
        } else {
            immediate_in_batch |= notice.to == "producer";
            director_immediate_in_batch |= notice.to == "director";
            queue.push(notice);
        }
    }
    small.sort_by_key(|n| n.source_seq);
    director_small.sort_by_key(|n| n.source_seq);

    let mut held = Vec::new();
    if director_immediate_in_batch || director_immediate_pending(state, unjoinable) {
        queue.extend(director_small);
    } else {
        held.extend(director_small);
    }

    let close = terminal_close(state);
    let released = released_close(dir);
    let terminal_open = close.is_some_and(|c| released.is_none_or(|r| c > r));
    let release = immediate_in_batch || immediate_pending(state, unjoinable) || terminal_open;
    if !release {
        held.extend(small);
        return Selection {
            queue,
            held,
            terminal_release: None,
        };
    }

    // The terminal epoch is consumed even when this pass has no small
    // notice ready. Otherwise late audit/check bookkeeping could become
    // the first small notice later and buy the extra routine wake the
    // epoch rule exists to prevent.
    let terminal_release = close.filter(|c| released.is_none_or(|r| *c > r));
    queue.extend(small);
    Selection {
        queue,
        held,
        terminal_release,
    }
}
