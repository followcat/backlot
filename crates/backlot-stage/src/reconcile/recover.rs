//! Bringing a lost role back (S6b): resume into its recorded
//! session, or one `cannot resume` attention saying why not. The
//! guard caps a crash loop — losses inside the window count, and
//! the third one stops the resume and raises the attention instead.
//! The loss times live in `RoleState`, so a stage restart keeps
//! the count. The restart guard mirrors it: executed restarts in
//! `RoleState.restarts` count, and once `RESTART_MAX` have run in the
//! window the next pending restart is held back with one
//! `restart capped` until an older restart leaves the window (#465).

use std::collections::BTreeSet;

use backlot_model::event::{CANNOT_RESUME, RECOVERED};
use backlot_model::state::{RoleLifecycle, RoleState, StudioState};

use crate::reasons::RESTART_CAPPED;

use super::{Action, Resume, Start};

/// Losses inside this window count against the resume guard.
pub const LOSS_WINDOW_MS: u64 = 10 * 60 * 1_000;

/// This many losses inside the window still allow a resume; the
/// next one raises `cannot resume` instead.
pub const LOSS_MAX: usize = 3;

/// What a wanted lost role gets this pass.
#[derive(Debug, Clone, PartialEq)]
pub enum Lost {
    /// `Action::Start` resuming this session, reason `recovered`.
    Resume(String),
    /// `attention.raised` with `cannot resume` and this detail.
    Attention(String),
}

/// Resume into the recorded session inside the guard; otherwise the
/// `cannot resume` detail — `no session id to resume`, or
/// `lost <n> times in 10 minutes`.
pub fn lost_step(role: &RoleState, now_ms: u64) -> Lost {
    let recent = role
        .losses
        .iter()
        .filter(|ts| now_ms.saturating_sub(**ts) <= LOSS_WINDOW_MS)
        .count();
    match &role.session_id {
        Some(session) if recent < LOSS_MAX => Lost::Resume(session.clone()),
        Some(_) => Lost::Attention(format!("lost {recent} times in 10 minutes")),
        None => Lost::Attention("no session id to resume".into()),
    }
}

/// Restarts of one role inside this window count against the
/// restart guard — the loss guard's ten-minute shape.
pub const RESTART_WINDOW_MS: u64 = LOSS_WINDOW_MS;

/// A role with this many executed restarts inside the window holds
/// the next pending restart back with one `restart capped` attention;
/// the request stays owed and lands once an older restart leaves the
/// window.
pub const RESTART_MAX: usize = LOSS_MAX;

/// What a pending `role.restart` gets this pass.
#[derive(Debug, Clone, PartialEq)]
pub enum Restart {
    /// Carry the request out: stop the terminal, then start again.
    Go,
    /// `attention.raised` with `restart capped` and this detail.
    Capped(String),
}

/// The restart guard: executed restarts of `role` (`RoleState.restarts`)
/// inside [`RESTART_WINDOW_MS`] count, and [`RESTART_MAX`] or more hold
/// the next pending restart back with a detail mirroring the loss
/// guard's. Retrying while capped adds no executed restart and never
/// extends the lockout window.
pub fn restart_step(role: &RoleState, now_ms: u64) -> Restart {
    let recent = role
        .restarts
        .iter()
        .filter(|ts| now_ms.saturating_sub(**ts) <= RESTART_WINDOW_MS)
        .count();
    if recent < RESTART_MAX {
        Restart::Go
    } else {
        Restart::Capped(format!("restarted {recent} times in 10 minutes"))
    }
}

/// The clear an open `restart capped` attention owes this pass: the
/// request it held back is gone — it landed, or a close or recast
/// dropped it — or the role is no longer wanted. `cleared` keeps a
/// seq from clearing twice in one pass.
pub fn restart_capped_clear(
    key: &str,
    role: &RoleState,
    state: &StudioState,
    wanted: bool,
    records: &mut Vec<Action>,
    cleared: &mut BTreeSet<u64>,
) {
    let Some(reason) = restart_capped_done(role, wanted) else {
        return;
    };
    for a in state
        .open_attention()
        .filter(|a| a.role == key && a.reason == RESTART_CAPPED)
    {
        if cleared.insert(a.seq) {
            records.push(Action::ClearAttention {
                target: a.seq,
                reason: reason.into(),
            });
        }
    }
}

/// Whether an open `restart capped` attention is done, and the
/// clear's reason.
pub fn restart_capped_done(role: &RoleState, wanted: bool) -> Option<&'static str> {
    if role.restart.is_none() {
        Some("restart done")
    } else if !wanted {
        Some("no longer wanted")
    } else {
        None
    }
}

/// A `role closed` clear for every open attention of a role going
/// — or already — closed: the prompt or stall it named is gone
/// with the terminal, just like a loss (S12f). The `Stop` records
/// `role.closed` itself; an entry already `Closed` — a crashed
/// stop, or an older ledger's orphan — gets only the clears.
/// `keep` names one reason the clear leaves open — a restart the
/// budget gate holds keeps its `cannot resume`, which names the
/// budget, not the closed terminal. `cleared` keeps a seq from
/// clearing twice in one pass.
pub fn closed_records(
    state: &StudioState,
    key: &str,
    keep: Option<&str>,
    records: &mut Vec<Action>,
    cleared: &mut BTreeSet<u64>,
) {
    for a in state
        .open_attention()
        .filter(|a| a.role == key && Some(a.reason.as_str()) != keep)
    {
        if cleared.insert(a.seq) {
            records.push(Action::ClearAttention {
                target: a.seq,
                reason: "role closed".into(),
            });
        }
    }
}

/// `role.lost` plus a `role lost` clear for every open attention of
/// the role — the prompt or stall it named is gone with the
/// terminal, in the same pass. `keep` names one reason to preserve
/// across `Live -> Lost` (such as an open `restart capped` attention,
/// which stays owed while the role is lost). `cleared` keeps a seq
/// from clearing twice in one pass.
pub fn lost_records(
    state: &StudioState,
    key: &str,
    keep: Option<&str>,
    records: &mut Vec<Action>,
    cleared: &mut BTreeSet<u64>,
) {
    records.push(Action::Lost {
        role: key.into(),
        reason: "terminal gone".into(),
    });
    for a in state
        .open_attention()
        .filter(|a| a.role == key && Some(a.reason.as_str()) != keep)
    {
        if cleared.insert(a.seq) {
            records.push(Action::ClearAttention {
                target: a.seq,
                reason: "role lost".into(),
            });
        }
    }
}

/// The wanted lost role's moves for this pass. A live terminal
/// under the role's name records `role.resumed` with that address —
/// no `terminal.run`, and the `recovered` notice still goes out —
/// checked before the guard. Without one the guard decides: a
/// resume `Start` into the recorded session, or a `cannot resume`
/// attention saying why not.
pub fn lost_actions(
    key: &str,
    role: &RoleState,
    want: &Start,
    term: Option<&String>,
    now_ms: u64,
    records: &mut Vec<Action>,
    starts: &mut Vec<Action>,
) {
    if let (Some(session), Some(address)) = (&role.session_id, term) {
        records.push(Action::Resumed {
            role: key.into(),
            address: address.clone(),
            session: session.clone(),
        });
        return;
    }
    match lost_step(role, now_ms) {
        Lost::Resume(session) => {
            let mut want = want.clone();
            want.resume = Some(Resume {
                session,
                reason: RECOVERED,
            });
            starts.push(Action::Start(want));
        }
        Lost::Attention(detail) => {
            records.push(Action::Attention {
                role: key.into(),
                reason: CANNOT_RESUME.into(),
                detail,
            });
        }
    }
}

/// The clear an open launch, resume, or prep refusal owes this pass: once a
/// role is live again any open launch-refusal attention clears with `role live`;
/// while it is lost/unwanted any open launch-refusal attention clears with
/// `no longer wanted`. `cleared` keeps a seq from clearing twice in one pass.
pub fn cannot_resume_clear(
    key: &str,
    role: &RoleState,
    state: &StudioState,
    wanted: bool,
    records: &mut Vec<Action>,
    cleared: &mut BTreeSet<u64>,
) {
    let Some(reason) = cannot_resume_done(role, wanted) else {
        return;
    };
    for a in state
        .open_attention()
        .filter(|a| a.role == key && crate::reasons::is_launch_refusal(&a.reason))
    {
        if cleared.insert(a.seq) {
            records.push(Action::ClearAttention {
                target: a.seq,
                reason: reason.into(),
            });
        }
    }
}

/// Clear any open launch-refusal attention for a role that never entered
/// `state.roles` (its very first launch was refused) once it is no longer
/// wanted.
pub fn unwanted_launch_refusal_clear(
    state: &StudioState,
    wanted_keys: &BTreeSet<&str>,
    records: &mut Vec<Action>,
    cleared: &mut BTreeSet<u64>,
) {
    for a in state.open_attention().filter(|a| {
        crate::reasons::is_launch_refusal(&a.reason)
            && !state.roles.contains_key(&a.role)
            && !wanted_keys.contains(a.role.as_str())
    }) {
        if cleared.insert(a.seq) {
            records.push(Action::ClearAttention {
                target: a.seq,
                reason: "no longer wanted".into(),
            });
        }
    }
}

/// Whether the role's open `cannot resume` attention is done — the
/// role is live again or no longer wanted — and the clear's reason.
pub fn cannot_resume_done(role: &RoleState, wanted: bool) -> Option<&'static str> {
    if role.lifecycle() == RoleLifecycle::Live {
        Some("role live")
    } else if !wanted {
        Some("no longer wanted")
    } else {
        None
    }
}
