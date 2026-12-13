//! Nudges (S9a): the pass that turns an owed step into a message.
//! [`next_steps`] says what the ledger still owes and who owes it;
//! this pass watches the owner's idleness — ledger-live, terminal
//! up, latest work sample `waiting`, nothing undelivered queued for
//! it and no send in flight — and once the idle stretch and the
//! step's own age both pass `nudge_after_s` queues one `nudge`
//! message, ever, with the step's key as `source_seq`. Still owed
//! and still idle `escalate_after_s` after that nudge was
//! delivered, the step raises one `owed` attention on the owner —
//! cleared once no owed step of the owner still carries a delivered
//! nudge (the escalated step is done, whatever it owes next) or the
//! owner is no longer wanted. A step the user owes is shown, never
//! pushed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use backlot_model::event::EventKind;
use backlot_model::state::{RoleLastEvent, StudioState, actor_task};
use backlot_model::steps::{Step, ask_answer_restart_ms, ask_hold, next_steps, owed_detail};
use backlot_model::summary::Work;

use crate::act::record;
use crate::cli::Fail;
use crate::daemon::Stage;
use crate::reasons;
use crate::reconcile::{self, LiveTerminal};

/// What the pass decided. Files are written before their
/// `message.queued` lands — the same crash order the notices keep.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Move {
    /// Write `messages/<key>-nudge.md`, then queue the nudge.
    Nudge { step: Step },
    /// Write the firmer `messages/<key>-again.md`, then queue it —
    /// the actor's delivery step's second nudge, for the same key.
    NudgeAgain { step: Step },
    /// Raise one `owed` attention on the still-idle owner.
    Raise { role: String, detail: String },
    /// Clear an open attention that no longer stands, with the
    /// `attention.cleared` reason.
    Clear { seq: u64, reason: &'static str },
}

/// An undelivered message or report aimed at the role — the idle
/// rule's "nothing queued for it". A dropped message is done, not
/// pending: it stays out.
pub(crate) fn queued_for(state: &StudioState, role: &str) -> bool {
    state
        .messages
        .iter()
        .any(|m| m.to == role && !m.delivered && !m.dropped)
        || state.reports.iter().any(|r| r.to == role && !r.delivered)
}

/// The step's latest nudge message — any queued, whatever became of
/// it. The latest, not the first, so an actor's second nudge restarts
/// the escalation clock from its own delivery.
fn nudge_for(state: &StudioState, key: u64) -> Option<&backlot_model::state::Message> {
    state
        .messages
        .iter()
        .rev()
        .find(|m| m.source_seq == Some(key) && m.purpose.as_deref() == Some("nudge"))
}

/// `attention.cleared` reason: the owed step's owner wrote to the
/// ledger after the escalation.
pub(crate) const ROLE_ACTIVE: &str = "role active again";
/// `attention.cleared` reason: the refused role has since been handed
/// new work.
pub(crate) const ROLE_MOVED_ON: &str = "role moved on";
/// `attention.cleared` reason: the step is held while the person owes
/// an answer to its owner (or, for a director, to the producer relay).
pub(crate) const WAITING_ON_USER: &str = "waiting on the user";

/// Was a message or report delivered to `role` after `ts_ms`?
fn delivered_since(state: &StudioState, role: &str, ts_ms: u64) -> bool {
    let after = |d: Option<u64>| d.is_some_and(|d| d > ts_ms);
    state
        .messages
        .iter()
        .any(|m| m.to == role && m.delivered && after(m.delivered_ms))
        || state
            .reports
            .iter()
            .any(|r| r.to == role && r.delivered && after(r.delivered_ms))
}

/// The delivery step of a running task — the one obligation an actor
/// can sit at its prompt and never discharge. `None` for every other
/// step, which keeps today's body and one-nudge rule.
fn delivery_task(step: &Step) -> Option<&str> {
    let task = actor_task(&step.owner)?;
    step.command
        .starts_with(&format!("backlot deliver --task {task} "))
        .then_some(task)
}

fn verdict_task(step: &Step) -> Option<&str> {
    let task = actor_task(&step.owner)?;
    step.command
        .starts_with(&format!("backlot verdict --task {task} "))
        .then_some(task)
}

/// The body the nudge file carries: what is owed, the command that
/// discharges it, and where a question or a wait goes. An actor's
/// delivery or audit-verdict step gets the directive form — name the task,
/// keep working until the closing verb lands, do not end the turn on a
/// progress line, and a block goes to the task's reviewer.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn nudge_body(state: &StudioState, step: &Step) -> String {
    nudge_body_in(state, None, step)
}

/// [`nudge_body`] with the studio dir the `## Studio delta` footer reads
/// its previous wake from (S7-4a); `None` keeps the footer's reduced-state
/// fallback.
pub(crate) fn nudge_body_in(state: &StudioState, dir: Option<&Path>, step: &Step) -> String {
    crate::wake_digest::attach_to(state, dir, &step.owner, nudge_body_text(state, step))
}

fn nudge_body_text(state: &StudioState, step: &Step) -> String {
    if let Some(task) = delivery_task(step) {
        let reviewer = reviewer_of(state, task);
        return format!(
            "# {label} is owed\n\nTask `{task}` is running and its delivery is yours:\n\n    {command}\n\nKeep working until that command lands; do not end the turn with a `backlot progress` line. If something blocks you, say why with `backlot tell {reviewer} --file <file>` — the stage reads the ledger, so a message there reaches whoever can unblock you.\n",
            label = step.label,
            task = task,
            command = step.command,
        );
    }
    if let Some(task) = verdict_task(step) {
        let reviewer = reviewer_of(state, task);
        return format!(
            "# {label} is owed\n\nAudit task `{task}` is running and its verdict is yours:\n\n    {command}\n\nKeep working until `backlot verdict` lands; do not end the turn with a `backlot progress` line. If something blocks you, say why with `backlot tell {reviewer} --file <file>` — the stage reads the ledger, so a message there reaches whoever can unblock you.\n",
            label = step.label,
            task = task,
            command = step.command,
        );
    }
    format!(
        "# {label} is owed\n\nThe ledger still owes {label} — the step is yours:\n\n    {command}\n\nA question or a wait on something the ledger cannot see goes through `backlot tell <role> --file <file>` — the stage reads the ledger, so a message there reaches whoever can unblock you.\n",
        label = step.label,
        command = step.command,
    )
}

/// Who a blocked actor tells: the task's reviewer, else the producer.
fn reviewer_of<'a>(state: &'a StudioState, task: &str) -> &'a str {
    state
        .tasks
        .get(task)
        .map(|t| t.reviewer())
        .unwrap_or("producer")
}

/// The second nudge body: the same step, said as a directive — keep
/// working until the delivery lands, do not end the turn on a
/// progress line, and a block goes to the task's reviewer by name.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn nudge_body_second(state: &StudioState, step: &Step) -> String {
    nudge_body_second_in(state, None, step)
}

/// [`nudge_body_second`] with the studio dir the `## Studio delta` footer
/// reads its previous wake from (S7-4a); `None` keeps the reduced-state
/// fallback.
pub(crate) fn nudge_body_second_in(state: &StudioState, dir: Option<&Path>, step: &Step) -> String {
    crate::wake_digest::attach_to(state, dir, &step.owner, nudge_body_second_text(state, step))
}

fn nudge_body_second_text(state: &StudioState, step: &Step) -> String {
    let reviewer = delivery_task(step).map_or("producer", |task| reviewer_of(state, task));
    format!(
        "# {label} is still owed\n\nYou answered the last nudge and went back to your prompt, but the ledger still owes {label} — the step is yours:\n\n    {command}\n\nKeep working until that command lands; do not end the turn with a `backlot progress` line. If something blocks you, say why with `backlot tell {reviewer} --file <file>` — the stage reads the ledger, so a message there reaches whoever can unblock you.\n",
        label = step.label,
        command = step.command,
    )
}

/// Whether the actor's delivery step already earned its second nudge:
/// two `nudge` messages share the step's `source_seq`.
fn second_sent(state: &StudioState, key: u64) -> bool {
    state
        .messages
        .iter()
        .filter(|m| m.source_seq == Some(key) && m.purpose.as_deref() == Some("nudge"))
        .count()
        > 1
}

/// The ledger activity that counts for `role`: on an actor's delivery
/// step (`ignore_progress`), bare idle `role.progress` never counts,
/// while `job:` progress (already in `last_act_by_role`) and any
/// `role.progress` written while `Working` (`working_progress`) do.
fn act_ts(
    state: &StudioState,
    role: &str,
    ignore_progress: bool,
    working_progress: &impl Fn(&str) -> Option<RoleLastEvent>,
) -> u64 {
    let map = if ignore_progress {
        &state.last_act_by_role
    } else {
        &state.last_by_role
    };
    let ledger_ts = map.get(role).map_or(0, |last| last.ts_ms);
    if ignore_progress {
        ledger_ts.max(working_progress(role).map_or(0, |last| last.ts_ms))
    } else {
        ledger_ts
    }
}

/// Did `role` record any ledger event after `seq` that counts — the
/// same `ignore_progress` rule as [`act_ts`]?
fn acted_since(
    state: &StudioState,
    role: &str,
    seq: u64,
    ignore_progress: bool,
    working_progress: &impl Fn(&str) -> Option<RoleLastEvent>,
) -> bool {
    let map = if ignore_progress {
        &state.last_act_by_role
    } else {
        &state.last_by_role
    };
    let ledger_after = map.get(role).is_some_and(|last| last.seq > seq);
    if ignore_progress {
        ledger_after || working_progress(role).is_some_and(|last| last.seq > seq)
    } else {
        ledger_after
    }
}

/// The moves the state calls for. `idle` answers the role's current
/// idle-stretch start — `None` while it is not idle — and `moved` the
/// last time its work-area probe saw a change, so the caller owns the
/// stretch and probe bookkeeping and this stays pure. At most one
/// nudge per owner per plan: a second owed step waits for the first's
/// delivery, which makes the owner not idle anyway.
#[cfg(test)]
pub fn plan(
    state: &StudioState,
    wanted: &BTreeSet<String>,
    idle: impl Fn(&str) -> Option<u64>,
    moved: impl Fn(&str) -> Option<u64>,
    working_progress: impl Fn(&str) -> Option<RoleLastEvent>,
    now_ms: u64,
) -> Vec<Move> {
    plan_with_floor(state, wanted, idle, moved, working_progress, now_ms, 0)
}

pub(crate) fn plan_with_floor(
    state: &StudioState,
    wanted: &BTreeSet<String>,
    idle: impl Fn(&str) -> Option<u64>,
    moved: impl Fn(&str) -> Option<u64>,
    working_progress: impl Fn(&str) -> Option<RoleLastEvent>,
    now_ms: u64,
    floor_ms: u64,
) -> Vec<Move> {
    let steps = next_steps(state);
    let mut out = Vec::new();
    let mut nudged_now: BTreeSet<String> = BTreeSet::new();
    for s in &steps {
        if s.owner == "user" {
            continue;
        }
        // A person-facing ask holds the whole step: no first nudge, no
        // second nudge and no escalation while the person owes the answer.
        if ask_hold(state, s).is_some() {
            continue;
        }
        let nudge_ms = state.nudge_after_ms(&s.owner);
        let escalate_ms = state.escalate_after_ms(&s.owner);
        // An actor's delivery step ignores bare idle `role.progress` and
        // reads `job:` progress, progress written while `Working`, and
        // the work-area probe instead.
        let ignore_progress = delivery_task(s).is_some();
        let worked_ms = |role: &str| {
            if ignore_progress {
                act_ts(state, role, true, &working_progress).max(moved(role).unwrap_or(0))
            } else {
                act_ts(state, role, false, &working_progress)
            }
        };
        let answer_restart = ask_answer_restart_ms(state, s).unwrap_or(0);
        match nudge_for(state, s.key) {
            Some(m) if m.delivered => {
                let delivered = m.delivered_ms.unwrap_or(m.ts_ms).max(floor_ms);
                // An actor's delivery step earns one firmer nudge: the
                // first was delivered, nothing that counts landed since,
                // and it sat idle past `nudge_after_s` again. Real work
                // or qualifying progress since the nudge cancels it.
                let worked_since = ignore_progress && worked_ms(&s.owner) >= delivered;
                if ignore_progress
                    && !worked_since
                    && !second_sent(state, s.key)
                    && idle(&s.owner).is_some_and(|stretch| {
                        now_ms.saturating_sub(
                            delivered.max(stretch).max(answer_restart).max(floor_ms),
                        ) >= nudge_ms
                    })
                {
                    out.push(Move::NudgeAgain { step: s.clone() });
                    continue;
                }
                // The nudge landed `escalate_after_s` ago, and the
                // owner has done nothing that counts for as long —
                // still owed, still idle: the user's step now.
                let quiet_since = delivered
                    .max(worked_ms(&s.owner))
                    .max(answer_restart)
                    .max(floor_ms);
                if now_ms.saturating_sub(quiet_since) >= escalate_ms
                    && idle(&s.owner).is_some()
                    && !state
                        .open_attention()
                        .any(|a| a.role == s.owner && a.reason == reasons::OWED)
                {
                    out.push(Move::Raise {
                        role: s.owner.clone(),
                        detail: owed_detail(s),
                    });
                }
            }
            // Queued but not delivered — its clock starts on delivery.
            Some(_) => {}
            None => {
                if nudged_now.contains(&s.owner) {
                    continue;
                }
                let Some(stretch) = idle(&s.owner) else {
                    continue;
                };
                let after = if ignore_progress {
                    s.since_ms
                        .max(answer_restart)
                        .max(stretch)
                        .max(worked_ms(&s.owner))
                        .max(floor_ms)
                } else {
                    s.since_ms.max(answer_restart).max(stretch).max(floor_ms)
                };
                if now_ms.saturating_sub(after) >= nudge_ms {
                    out.push(Move::Nudge { step: s.clone() });
                    nudged_now.insert(s.owner.clone());
                }
            }
        }
    }
    // An `owed` attention stands only while its role is wanted and
    // some owed step still carries a delivered nudge — the step it
    // escalated. A newer step, not yet nudged, does not hold it up.
    // An owner that wrote to the ledger after the raise is working
    // again: the attention clears unless the owner has since sat idle
    // a whole escalation window, when it stands as the re-escalation.
    for a in state.open_attention().filter(|a| a.reason == reasons::OWED) {
        let escalate_ms = state.escalate_after_ms(&a.role);
        // The escalated step decides whether progress counts here: for
        // an actor's delivery step it must be `job:` or written while
        // `Working`.
        let ignore_progress = steps.iter().any(|s| {
            s.owner == a.role
                && nudge_for(state, s.key).is_some_and(|m| m.delivered)
                && delivery_task(s).is_some()
        });
        let nudged = steps
            .iter()
            .any(|s| s.owner == a.role && nudge_for(state, s.key).is_some_and(|m| m.delivered));
        // A work-area move after the raise is work too, wherever the
        // ledger is silent.
        let moved_after = ignore_progress && moved(&a.role).is_some_and(|t| t > a.ts_ms);
        let held = steps.iter().any(|s| {
            s.owner == a.role && ask_hold(state, s).is_some() && owed_detail(s) == a.detail
        });
        if held {
            out.push(Move::Clear {
                seq: a.seq,
                reason: WAITING_ON_USER,
            });
        } else if !wanted.contains(&a.role) || !nudged {
            out.push(Move::Clear {
                seq: a.seq,
                reason: "done",
            });
        } else if (acted_since(state, &a.role, a.seq, ignore_progress, &working_progress)
            || moved_after)
            && (idle(&a.role).is_none()
                || now_ms.saturating_sub(act_ts(
                    state,
                    &a.role,
                    ignore_progress,
                    &working_progress,
                )) < escalate_ms)
        {
            out.push(Move::Clear {
                seq: a.seq,
                reason: ROLE_ACTIVE,
            });
        }
    }
    // An `outward action` refusal is the role's own record of what the
    // guard stopped; the role was told to ask if it still needs the
    // command. It clears as `role moved on` once the role writes to the
    // ledger again after it — its turn's next `progress`, a `tell`, a
    // publish, or the `role.refused` of a later attempt — and also once
    // the stage hands it new work, since deliveries only reach an idle
    // role and the refused turn is over by then.
    for a in state
        .open_attention()
        .filter(|a| a.reason == backlot_model::event::OUTWARD_ACTION)
    {
        if acted_since(state, &a.role, a.seq, false, &working_progress)
            || delivered_since(state, &a.role, a.ts_ms)
        {
            out.push(Move::Clear {
                seq: a.seq,
                reason: ROLE_MOVED_ON,
            });
        }
    }
    out
}

impl Stage {
    /// The nudge pass ahead of the outbox: refresh every recorded
    /// role's idle stretch, then carry out the moves `plan` calls
    /// for. The stretch map is in-memory — a restart starts every
    /// role's idle over, while the nudge's ledger `source_seq` keeps
    /// the once-ever rule across it.
    pub(crate) fn nudge(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        live: &[LiveTerminal],
        now_ms: u64,
    ) -> Result<(), Fail> {
        let machine = state.studio.as_ref().and_then(|s| s.machine.as_deref());
        if self.is_machine_down(machine) {
            return Ok(());
        }
        let floor_ms = self.line_up_since(machine);
        let mut idle: BTreeMap<String, u64> = BTreeMap::new();
        for (key, role) in &state.roles {
            let pair = (studio.to_string(), key.clone());
            let was_working = self.work.borrow().get(&pair).copied() == Some(Work::Working);
            self.observe_progress(studio, state, key, was_working);
            let terminal_live = reconcile::terminal_name(studio, key)
                .is_some_and(|name| live.iter().any(|t| t.name == name));
            let is_idle = role.live
                && terminal_live
                && self.work.borrow().get(&pair).copied() == Some(Work::Waiting)
                && !self.sending.borrow().contains_key(&pair)
                && !queued_for(state, key);
            let mut map = self.idle_since.borrow_mut();
            if is_idle {
                let since = map.entry(pair).or_insert(now_ms);
                *since = (*since).max(floor_ms);
                idle.insert(key.clone(), *since);
            } else {
                map.remove(&pair);
            }
        }
        let wanted = reconcile::wanted(studio, state, now_ms);
        let moved = |role: &str| {
            self.liveness
                .borrow()
                .get(&(studio.to_string(), role.to_string()))
                .and_then(|ev| ev.work_area_moved_ms())
                .map(|t| t.max(floor_ms))
        };
        let working_progress = |role: &str| {
            self.working_progress
                .borrow()
                .get(&(studio.to_string(), role.to_string()))
                .cloned()
        };
        for mv in plan_with_floor(
            state,
            &wanted,
            |r| idle.get(r).copied(),
            moved,
            working_progress,
            now_ms,
            floor_ms,
        ) {
            match mv {
                Move::Nudge { step } => {
                    let dest = format!("messages/{}-nudge.md", step.key);
                    let path = dir.join(&dest);
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| Fail::refused(format!("nudge file: {e}")))?;
                    }
                    std::fs::write(&path, nudge_body_in(state, Some(dir), &step))
                        .map_err(|e| Fail::refused(format!("nudge file: {e}")))?;
                    record(
                        dir,
                        EventKind::MessageQueued {
                            to: step.owner.clone(),
                            file: Some(dest),
                            purpose: Some("nudge".into()),
                            source_seq: Some(step.key),
                            about: None,
                            for_role: None,
                            prompt: None,
                        },
                    )?;
                    eprintln!(
                        "stage: nudge {} ({}) queued for {}",
                        step.key, step.label, step.owner
                    );
                }
                Move::NudgeAgain { step } => {
                    let dest = format!("messages/{}-again.md", step.key);
                    let path = dir.join(&dest);
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| Fail::refused(format!("nudge file: {e}")))?;
                    }
                    std::fs::write(&path, nudge_body_second_in(state, Some(dir), &step))
                        .map_err(|e| Fail::refused(format!("nudge file: {e}")))?;
                    record(
                        dir,
                        EventKind::MessageQueued {
                            to: step.owner.clone(),
                            file: Some(dest),
                            purpose: Some("nudge".into()),
                            source_seq: Some(step.key),
                            about: None,
                            for_role: None,
                            prompt: None,
                        },
                    )?;
                    eprintln!(
                        "stage: second nudge {} ({}) queued for {}",
                        step.key, step.label, step.owner
                    );
                }
                Move::Raise { role, detail } => {
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: role.clone(),
                            reason: reasons::OWED.into(),
                            detail,
                            needs_user: false,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                    crate::stagelog::stage_log!("{role} still owes a step — escalated");
                }
                Move::Clear { seq, reason } => {
                    record(
                        dir,
                        EventKind::AttentionCleared {
                            target: seq,
                            reason: Some(reason.into()),
                        },
                    )?;
                }
            }
        }
        Ok(())
    }
}
