//! The restart budget gate (req v8 item 3): a role restarted
//! `RESTART_MAX` times inside `RESTART_WINDOW_MS` is not relaunched
//! again. Instead of the `Start` one `cannot resume` attention
//! stands — the loss guard's reason, so routing and clearing stay
//! the same — and the relaunch resumes on the first pass after the
//! window ages out (or the person's own start closes the request).
//!
//! Only explicit `role.closed(restarted)` counts. The times live in
//! `RoleState.restarts`, rebuilt from the ledger, so a stage restart
//! keeps the count. Ordinary releases, `replan`/`consult` relaunches,
//! recasts and crash `recovered` resumes never feed it. The lost-role
//! restart arm frees a stale terminal with `close: false`, so it
//! records no `restarted` close and its restarts are intentionally
//! not counted here — the signed scope is explicit restarts only.

use backlot_model::event::CANNOT_RESUME;
use backlot_model::state::RoleState;

use super::Action;

/// Restarts inside this window count against the gate.
pub const RESTART_WINDOW_MS: u64 = 10 * 60 * 1_000;

/// This many restarts inside the window allow the relaunch; the
/// next one is held with `cannot resume` instead.
pub const RESTART_MAX: usize = 3;

/// How many of the role's restarts fall inside the window at
/// `now_ms`.
pub fn recent(role: &RoleState, now_ms: u64) -> usize {
    role.restarts
        .iter()
        .filter(|ts| now_ms.saturating_sub(**ts) <= RESTART_WINDOW_MS)
        .count()
}

/// Whether the role's restart budget is spent at `now_ms`.
pub fn restart_tripped(role: &RoleState, now_ms: u64) -> bool {
    recent(role, now_ms) >= RESTART_MAX
}

/// Whether a pending restart request is held by a spent budget —
/// nothing is relaunched this pass and the gate's attention stays
/// open.
pub fn held(role: &RoleState, now_ms: u64) -> bool {
    role.restart.is_some() && restart_tripped(role, now_ms)
}

/// The `cannot resume` action a held role gets instead of its
/// relaunch; `None` when the gate lets the relaunch through.
pub fn attention(role: &str, recorded: &RoleState, now_ms: u64) -> Option<Action> {
    held(recorded, now_ms).then(|| Action::Attention {
        role: role.into(),
        reason: CANNOT_RESUME.into(),
        detail: format!("restarted {} times in 10 minutes", recent(recorded, now_ms)),
    })
}
