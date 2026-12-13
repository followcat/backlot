//! The supervisor's consult resume rule: fresh by default, continuous
//! only inside one task's consult thread.

use backlot_model::event::ActorIdentity;
use backlot_model::state::{Message, RoleState, StudioState, actor_task};
use backlot_model::wanted::consult_target;

use super::Resume;

/// How long a same-task consult thread keeps the supervisor's recorded
/// session (signed Q1: 30 minutes). A built-in constant, not a cast knob.
pub const CONSULT_RESUME_WINDOW_MS: u64 = 30 * 60 * 1_000;

/// The consults addressed to the supervisor, newest first.
fn consults(state: &StudioState) -> impl Iterator<Item = &Message> {
    state
        .messages
        .iter()
        .rev()
        .filter(|m| m.to == "supervisor" && m.purpose.as_deref() == Some("consult"))
}

/// The resume a closed supervisor's consult start carries: its recorded
/// session when the newest earlier consult and the current consult both
/// name the same task and the earlier one landed inside the window;
/// `None` — a fresh start — otherwise. Any task-less side means fresh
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
    let mut newest = consults(state);
    let current = newest.next()?;
    let previous = newest.next()?;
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
