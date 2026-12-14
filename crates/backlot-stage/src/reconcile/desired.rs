//! The wanted set: which roles the ledger wants live right now,
//! each as a `Start` — fresh or resuming a held person's recorded
//! session. Pure over the reduced state; `reconcile` diffs it
//! against the live view. `wanted::wanted_roles` owns who is wanted
//! and the slot order — the runner limit reads the same list.

use backlot_model::event::{PARKED, REOPENED, RESTARTED};
use backlot_model::state::StudioState;

use super::{Resume, RoleKind, Start, consult, terminal_name};

/// The `RoleKind` a recorded role key resolves to — the same shape
/// `desired` builds for fresh starts.
fn kind_of(role_key: &str) -> RoleKind {
    match role_key {
        "producer" => RoleKind::Producer,
        "director" => RoleKind::Director,
        "writer" => RoleKind::Writer,
        "supervisor" => RoleKind::Supervisor,
        _ => RoleKind::Actor,
    }
}

/// The resume a recorded role's start carries: a held person comes
/// back into the session it closed with (`reopened`); a `role.restart`
/// resumes the recorded session (`restarted`) unless it asked for a
/// fresh one. A recast (a recorded identity different from `wanted`)
/// never resumes the old runner's session. `None` is a fresh start.
fn resume_of(
    r: &backlot_model::state::RoleState,
    wanted: &backlot_model::event::ActorIdentity,
) -> Option<Resume> {
    if r.actor
        .as_ref()
        .is_some_and(|old| !backlot_model::recast::same_identity(old, wanted))
    {
        return None;
    }
    if let Some(req) = &r.restart {
        if req.fresh {
            return None;
        }
        return r.session_id.clone().map(|session| Resume {
            session,
            reason: RESTARTED,
        });
    }
    if r.held {
        return r.session_id.clone().map(|session| Resume {
            session,
            reason: REOPENED,
        });
    }
    if r.close_reason.as_deref() == Some(PARKED) {
        return r.session_id.clone().map(|session| Resume {
            session,
            reason: PARKED,
        });
    }
    None
}

/// Roles the ledger wants live right now, in slot order — producer,
/// director, writer, then actors by task priority and task seq. A
/// held person comes back with its recorded session (R19); a role a
/// `role.restart` named comes back resumed (`restarted`) or fresh,
/// as it asked. A wanted role with no actor has nothing to launch.
/// `now_ms` is the consult resume window's clock; the function stays
/// pure.
pub fn desired(studio: &str, state: &StudioState, now_ms: u64) -> Vec<Start> {
    let Some(cfg) = &state.studio else {
        return Vec::new();
    };
    backlot_model::wanted::wanted_roles(state)
        .into_iter()
        .filter_map(|w| {
            let terminal = terminal_name(studio, &w.role)?;
            let r = state.roles.get(&w.role);
            let mut resume = r.and_then(|r| resume_of(r, &w.actor));
            // A released writer comes back to its recorded session on a
            // replan while the wanted identity is still the one that
            // recorded it; a recast changes that identity, so the new
            // person starts fresh instead of inheriting context.
            // An unconsumed `role.restart` owns the next start: a
            // `--fresh` one must not inherit the session it asked to
            // abandon, so the fallback stays out of its way (#465).
            if resume.is_none()
                && w.role == "writer"
                && let Some(recorded) = r
                && recorded.lifecycle() == backlot_model::state::RoleLifecycle::Closed
                && recorded.restart.is_none()
                && recorded
                    .actor
                    .as_ref()
                    .is_some_and(|a| backlot_model::recast::same_identity(a, &w.actor))
            {
                resume = recorded.session_id.clone().map(|session| Resume {
                    session,
                    reason: "replan",
                });
            }
            // A released supervisor starts fresh for every consult
            // unless the consult continues the same task's thread
            // inside the window; `consult::resume` owns that rule.
            // An unconsumed `role.restart` owns the next start, so a
            // `--fresh` restart must not inherit the abandoned session.
            if resume.is_none()
                && w.role == "supervisor"
                && let Some(recorded) = r
                && recorded.lifecycle() == backlot_model::state::RoleLifecycle::Closed
                && recorded.restart.is_none()
            {
                resume = consult::resume(state, recorded, &w.actor, now_ms);
            }
            // A wanted key with no actor in the cast path launches
            // only when it recorded one.
            let kind = kind_of(&w.role);
            Some(Start {
                role: w.role,
                kind,
                task: w.task,
                terminal,
                actor: w.actor,
                repo: cfg.repo.clone(),
                members: cfg.members.clone(),
                no_git: cfg.no_git,
                resume,
            })
        })
        .collect()
}
