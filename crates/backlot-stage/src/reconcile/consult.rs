//! The supervisor's consult resume rule: fresh by default, continuous
//! only inside one task's consult thread.

use backlot_model::event::ActorIdentity;
use backlot_model::state::{Message, RoleState, StudioState, actor_task};
use backlot_model::wanted::{consult_target, owed_consults};

use super::Resume;

/// How long a same-task consult thread keeps the supervisor's recorded
/// session (signed Q1: 30 minutes). A built-in constant, not a cast knob.
pub const CONSULT_RESUME_WINDOW_MS: u64 = 30 * 60 * 1_000;

/// Whether this message is a consult addressed to the supervisor.
fn is_consult(m: &Message) -> bool {
    m.to == "supervisor" && m.purpose.as_deref() == Some("consult")
}

/// The newest consult actually delivered to the supervisor's closed
/// session (at or before `closed_ms`), ignoring undelivered or dropped
/// consults. Picking the latest delivered consult across all tasks also
/// ensures an intervening delivered consult for another task (or a
/// task-less role) breaks the thread instead of chaining past it.
fn previous_consult(state: &StudioState, current_seq: u64, closed_ms: u64) -> Option<&Message> {
    state
        .messages
        .iter()
        .filter(|m| {
            m.seq != current_seq
                && is_consult(m)
                && m.delivered
                && !m.dropped
                && m.delivered_ms.is_some_and(|d| d <= closed_ms)
        })
        .max_by_key(|m| (m.delivered_ms.unwrap_or(0), m.seq))
}

/// The resume a closed supervisor's consult start carries: its recorded
/// session when the previous and the current consult both name the same
/// task and the previous one landed inside the window; `None` — a fresh
/// start — otherwise. The current consult is the newest owed one, the
/// consult that wants the supervisor now. Any task-less side means fresh
/// (a director consult must never chain into an actor's thread), and so
/// does a changed identity or a missing session.
pub fn resume(
    state: &StudioState,
    recorded: &RoleState,
    wanted: &ActorIdentity,
    now_ms: u64,
) -> Option<Resume> {
    let session = recorded.session_id.clone()?;
    if !recorded
        .actor
        .as_ref()
        .is_some_and(|a| backlot_model::recast::same_identity(a, wanted))
    {
        return None;
    }
    let current = owed_consults(state).into_iter().next_back()?;
    let previous = previous_consult(state, current.seq, recorded.since_ms)?;
    let task = actor_task(consult_target(current))?;
    if actor_task(consult_target(previous)) != Some(task) {
        return None;
    }
    if now_ms.saturating_sub(previous.ts_ms) > CONSULT_RESUME_WINDOW_MS {
        return None;
    }
    Some(Resume {
        session,
        reason: "consult",
    })
}
