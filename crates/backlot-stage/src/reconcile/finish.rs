//! The finish sweep: `studio.finished` releases every role, and the
//! stop path kills its terminal — but the core may refuse the
//! `terminal.rm` that follows while the kill is still landing. The
//! record outlives its program as `finished`, and every client keeps
//! drawing the dead pane (`new`, `cast · <id>`, `producer` with
//! "Terminal unavailable") until someone closes it by hand.
//!
//! The record is the stage's to remove: the terminal carries the
//! studio's own `backlot.studio` label, so ownership is a label match,
//! never a name. A shell is the user's own and a finished studio keeps
//! its shells (`guide.md` › "Starting"), so those stay. Nothing is
//! recorded — a terminal record is not history, the ledger is — and a
//! record already gone is a tolerated `not_found`.

use backlot_model::state::{RoleLifecycle, StudioState};

use super::{Action, LiveTerminal, desired};

/// The removal each of this studio's finished records owes. A finished
/// studio releases every record; an active studio releases one only when
/// the live view or ledger proves it was replaced, or when its role is
/// closed or no longer wanted. Pure: the caller supplies the inventory
/// and carries the actions out.
pub fn finish_sweep(
    studio: &str,
    state: &StudioState,
    live: &[LiveTerminal],
    finished: &[LiveTerminal],
    now_ms: u64,
) -> Vec<Action> {
    finished
        .iter()
        .filter(|term| owned(studio, term))
        .filter(|term| state.finished.is_some() || active_stale(studio, state, live, term, now_ms))
        .map(|term| Action::RemoveFinished {
            terminal: term.name.clone(),
            address: term.address.clone(),
        })
        .collect()
}

/// This studio's own role or pane record: the `backlot.studio` label
/// names it, and a `backlot.shell` is the user's own terminal.
fn owned(studio: &str, term: &LiveTerminal) -> bool {
    term.labels
        .get("backlot.studio")
        .is_some_and(|s| s == studio)
        && !term.labels.contains_key("backlot.shell")
}

/// Whether an active studio's finished record is certainly stale. A
/// same-name live replacement is enough by itself; otherwise the role
/// key comes from the `backlot.role` label, falling back to the recorded
/// terminal address for older records without that label.
fn active_stale(
    studio: &str,
    state: &StudioState,
    live: &[LiveTerminal],
    term: &LiveTerminal,
    now_ms: u64,
) -> bool {
    if term
        .labels
        .get("backlot.role")
        .is_some_and(|role| role == "hollywood-previous")
    {
        return false;
    }
    if !term.name.is_empty()
        && live.iter().any(|candidate| {
            owned(studio, candidate)
                && candidate.name == term.name
                && candidate.address != term.address
        })
    {
        return true;
    }

    let labelled = term.labels.get("backlot.role").cloned();
    let role = labelled.or_else(|| {
        state
            .roles
            .iter()
            .find(|(_, role)| role.terminal.as_deref() == Some(term.address.as_str()))
            .map(|(name, _)| name.clone())
    });
    let Some(role) = role else {
        return false;
    };
    let wanted = desired::desired(studio, state, now_ms)
        .iter()
        .any(|start| start.role == role);
    match state.roles.get(&role) {
        Some(r) => match r.lifecycle() {
            RoleLifecycle::Closed => true,
            RoleLifecycle::Live => r
                .terminal
                .as_deref()
                .is_some_and(|terminal| terminal != term.address),
            RoleLifecycle::Lost => !wanted,
        },
        None => !wanted,
    }
}
