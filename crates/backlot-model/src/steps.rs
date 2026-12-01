//! Who owes the next step (S9a): the obligations the ledger still
//! holds, derived from the reduced state the way the stage's notices
//! derive from its events — one per obligation, keyed on the seq of
//! the event that created it. `backlot status` prints them, the
//! summary carries the first, and the stage's nudge pass reads them.
//! Nothing is owed once the studio is finished.

use crate::event::{CheckDecl, PlanKind, TaskStateChange, Verdict};
use crate::state::{Attention, Message, RoleLifecycle, StudioState, Task, TaskStatus};
use crate::summary_build::{ask_answered_at, latest_ask, open_ask};

/// One thing the ledger still owes: who, what, and since when.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The seq of the event that created the obligation — a nudge's
    /// `source_seq`, stable across a stage restart.
    pub key: u64,
    /// A short label — `dispatch`, `cast t1`, `node report`.
    pub label: String,
    /// The role key that owes it — `producer`, `director`, `writer`,
    /// an `actor-<task>-c<n>` key or `user`.
    pub owner: String,
    /// The `backlot` command that discharges it; the nudge names it.
    pub command: String,
    /// When it became owed (ms).
    pub since_ms: u64,
}

/// The role keys whose open person-ask holds a step owned by `owner`:
/// the owner itself, plus the producer for a director's step because
/// the producer relays the director's person-facing questions.
fn ask_roles(owner: &str) -> impl Iterator<Item = &str> {
    let producer = (owner == "director").then_some("producer");
    [Some(owner), producer].into_iter().flatten()
}

/// The open `tell user --ask` that holds `step`. The owner's own
/// question wins; a director's step also waits on the producer's open
/// question, since the producer is the person-facing relay. Only an
/// ask recorded after the step came due holds it: an older open
/// question does not silence work owed later, such as a new review.
pub fn ask_hold<'a>(state: &'a StudioState, step: &Step) -> Option<&'a Message> {
    ask_roles(&step.owner)
        .filter_map(|role| open_ask(state, role))
        .find(|ask| ask.seq > step.key)
}

/// If an ask that held `step` was answered after the step came due,
/// the timestamp the nudge clock restarts from. The answer uses the
/// same events as `is_ask_answered`: `ask.answered` or
/// `ask.acknowledged`, a user `tell`, finish/reopen, or a real role
/// action — never a bare `role.progress`.
pub fn ask_answer_restart_ms(state: &StudioState, step: &Step) -> Option<u64> {
    ask_roles(&step.owner)
        .filter_map(|role| {
            let ask = latest_ask(state, role)?;
            ask_answered_at(state, role, ask.seq).map(|(_, ts_ms)| ts_ms)
        })
        .filter(|ts_ms| *ts_ms >= step.since_ms)
        .max()
}

/// The exact detail an `owed` raise carries for `step`.
pub fn owed_detail(step: &Step) -> String {
    format!("{} still owed: {}", step.label, step.command)
}

/// Whether `attention` is the open `owed` raise for a step currently
/// held by a person-facing ask.
pub fn held_owed_attention(state: &StudioState, attention: &Attention) -> bool {
    attention.reason == "owed"
        && next_steps(state).iter().any(|s| {
            s.owner == attention.role
                && ask_hold(state, s).is_some()
                && owed_detail(s) == attention.detail
        })
}

/// The role key `desired` gives the task's current cast.
fn actor_key(task: &Task) -> String {
    format!("actor-{}-c{}", task.id, task.casts.len())
}

/// The latest `plan`/`dispatch` command message — the phase marker
/// the first rows key on. A `nudge` or a plain `tell` never counts.
fn last_call(state: &StudioState) -> Option<&Message> {
    state
        .messages
        .iter()
        .rev()
        .find(|m| matches!(m.purpose.as_deref(), Some("plan") | Some("dispatch")))
}

/// The earliest `plan.published` of `kind` after `seq`, as
/// `(seq, ts_ms)` — the dispatch obligation dates from when *both*
/// kinds first exist.
fn first_plan_after(state: &StudioState, kind: PlanKind, seq: u64) -> Option<(u64, u64)> {
    state
        .plans
        .iter()
        .filter(|p| p.plan_kind == kind && p.seq > seq)
        .map(|p| (p.seq, p.ts_ms))
        .min_by_key(|(s, _)| *s)
}

/// The seq of the event that closed the task — `closed_seq` on
/// current logs; on ones that predate it, the last transitioning
/// event (findings never close a task and are not in this list).
fn closed_seq(t: &Task) -> u64 {
    t.closed_seq.unwrap_or_else(|| {
        t.casts
            .iter()
            .map(|c| c.seq)
            .chain(t.deliveries.iter().map(|d| d.seq))
            .chain(t.reviews.iter().map(|r| r.seq))
            .chain(
                t.state_changes
                    .iter()
                    .map(|s| s.seq)
                    .chain(t.supervision_events.iter().map(|s| s.seq))
                    .chain(t.audit_verdicts.iter().map(|a| a.seq)),
            )
            .max()
            .unwrap_or(t.created_seq)
    })
}

/// `(seq, ts_ms)` of the event that last put the task `running`:
/// a cast, a `changes_requested` review under the cap, or a resume
/// that restored running. Only called while the task is running.
fn running_since(t: &Task) -> (u64, u64) {
    t.casts
        .iter()
        .map(|c| (c.seq, c.ts_ms))
        .chain(
            t.reviews
                .iter()
                .filter(|r| r.verdict == Verdict::ChangesRequested)
                .map(|r| (r.seq, r.ts_ms)),
        )
        .chain(
            t.state_changes
                .iter()
                .filter(|s| s.resumed_to == Some(TaskStatus::Running))
                .map(|s| (s.seq, s.ts_ms)),
        )
        .chain(
            t.supervision_events
                .iter()
                .filter(|s| {
                    matches!(
                        s.step,
                        crate::state::SupervisionStep::ChangesRequested
                            | crate::state::SupervisionStep::DisputeUphold
                    )
                })
                .map(|s| (s.seq, s.ts_ms)),
        )
        .max_by_key(|(s, _)| *s)
        .unwrap_or((t.created_seq, t.created_ts_ms))
}

/// `(seq, ts_ms)` of the event that blocked the task: a `blocked`
/// review verdict or state change, or a resume restoring `blocked`.
fn blocked_since(t: &Task) -> (u64, u64) {
    t.reviews
        .iter()
        .filter(|r| r.verdict == Verdict::Blocked)
        .map(|r| (r.seq, r.ts_ms))
        .chain(
            t.state_changes
                .iter()
                .filter(|s| {
                    s.state == TaskStateChange::Blocked || s.resumed_to == Some(TaskStatus::Blocked)
                })
                .map(|s| (s.seq, s.ts_ms)),
        )
        .max_by_key(|(s, _)| *s)
        .unwrap_or((t.created_seq, t.created_ts_ms))
}

/// Every step the ledger still owes, in key order. Empty while the
/// studio is finished — or before anything is owed at all.
pub fn next_steps(state: &StudioState) -> Vec<Step> {
    if state.finished.is_some() || state.studio.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();

    // The plan/dispatch phase, decided by the latest `plan` or
    // `dispatch` command message — the same rule the writer's
    // wanted set uses. When `design_gate = required` is active, the
    // opening design state machine owns this phase instead.
    if crate::design_steps::design_gate_active(state) {
        if let Some(step) = crate::design_steps::opening_step(state) {
            out.push(step);
        }
    } else {
        match last_call(state) {
            Some(m) if m.purpose.as_deref() == Some("plan") => {
                let plan = first_plan_after(state, PlanKind::Plan, m.seq);
                let acceptance = first_plan_after(state, PlanKind::Acceptance, m.seq);
                match (plan, acceptance) {
                    // Both published after the request: the producer
                    // owes the dispatch — owed from the second publish
                    // (held while the studio is halted).
                    (Some((s1, t1)), Some((s2, t2))) if state.halted.is_none() => out.push(Step {
                        key: s1.max(s2),
                        label: "dispatch".into(),
                        owner: "producer".into(),
                        command: "backlot dispatch --file <file>".into(),
                        since_ms: t1.max(t2),
                    }),
                    (Some(_), Some(_)) => {}
                    _ => out.push(Step {
                        key: m.seq,
                        label: "plan and acceptance list".into(),
                        owner: "writer".into(),
                        command:
                            "backlot plan publish --kind plan --file <file> (and --kind acceptance)"
                                .into(),
                        since_ms: m.ts_ms,
                    }),
                }
            }
            // A dispatch handed to the director, not yet answered by a
            // task: the director owes the split.
            Some(m) if m.delivered && !state.tasks.values().any(|t| t.created_seq > m.seq) => {
                out.push(Step {
                    key: m.seq,
                    label: "tasks".into(),
                    owner: "director".into(),
                    command:
                        "backlot task new --title <title> --kind <kind> --acceptance-file <file>"
                            .into(),
                    since_ms: m.delivered_ms.unwrap_or(m.ts_ms),
                });
            }
            _ => {}
        }
    }

    for t in state.tasks.values() {
        if t.status.is_terminal() || t.status == TaskStatus::Paused {
            continue;
        }
        // Created and never cast: whoever created it casts it — the
        // director on the split path, the producer when it made the
        // task itself. Old logs carry no `by`: the director is the
        // usual hand. A task whose dependencies are still open — or
        // blocked by an unsigned design gate — owes no cast step.
        if t.casts.is_empty() {
            if state.halted.is_some()
                || !t.open_dependencies(state).is_empty()
                || (crate::design_steps::design_gate_active(state)
                    && state.design_phase() != crate::design::DesignPhase::Signed)
            {
                continue;
            }
            out.push(Step {
                key: t.created_seq,
                label: format!("cast {}", t.id),
                owner: if t.created_by.is_empty() {
                    "director".into()
                } else {
                    t.created_by.clone()
                },
                command: format!("backlot cast --task {} --actor <name> --reason <r>", t.id),
                since_ms: t.created_ts_ms,
            });
            continue;
        }
        match t.status {
            TaskStatus::Running => {
                let (seq, ts) = running_since(t);
                if t.audit_for.is_some() {
                    out.push(Step {
                        key: seq,
                        label: format!("verdict {}", t.id),
                        owner: actor_key(t),
                        command: format!(
                            "backlot verdict --task {} --verdict pass|changes-requested --report -",
                            t.id
                        ),
                        since_ms: ts,
                    });
                } else {
                    out.push(Step {
                        key: seq,
                        label: format!("deliver {}", t.id),
                        owner: actor_key(t),
                        command: format!(
                            "backlot deliver --task {} --commits <A..B> --report <file>",
                            t.id
                        ),
                        since_ms: ts,
                    });
                }
            }
            // The latest delivery still awaits its review. While the
            // cast declares checks the step waits for the stage's
            // records and is then owed from the last `task.checked`
            // — the nudge cannot overtake the delivery notice, which
            // waits on the same records.
            TaskStatus::Delivered => {
                if let Some(d) = t.deliveries.last()
                    && t.review_of(d.n).is_none()
                {
                    let declared: &[CheckDecl] = state
                        .studio
                        .as_ref()
                        .map(|s| s.checks.as_slice())
                        .unwrap_or(&[]);
                    let key_ts = if declared.is_empty() {
                        Some((d.seq, d.ts_ms))
                    } else if t.checks_missing(d.n, declared).is_empty() {
                        t.checked_of(d.n)
                            .max_by_key(|c| c.seq)
                            .map(|c| (c.seq, c.ts_ms))
                    } else {
                        None
                    };
                    if let Some((seq, ts)) = key_ts {
                        out.push(Step {
                            key: seq,
                            label: format!("review {}", t.id),
                            owner: t.reviewer().into(),
                            command: format!(
                                "backlot review --task {} --delivery {} --verdict <verdict> --conclusion <text>",
                                t.id, d.n
                            ),
                            since_ms: ts,
                        });
                    }
                }
            }
            // Past the cap the call is the producer's: accept with
            // the gaps named, rescope or recast.
            TaskStatus::AtCap => {
                let review_trigger = t
                    .reviews
                    .iter()
                    .filter(|r| r.verdict == Verdict::ChangesRequested)
                    .max_by_key(|r| r.seq)
                    .map(|r| (r.seq, r.ts_ms, r.delivery));
                let sup_trigger = t
                    .supervision_events
                    .iter()
                    .filter(|s| {
                        matches!(
                            s.step,
                            crate::state::SupervisionStep::ChangesRequested
                                | crate::state::SupervisionStep::DisputeUphold
                        )
                    })
                    .max_by_key(|s| s.seq)
                    .and_then(|s| {
                        t.latest_supervision
                            .as_ref()
                            .map(|o| (s.seq, s.ts_ms, o.delivery))
                    });
                let trigger = match (review_trigger, sup_trigger) {
                    (Some(a), Some(b)) => Some(if b.0 > a.0 { b } else { a }),
                    (a, b) => a.or(b),
                };
                if let Some((seq, ts, delivery)) = trigger {
                    out.push(Step {
                        key: seq,
                        label: format!("{} at cap", t.id),
                        owner: "producer".into(),
                        command: format!(
                            "backlot review --task {} --delivery {} --verdict partially-accepted --conclusion <text> (or rescope/recast)",
                            t.id, delivery
                        ),
                        since_ms: ts,
                    });
                }
            }
            TaskStatus::Blocked => {
                let (seq, ts) = blocked_since(t);
                out.push(Step {
                    key: seq,
                    label: format!("unblock {}", t.id),
                    owner: t.reviewer().into(),
                    command: format!("backlot task resume --task {} --reason <r>", t.id),
                    since_ms: ts,
                });
            }
            _ => {}
        }
    }

    // The report chain once every task is terminal: the director's
    // node report — the producer's own when it cast every task
    // itself — then the producer's relay to the user, then the
    // user's `studio finish`.
    let last_close = (!state.tasks.is_empty()
        && state.tasks.values().all(|t| t.status.is_terminal()))
    .then(|| {
        state
            .tasks
            .values()
            .map(|t| (closed_seq(t), t.closed_ts_ms.unwrap_or(t.last_ts_ms)))
            .max_by_key(|(s, _)| *s)
    })
    .flatten();
    if let Some((close_seq, close_ts)) = last_close {
        let producer_ran = state.tasks.values().all(|t| {
            if t.casts.is_empty() {
                t.created_by == "producer"
            } else {
                t.casts.iter().all(|c| c.by == "producer")
            }
        });
        let owner = if producer_ran { "producer" } else { "director" };
        if !state
            .reports
            .iter()
            .any(|r| r.from == owner && r.seq > close_seq)
        {
            out.push(Step {
                key: close_seq,
                label: "node report".into(),
                owner: owner.into(),
                command: "backlot report --node <node> --file <file>".into(),
                since_ms: close_ts,
            });
        }
        if let Some(r) = state
            .reports
            .iter()
            .find(|r| r.to == "user" && r.seq > close_seq)
        {
            out.push(Step {
                key: r.seq,
                label: "finish".into(),
                owner: "user".into(),
                command: "backlot studio finish --reason <reason>".into(),
                since_ms: r.ts_ms,
            });
            // Once the producer has reported the studio ready to
            // finish, a retro is owed it — a gentle reminder through
            // the ordinary one-nudge machinery, never a gate on
            // `studio finish`. Any node-`retro` report clears it,
            // whether or not the person went on to finish.
            if !state.reports.iter().any(|x| x.node == "retro") {
                out.push(Step {
                    key: r.seq,
                    label: "retro".into(),
                    owner: "producer".into(),
                    command: "backlot report --node retro --file <file>".into(),
                    since_ms: r.delivered_ms.unwrap_or(r.ts_ms),
                });
            }
        }
    }

    // A report handed to the producer and never relayed on: the
    // producer owes the user a report after the latest one
    // delivered to it.
    if let Some(r) = state
        .reports
        .iter()
        .rev()
        .find(|r| r.to == "producer" && r.delivered)
        && !state
            .reports
            .iter()
            .any(|a| a.to == "user" && a.seq > r.seq)
    {
        out.push(Step {
            key: r.seq,
            label: "report to user".into(),
            owner: "producer".into(),
            command: "backlot report --node <node> --file <file>".into(),
            since_ms: r.delivered_ms.unwrap_or(r.ts_ms),
        });
    }

    for consult in crate::wanted::owed_consults(state) {
        out.push(Step {
            key: consult.seq,
            label: format!("answer to consult {}", consult.seq),
            owner: "supervisor".into(),
            command: format!(
                "backlot tell {} --answer {} --file <file>",
                crate::wanted::consult_target(consult),
                consult.seq
            ),
            since_ms: consult.delivered_ms.unwrap_or(consult.ts_ms),
        });
    }

    // A start a `[limits]` cap still holds owes nothing — no step,
    // so no nudge and no `owed` attention can name a terminal that
    // does not exist. A live role's obligation ages from the later
    // of its ordinary since and its latest start: the wait under
    // the cap did not run the clock.
    let held = crate::limits::held(state);
    out.retain_mut(|s| {
        if held.contains_key(&s.owner) {
            return false;
        }
        if let Some(r) = state.roles.get(&s.owner)
            && r.lifecycle() == RoleLifecycle::Live
        {
            s.since_ms = s.since_ms.max(r.since_ms);
        }
        true
    });

    out.sort_by_key(|s| s.key);
    out
}
