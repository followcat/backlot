//! Stage-initiated supervisor trouble consultations.
//!
//! When a studio carries `[supervisor]`, the stage queues one consult
//! to `supervisor` (`from = "stage"`, `for = <role>`) for:
//! - a below-cap `changes-requested` review sending a task back for rework;
//! - an open `stalled`, `looping`, or `no progress` attention on an
//!   actor or the director.
//!
//! Bounded per event (`source_seq`), to at most one open stage consult
//! per task or role, and to `STAGE_CONSULT_CAP` (3) stage consults per
//! task, or per role for the director, which has no task. Closes
//! unanswered consults when the task closes or the target role is
//! released.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::{EventKind, LOOPING, NO_PROGRESS, STALLED, Verdict};
use backlot_model::state::{Message, RoleLifecycle, StudioState, Task, TaskStatus, actor_task};
use backlot_model::wanted::{
    STAGE_CONSULT_CAP, consult_answered, consult_target, owed_consults, stage_consult_open_for,
    stage_consults_for_role, stage_consults_for_task,
};

use crate::cli::Fail;
use crate::store::{self, Pending, PendingFile};
use crate::trouble_body::{rework_body, stuck_body};

/// One stage-initiated consult owed to `supervisor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageConsult {
    /// Review or attention seq that triggered this consult.
    pub source_seq: u64,
    /// Role the supervisor should answer with `--answer`.
    pub for_role: String,
    /// Full self-contained markdown prompt for the supervisor.
    pub body: String,
}

fn has_supervisor(state: &StudioState) -> bool {
    state
        .studio
        .as_ref()
        .and_then(|s| s.roles.supervisor.as_ref())
        .is_some()
}

fn is_role_released(state: &StudioState, role: &str) -> bool {
    state
        .roles
        .get(role)
        .is_some_and(|r| r.lifecycle() == RoleLifecycle::Closed && !r.held)
}

fn already_consulted(state: &StudioState, source_seq: u64) -> bool {
    state.messages.iter().any(|m| {
        m.to == "supervisor"
            && m.purpose.as_deref() == Some("consult")
            && m.from == "stage"
            && m.source_seq == Some(source_seq)
    })
}

fn current_actor_role(task: &Task) -> Option<String> {
    if task.cast.is_none() || task.casts.is_empty() {
        return None;
    }
    Some(format!("actor-{}-c{}", task.id, task.casts.len()))
}

/// Stage-initiated trouble consults currently owed to `supervisor`.
///
/// Pure with respect to `state`: caller persists returned items and
/// deduplicates across ticks by `source_seq`.
pub(crate) fn owed(state: &StudioState, dir: &Path) -> Vec<StageConsult> {
    if !has_supervisor(state) || state.finished.is_some() {
        return Vec::new();
    }

    let mut candidates: Vec<StageConsult> = Vec::new();

    for task in state.tasks.values() {
        if task.status != TaskStatus::Running {
            continue;
        }
        let Some(role) = current_actor_role(task) else {
            continue;
        };
        if is_role_released(state, &role) {
            continue;
        }
        let Some(review) = task.reviews.last() else {
            continue;
        };
        if review.verdict != Verdict::ChangesRequested {
            continue;
        }
        let Some(deliv) = task.deliveries.last() else {
            continue;
        };
        if deliv.n != review.delivery || task.deliveries.iter().any(|d| d.seq > review.seq) {
            continue;
        }
        if already_consulted(state, review.seq) {
            continue;
        }
        candidates.push(StageConsult {
            source_seq: review.seq,
            for_role: role.clone(),
            body: rework_body(dir, task, &role, deliv, review),
        });
    }

    for attn in state.open_attention() {
        if !matches!(attn.reason.as_str(), STALLED | LOOPING | NO_PROGRESS) {
            continue;
        }
        let task_id = actor_task(&attn.role);
        if task_id.is_none() && attn.role != "director" {
            continue;
        }
        if let Some(tid) = task_id {
            let Some(task) = state.tasks.get(tid) else {
                continue;
            };
            if task.status.is_terminal() || current_actor_role(task).as_deref() != Some(&attn.role)
            {
                continue;
            }
        }
        if is_role_released(state, &attn.role) || already_consulted(state, attn.seq) {
            continue;
        }
        candidates.push(StageConsult {
            source_seq: attn.seq,
            for_role: attn.role.clone(),
            body: stuck_body(dir, state, attn),
        });
    }

    candidates.sort_by_key(|c| c.source_seq);

    let mut pending_roles: BTreeSet<String> = BTreeSet::new();
    let mut pending_tasks: BTreeSet<String> = BTreeSet::new();
    let mut task_counts: BTreeMap<String, u32> = BTreeMap::new();
    let mut out = Vec::new();

    for c in candidates {
        let task = actor_task(&c.for_role);
        if stage_consult_open_for(state, task, &c.for_role)
            || pending_roles.contains(&c.for_role)
            || task.is_some_and(|t| pending_tasks.contains(t))
        {
            continue;
        }
        if let Some(tid) = task {
            let count = *task_counts
                .entry(tid.to_string())
                .or_insert_with(|| stage_consults_for_task(state, tid));
            if count >= STAGE_CONSULT_CAP {
                continue;
            }
            task_counts.insert(tid.to_string(), count + 1);
            pending_tasks.insert(tid.to_string());
        } else if stage_consults_for_role(state, &c.for_role) >= STAGE_CONSULT_CAP {
            // A role with no task (the director) has the same cap, counted
            // per role: repeated stalls must not ask without bound.
            continue;
        }
        pending_roles.insert(c.for_role.clone());
        out.push(c);
    }

    out
}

/// Build the pending `consult-answer` event and `messages/<seq>-consult-closed.md`
/// file closing consult `consult_seq` for `to`.
pub(crate) fn closed_consult_pending(
    seq: u64,
    consult_seq: u64,
    to: String,
    body: String,
) -> Pending {
    let dest = format!("messages/{seq}-consult-closed.md");
    Pending {
        event: backlot_model::NewEvent::new(
            EventBy::role("stage"),
            EventKind::MessageQueued {
                to,
                file: Some(dest.clone()),
                purpose: Some("consult-answer".into()),
                source_seq: Some(consult_seq),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        files: vec![PendingFile {
            src: Path::new("/dev/null").to_path_buf(),
            dest,
            append: Some(body),
        }],
    }
}

/// Why an unanswered stage consult must close without an answer, if its
/// task closed or target role was released.
pub(crate) fn closure_reason(state: &StudioState, consult: &Message) -> Option<&'static str> {
    if consult.from != "stage"
        || consult.to != "supervisor"
        || consult.purpose.as_deref() != Some("consult")
        || consult.dropped
        || consult_answered(state, consult.seq)
    {
        return None;
    }
    let target = consult_target(consult);
    if state.finished.is_some() {
        return Some("The studio finished");
    }
    if let Some(tid) = actor_task(target) {
        match state.tasks.get(tid) {
            None => return Some("The task no longer exists"),
            Some(task) if task.status.is_terminal() => return Some("The task closed"),
            Some(task) if current_actor_role(task).as_deref() != Some(target) => {
                return Some("The role was replaced");
            }
            Some(_) => {}
        }
    }
    if is_role_released(state, target) {
        return Some("The role was released");
    }
    None
}

/// Close any unanswered stage consults whose task closed or whose role
/// was released before the supervisor answered. Returns `true` when one
/// or more closure records were appended.
pub(crate) fn close_stale(dir: &Path, state: &StudioState) -> Result<bool, Fail> {
    if !dir.join("events.jsonl").is_file() {
        return Ok(false);
    }
    let any_owed = owed_consults(state)
        .into_iter()
        .any(|c| closure_reason(state, c).is_some());
    if !any_owed {
        return Ok(false);
    }
    let recorded = store::append_many(dir, |fresh, first_seq| {
        let mut out = Vec::new();
        let mut offset = 0u64;
        for consult in owed_consults(fresh) {
            let Some(why) = closure_reason(fresh, consult) else {
                continue;
            };
            let seq = first_seq + offset;
            offset += 1;
            let target = consult_target(consult).to_string();
            let body = format!(
                "# consult {} closed\n\n{why}, so consult #{} (for `{target}`) is closed without an answer.\n",
                consult.seq, consult.seq
            );
            out.push(closed_consult_pending(seq, consult.seq, target, body));
        }
        Ok::<_, Fail>(out)
    })
    .map_err(Fail::from)?;
    Ok(!recorded.is_empty())
}

/// Atomically write `messages/<seq>-consult.md` and append a
/// stage-initiated `consult` to `supervisor`. Returns `false` if a
/// concurrent writer already satisfied or bounded it.
pub(crate) fn queue_consult(dir: &Path, c: StageConsult) -> Result<bool, Fail> {
    if !dir.join("events.jsonl").is_file() {
        return Err(Fail::refused("studio archived"));
    }
    let StageConsult {
        source_seq,
        for_role,
        body,
    } = c;
    let recorded = store::append_many(dir, move |fresh, first_seq| {
        let task = actor_task(&for_role);
        if !has_supervisor(fresh)
            || fresh.finished.is_some()
            || already_consulted(fresh, source_seq)
            || stage_consult_open_for(fresh, task, &for_role)
            || task.is_some_and(|tid| stage_consults_for_task(fresh, tid) >= STAGE_CONSULT_CAP)
            || (task.is_none() && stage_consults_for_role(fresh, &for_role) >= STAGE_CONSULT_CAP)
        {
            return Ok(Vec::new());
        }
        let dest = format!("messages/{first_seq}-consult.md");
        Ok::<_, Fail>(vec![Pending {
            event: backlot_model::NewEvent::new(
                EventBy::role("stage"),
                EventKind::MessageQueued {
                    to: "supervisor".into(),
                    file: Some(dest.clone()),
                    purpose: Some("consult".into()),
                    source_seq: Some(source_seq),
                    about: None,
                    for_role: Some(for_role),
                    prompt: None,
                },
            ),
            files: vec![PendingFile {
                src: Path::new("/dev/null").to_path_buf(),
                dest,
                append: Some(body),
            }],
        }])
    })
    .map_err(Fail::from)?;
    Ok(!recorded.is_empty())
}
