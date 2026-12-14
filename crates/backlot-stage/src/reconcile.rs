//! Desired roles versus live terminals, as a pure function the stage
//! calls each tick. It reads the reduced ledger state plus a
//! name → address view of live terminals and returns the ordered
//! actions — never a side effect. Stops come before starts so a recast
//! frees the terminal name before the new person runs.

use std::collections::{BTreeMap, BTreeSet};

use backlot_model::event::{ActorIdentity, PARKED, RESTARTED};
use backlot_model::state::{RoleLifecycle, StudioState};

use crate::reasons::RESTART_CAPPED;

mod budget;
mod consult;
pub(crate) mod context_rotate;
pub(crate) mod desired;
mod finish;
pub(crate) mod park;
mod recover;

pub use finish::finish_sweep;

/// Which fixed role a terminal plays (actors key on the task).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleKind {
    Producer,
    Director,
    Writer,
    Supervisor,
    Actor,
}

impl RoleKind {
    /// The kind's prose name — the prompt's `{role}`; `BACKLOT_ROLE`
    /// is the ledger key `start.role`, not this.
    pub fn name(self) -> &'static str {
        match self {
            RoleKind::Producer => "producer",
            RoleKind::Director => "director",
            RoleKind::Writer => "writer",
            RoleKind::Supervisor => "supervisor",
            RoleKind::Actor => "actor",
        }
    }
}

/// A start into an existing runner session, and why — the reason
/// lands on the `role.resumed` event (`reopened` for a held person,
/// `recovered` for a lost role the stage brings back).
#[derive(Debug, Clone, PartialEq)]
pub struct Resume {
    pub session: String,
    pub reason: &'static str,
}

/// A `terminal.run` plus a `role.started` record.
#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    /// Ledger role key: `producer`, `director`, `writer` or
    /// `actor-<task>-c<n>`.
    pub role: String,
    pub kind: RoleKind,
    /// The task an actor works on.
    pub task: Option<String>,
    /// Terminal name, `bl-<studio>-<role>` or `bl-<studio>-<task>`.
    pub terminal: String,
    /// Who runs in it: the studio role identity or the cast.
    pub actor: ActorIdentity,
    /// The studio's bound path — the terminal's working directory
    /// or the workspace's parent (D4).
    pub repo: String,
    /// Workspace member repositories; empty for a single repo (D4).
    pub members: Vec<String>,
    /// Bound with no git: every role shares `repo` (D4).
    pub no_git: bool,
    /// The session to resume and why; `None` for a fresh start.
    pub resume: Option<Resume>,
}

/// One action the stage carries out, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Append `role.lost`: a live role's terminal is gone with no
    /// `role.closed`.
    Lost { role: String, reason: String },
    /// Append `attention.raised` — the stage dedups to one open
    /// attention per role and reason at record time.
    Attention {
        role: String,
        reason: String,
        detail: String,
    },
    /// Append `attention.cleared` for the given open attention.
    ClearAttention { target: u64, reason: String },
    /// Append `role.closed` (unless `closed` is already recorded —
    /// that is a crashed stop finishing), then `terminal.kill` and
    /// `terminal.rm`. An already-absent terminal is tolerated.
    Stop {
        role: String,
        terminal: String,
        address: String,
        /// Whether a `role.closed` is still owed.
        close: bool,
        reason: String,
    },
    /// Append `role.closed` for a lost role the ledger no longer
    /// wants. Its terminal is already gone, so there is nothing to
    /// kill; the close drops the stale cast row.
    Close { role: String, reason: String },
    /// `terminal.kill` + `terminal.rm` for a `bl-` terminal no role
    /// entry explains — nothing to record.
    DropTerminal { terminal: String, address: String },
    /// `terminal.rm` for a `finished` record of a finished studio's
    /// own: the kill landed but the core refused the removal then (a
    /// live terminal races it), and every client keeps drawing the
    /// dead pane. Nothing to record — the studio's history is the
    /// ledger's, not the terminal's.
    RemoveFinished { terminal: String, address: String },
    /// Record `role.started` for a terminal that already exists
    /// (the stage died between `terminal.run` and the append). The
    /// runner's session id is filled in when the action executes.
    Adopt {
        role: String,
        terminal: String,
        address: String,
    },
    /// Append `role.resumed` with reason `recovered` for a lost role
    /// whose terminal is already live — no `terminal.run`, just the
    /// record so the `recovered` notice goes out.
    Resumed {
        role: String,
        address: String,
        session: String,
    },
    /// `terminal.run` then `role.started`.
    Start(Start),
}

/// One live named terminal as the label view sees it. `argv` and
/// `cwd` let the watch pass read a chosen session id back and check
/// the folder a trust dialog guards.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveTerminal {
    pub name: String,
    pub address: String,
    /// When the core created this terminal, ms since the epoch.
    pub created_ms: u64,
    pub argv: Vec<String>,
    pub cwd: String,
    pub labels: BTreeMap<String, String>,
    /// The program's reported or core-inferred status (S12d) —
    /// `None` on a core that knows nothing about the program.
    pub status: Option<hc_proto::terminal::Status>,
    /// The core's blocked flag: the program waits for a person.
    pub waiting_for_person: bool,
    /// The terminal record-set revision — advances on each status
    /// update; a live program's clock for the structured stall.
    pub activity_revision: Option<u64>,
    /// The program's pid while it runs — cline's manifest names the
    /// engine process, whose parent is this one (S14b).
    pub pid: Option<u32>,
}

impl From<hc_proto::terminal::Terminal> for LiveTerminal {
    /// The label view of one core record — the name is the caller's
    /// (a record without one lands in no view).
    fn from(t: hc_proto::terminal::Terminal) -> Self {
        LiveTerminal {
            name: t.name.unwrap_or_default(),
            address: t.address,
            created_ms: t.created_ms,
            argv: t.argv,
            cwd: t.cwd,
            labels: t.labels,
            status: t.status,
            waiting_for_person: t.waiting_for_person,
            activity_revision: t.activity.map(|a| a.revision),
            pid: t.pid,
        }
    }
}

/// This studio's live terminals by name: only the ones labelled
/// `backlot.studio=<studio>`, and never a shell — a `backlot.shell`
/// terminal is the user's own, so the stage never messages, counts,
/// reaps, adopts or drops it whatever its name or studio says. The
/// name never confers ownership — a hand-named `bl-acme-x` or another
/// studio's `bl-acme-shop-*` lands in no view but its labelled
/// studio's, so it is never stopped, adopted or dropped here.
pub fn studio_view(studio: &str, live: &[LiveTerminal]) -> BTreeMap<String, String> {
    live.iter()
        .filter(|t| t.labels.get("backlot.studio").is_some_and(|s| s == studio))
        .filter(|t| !t.labels.contains_key("backlot.shell"))
        .map(|t| (t.name.clone(), t.address.clone()))
        .collect()
}

/// `bl-<studio>-<role>` for fixed roles, `bl-<studio>-<task>` for
/// `actor-<task>-c<n>` keys; `None` for anything else.
pub fn terminal_name(studio: &str, role_key: &str) -> Option<String> {
    match role_key {
        role if backlot_model::roles::is_fixed(role) => Some(format!("bl-{studio}-{role_key}")),
        _ => {
            let task = role_key.strip_prefix("actor-")?.rsplit_once("-c")?.0;
            if task.is_empty() {
                None
            } else {
                Some(format!("bl-{studio}-{task}"))
            }
        }
    }
}

/// Whether a `role.recast` asks for a role's terminal to be replaced:
/// the ledger carries a recast for it, and the identity it was started
/// under is no longer the one wanted. Without a recast the desired
/// identity is the cast file's own, and a recorded mismatch (an old
/// log, an adopted terminal) is left alone.
fn moved(state: &StudioState, role: &backlot_model::state::RoleState, want: &Start) -> bool {
    state.recasts.iter().any(|r| r.role == want.role)
        && role
            .actor
            .as_ref()
            .is_some_and(|actor| !backlot_model::recast::same_identity(actor, &want.actor))
}

/// The `restart capped` detail for a role whose pending restart is
/// at the guard; `None` while fewer than `RESTART_MAX` executed restarts
/// sit inside the window. The count is `RoleState.restarts`, so a stage
/// restart keeps it and retrying while capped cannot extend the window.
fn capped_restart(role: &backlot_model::state::RoleState, now_ms: u64) -> Option<String> {
    match recover::restart_step(role, now_ms) {
        recover::Restart::Go => None,
        recover::Restart::Capped(detail) => Some(detail),
    }
}

/// The role keys the ledger wants live right now — the nudge pass
/// clears `owed` attention a role no longer desired still holds.
pub(crate) fn wanted(studio: &str, state: &StudioState, now_ms: u64) -> BTreeSet<String> {
    desired::desired(studio, state, now_ms)
        .into_iter()
        .map(|s| s.role)
        .collect()
}

/// The actions that move the live view toward the ledger's desired
/// one. `live` is name → hc address for the terminals this studio
/// owns — the caller builds it with [`studio_view`], so every name
/// here is already the studio's by label. `now_ms` feeds the lost
/// role's resume guard; the function stays pure.
pub fn reconcile(
    studio: &str,
    state: &StudioState,
    live: &BTreeMap<String, String>,
    now_ms: u64,
) -> Vec<Action> {
    let wanted = desired::desired(studio, state, now_ms);
    let wanted_keys: BTreeSet<&str> = wanted.iter().map(|w| w.role.as_str()).collect();
    // Whether any recorded role's key resolves to this terminal name.
    let owned = |name: &str, except: &str| {
        state
            .roles
            .keys()
            .any(|key| key != except && terminal_name(studio, key).as_deref() == Some(name))
    };

    let mut stops = Vec::new();
    let mut records = Vec::new();
    let mut starts = Vec::new();
    // Attention seqs already given a clear this pass — one per pass.
    let mut cleared = BTreeSet::new();

    // Task budgets: an over-budget task raises once; a terminal one
    // clears its raise `done`. Runs before the role pass so the
    // close-clears there don't take a terminal task's raise first.
    budget::actions(state, now_ms, &mut records, &mut cleared);

    // Existing role entries first.
    for (key, r) in &state.roles {
        if let Some(name) = terminal_name(studio, key) {
            let term = live.get(&name).cloned();
            match r.lifecycle() {
                RoleLifecycle::Live => {
                    if wanted_keys.contains(key.as_str()) {
                        let want = wanted
                            .iter()
                            .find(|w| w.role == *key)
                            .expect("a wanted key has a Start");
                        let capped = if r.restart.is_some() {
                            capped_restart(r, now_ms)
                        } else {
                            None
                        };
                        let recast = moved(state, r, want);
                        if r.restart.is_some() && !recast {
                            if let Some(detail) = capped {
                                // At the restart cap the stage leaves
                                // the role live and keeps the request
                                // owed: one `restart capped` instead
                                // of a close-and-resume pair every
                                // tick. It is never a silent drop —
                                // the request lands once an older
                                // restart leaves the window. A
                                // terminal already gone is still a
                                // loss, recorded as ever, while keeping
                                // any open `restart capped` attention so
                                // it does not flicker across `Live -> Lost`.
                                records.push(Action::Attention {
                                    role: key.clone(),
                                    reason: RESTART_CAPPED.into(),
                                    detail,
                                });
                                if term.is_none() {
                                    recover::lost_records(
                                        state,
                                        key,
                                        Some(RESTART_CAPPED),
                                        &mut records,
                                        &mut cleared,
                                    );
                                }
                            } else if let Some(address) = term {
                                // A restart stops the old terminal on
                                // purpose — `role.closed`, reason
                                // `restarted`, never a loss — and the
                                // start the request asks for lands next
                                // tick, after the close makes the role
                                // startable again.
                                recover::closed_records(
                                    state,
                                    key,
                                    None,
                                    &mut records,
                                    &mut cleared,
                                );
                                stops.push(Action::Stop {
                                    role: key.clone(),
                                    terminal: name,
                                    address,
                                    close: true,
                                    reason: RESTARTED.into(),
                                });
                            } else {
                                recover::lost_records(state, key, None, &mut records, &mut cleared);
                            }
                        } else if recast {
                            // A recast: close the old terminal on
                            // purpose so it is never counted as a
                            // loss; the fresh start lands next tick,
                            // after `role.closed` makes the role
                            // startable again. A recast to a new
                            // identity is also the restart guard's way
                            // out: it is never held back, even while a
                            // restart is still owed.
                            if let Some(address) = term {
                                recover::closed_records(
                                    state,
                                    key,
                                    None,
                                    &mut records,
                                    &mut cleared,
                                );
                                stops.push(Action::Stop {
                                    role: key.clone(),
                                    terminal: name,
                                    address,
                                    close: true,
                                    reason: "recast".into(),
                                });
                            } else {
                                recover::lost_records(state, key, None, &mut records, &mut cleared);
                            }
                        } else if term.is_none() {
                            recover::lost_records(state, key, None, &mut records, &mut cleared);
                        }
                    } else if let Some(address) = term {
                        // The prompt or stall an open attention
                        // named is gone with the terminal — clear
                        // it alongside the close (S12f).
                        recover::closed_records(state, key, None, &mut records, &mut cleared);
                        stops.push(Action::Stop {
                            role: key.clone(),
                            terminal: name,
                            address,
                            close: true,
                            reason: if state.parked.is_some()
                                && matches!(key.as_str(), "producer" | "director")
                            {
                                PARKED.into()
                            } else {
                                "no longer desired".into()
                            },
                        });
                    } else {
                        // Undesired but recorded live with the terminal
                        // already gone — a loss, not a stop.
                        recover::lost_records(state, key, None, &mut records, &mut cleared);
                    }
                }
                RoleLifecycle::Closed => {
                    // A crashed stop finishing — but only for this role's
                    // own recorded terminal. The same name at another
                    // address belongs to whoever came after (a recast
                    // reuses the name): leave that terminal alone.
                    if let Some(address) = term.filter(|a| r.terminal.as_ref() == Some(a)) {
                        stops.push(Action::Stop {
                            role: key.clone(),
                            terminal: name,
                            address,
                            close: false,
                            reason: String::new(),
                        });
                    }
                    // An open attention left on an already-closed
                    // role — an older ledger's orphan, or a raise
                    // that raced the close — is dead weight the
                    // same way (S12f). The restart cap gates `Live`
                    // and `Lost` transitions, so a `Closed` role
                    // never keeps a stale attention open.
                    recover::closed_records(state, key, None, &mut records, &mut cleared);
                }
                // A wanted lost role comes back into its recorded
                // session; without one — or once the loss guard trips —
                // it gets a `cannot resume` attention instead. An
                // unwanted lost role is closed — nothing to kill, so the
                // cast stops listing a row that can never return. A live
                // terminal under the role's name needs no `terminal.run`
                // — the record alone rejoins it, checked before the guard.
                RoleLifecycle::Lost => {
                    if wanted_keys.contains(key.as_str()) {
                        let want = wanted
                            .iter()
                            .find(|w| w.role == *key)
                            .expect("a wanted key has a Start");
                        let capped = if r.restart.is_some() {
                            capped_restart(r, now_ms)
                        } else {
                            None
                        };
                        let recast = moved(state, r, want);
                        if r.restart.is_some() && !recast {
                            if let Some(detail) = capped {
                                // At the restart cap the role waits
                                // with the request owed and one
                                // `restart capped` attention instead of
                                // a start every tick; the start lands
                                // once an older restart leaves the
                                // window.
                                records.push(Action::Attention {
                                    role: key.clone(),
                                    reason: RESTART_CAPPED.into(),
                                    detail,
                                });
                            } else {
                                // A restart is the user's deliberate
                                // intervention: free any stale terminal
                                // on the name and start the role again —
                                // resumed or fresh, as the request asked
                                // — without the loss guard's delay.
                                if let Some(address) = term {
                                    stops.push(Action::Stop {
                                        role: key.clone(),
                                        terminal: name,
                                        address,
                                        close: false,
                                        reason: String::new(),
                                    });
                                }
                                starts.push(Action::Start(want.clone()));
                            }
                        } else if recast {
                            // A recast never resumes the old session:
                            // it belongs to the runner that left. Free
                            // a stale terminal on the name, then start
                            // fresh under the new identity — the way
                            // out of a capped role too.
                            if let Some(address) = term {
                                stops.push(Action::Stop {
                                    role: key.clone(),
                                    terminal: name,
                                    address,
                                    close: false,
                                    reason: String::new(),
                                });
                            }
                            let mut fresh = want.clone();
                            fresh.resume = None;
                            starts.push(Action::Start(fresh));
                        } else {
                            recover::lost_actions(
                                key,
                                r,
                                want,
                                term.as_ref(),
                                now_ms,
                                &mut records,
                                &mut starts,
                            );
                        }
                    } else {
                        // A lost role the ledger no longer wants is dead
                        // weight: close the record so the cast stops
                        // listing it as lost. Its own terminal is gone;
                        // a live name belongs to whoever came after.
                        if let Some(address) = term.filter(|a| r.terminal.as_ref() == Some(a)) {
                            stops.push(Action::Stop {
                                role: key.clone(),
                                terminal: name,
                                address,
                                close: true,
                                reason: "no longer desired".into(),
                            });
                        } else {
                            records.push(Action::Close {
                                role: key.clone(),
                                reason: "no longer desired".into(),
                            });
                        }
                    }
                }
            }
        }
        // An open `cannot resume` clears once the role is live again
        // or no longer wanted — after any `role.lost` above took its
        // own clears, so a seq clears once per pass.
        recover::cannot_resume_clear(
            key,
            r,
            state,
            wanted_keys.contains(key.as_str()),
            &mut records,
            &mut cleared,
        );
        // An open `restart capped` clears once the request it held
        // back is gone, or the role is no longer wanted.
        recover::restart_capped_clear(
            key,
            r,
            state,
            wanted_keys.contains(key.as_str()),
            &mut records,
            &mut cleared,
        );
    }

    // A role whose very first launch was refused never entered
    // `state.roles`; once it is no longer wanted, clear its open
    // launch-refusal attention.
    recover::unwanted_launch_refusal_clear(state, &wanted_keys, &mut records, &mut cleared);

    // Desired roles.
    for want in wanted {
        match state.roles.get(&want.role) {
            // Live and its terminal is up: nothing to do.
            Some(r) if r.lifecycle() == RoleLifecycle::Live => {}
            // A lost role's resume — or its `cannot resume` — was
            // decided in the role pass above; no fresh start here.
            Some(r) if r.lifecycle() == RoleLifecycle::Lost => {}
            // Closed comes back when desired again (the writer on the
            // next `plan request`), as a new `role.started`.
            Some(_) => starts.push(Action::Start(want)),
            None => {
                if let Some(address) = live.get(&want.terminal) {
                    // A terminal under that name is up. If another
                    // role entry owns the name, it is being stopped
                    // above; otherwise it is this role's own — the
                    // stage died between run and record: adopt it.
                    if owned(&want.terminal, &want.role) {
                        starts.push(Action::Start(want));
                    } else {
                        records.push(Action::Adopt {
                            role: want.role,
                            terminal: want.terminal,
                            address: (*address).clone(),
                        });
                    }
                } else {
                    starts.push(Action::Start(want));
                }
            }
        }
    }

    // Runner limits (S9e): a held start waits — no event, retried
    // next tick. `limits::held` reads the ledger the same way the
    // views do, so a held role shows `waiting for a <runner> slot`
    // until a slot frees.
    let held = backlot_model::limits::held(state);
    starts.retain(|a| match a {
        Action::Start(w) => !held.contains_key(&w.role),
        _ => true,
    });

    // Strays: terminals in this studio's view that no role entry
    // explains and nothing adopted this round.
    for (name, address) in live {
        let adopted = records.iter().any(|a| match a {
            Action::Adopt { terminal, .. } => terminal == name,
            _ => false,
        });
        if owned(name, "") || adopted {
            continue;
        }
        stops.push(Action::DropTerminal {
            terminal: name.clone(),
            address: address.clone(),
        });
    }

    let mut actions = records;
    actions.extend(stops);
    actions.extend(starts);
    actions
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod finish_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod park_auto_tests;
#[cfg(test)]
mod park_pass_tests;
#[cfg(test)]
mod park_tests;
#[cfg(test)]
mod park_wake_tests;
#[cfg(test)]
mod recast_tests;
#[cfg(test)]
mod recover_tests;
#[cfg(test)]
mod reopen_tests;
#[cfg(test)]
mod restart_cap_tests;
#[cfg(test)]
mod restart_tests;
#[cfg(test)]
mod supervisor_reconcile_tests;
#[cfg(test)]
mod tests;
