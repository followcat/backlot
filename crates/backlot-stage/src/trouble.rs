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
//! task. Closes unanswered consults when the task closes or the target
//! role is released.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::{EventKind, LOOPING, NO_PROGRESS, STALLED, Verdict};
use backlot_model::state::{
    Attention, DeliveryRecord, Message, ReviewRecord, RoleLifecycle, StudioState, Task, TaskStatus,
    actor_task,
};
use backlot_model::wanted::{
    STAGE_CONSULT_CAP, consult_answered, consult_target, owed_consults, stage_consult_open_for,
    stage_consults_for_task,
};

use crate::cli::Fail;
use crate::msg_show_fmt::format_findings;
use crate::store::{self, Pending, PendingFile};
use crate::verdict_notice::findings_file;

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

fn delivery_summary(dir: &Path, deliv: &DeliveryRecord) -> String {
    let range = if deliv.commits.is_empty() {
        "empty commit range".to_string()
    } else {
        format!("`{}`", deliv.commits)
    };
    if deliv.report.is_empty() {
        format!("d{} ({range})", deliv.n)
    } else {
        format!(
            "d{} ({range}; report `{}`)",
            deliv.n,
            dir.join(&deliv.report).display()
        )
    }
}

fn append_task_context(out: &mut String, dir: &Path, task: &Task) {
    let _ = writeln!(out, "Task: `{}` — {}", task.id, task.title);
    if task.acceptance.is_empty() {
        let _ = writeln!(out, "Acceptance: none");
    } else {
        let _ = writeln!(
            out,
            "Acceptance: `{}`",
            dir.join(&task.acceptance).display()
        );
    }
    match task.deliveries.last() {
        Some(deliv) => {
            let _ = writeln!(out, "Latest delivery: {}", delivery_summary(dir, deliv));
        }
        None => {
            let _ = writeln!(out, "Latest delivery: none yet");
        }
    }
}

fn append_answer_guidance(out: &mut String, role: &str, verb: &str) {
    let _ = write!(
        out,
        "\n## What to answer\n\n\
         Advise `{role}` with a concrete next step {verb} (not a review). Reply with:\n\n\
         `backlot tell {role} --answer <seq> --file <file>`\n"
    );
}

fn rework_body(
    dir: &Path,
    task: &Task,
    role: &str,
    deliv: &DeliveryRecord,
    review: &ReviewRecord,
) -> String {
    let mut out = format!("# trouble consult: {} (rework)\n\n", task.id);
    let _ = writeln!(out, "Target role: `{role}`");
    let _ = writeln!(
        out,
        "Trigger: rework (review #{}, d{})",
        review.seq, deliv.n
    );
    append_task_context(&mut out, dir, task);

    let _ = writeln!(out, "\n## Director review\n");
    let conclusion = review.conclusion.trim();
    if conclusion.is_empty() {
        let _ = writeln!(out, "Conclusion: (none)");
    } else {
        let _ = writeln!(out, "Conclusion: {conclusion}");
    }
    if let Some(path) = findings_file(dir, review.seq) {
        let _ = writeln!(out, "Findings file: `{}`", path.display());
    }
    if review.findings.is_empty() {
        let _ = writeln!(out, "Findings: none");
    } else {
        let _ = write!(
            out,
            "\n{}",
            format_findings(&task.id, review.delivery, &review.findings)
        );
    }
    append_answer_guidance(&mut out, role, "for this rework round");
    out
}

fn stuck_body(dir: &Path, state: &StudioState, attn: &Attention) -> String {
    let mut out = format!("# trouble consult: {} ({})\n\n", attn.role, attn.reason);
    let _ = writeln!(out, "Target role: `{}`", attn.role);
    if let Some(tid) = actor_task(&attn.role)
        && let Some(task) = state.tasks.get(tid)
    {
        append_task_context(&mut out, dir, task);
    } else {
        let _ = writeln!(out, "Scope: studio-wide role (`{}`)", attn.role);
        let active: Vec<&Task> = state
            .tasks
            .values()
            .filter(|t| !t.status.is_terminal())
            .collect();
        if !active.is_empty() {
            let _ = writeln!(out, "\n## Active tasks\n");
            for task in active {
                let acc = if task.acceptance.is_empty() {
                    "none".to_string()
                } else {
                    dir.join(&task.acceptance).display().to_string()
                };
                let range = task
                    .deliveries
                    .last()
                    .map(|d| delivery_summary(dir, d))
                    .unwrap_or_else(|| "none yet".into());
                let _ = writeln!(
                    out,
                    "- `{}` — {} (acceptance `{acc}`, latest delivery: {range})",
                    task.id, task.title
                );
            }
        }
    }
    let screen = dir.join(format!("attention/{}.txt", attn.seq));
    let _ = writeln!(out, "\n## Stuck attention\n");
    let _ = writeln!(out, "Reason: {}", attn.reason);
    let _ = writeln!(out, "Attention seq: #{}", attn.seq);
    let _ = writeln!(out, "Detail: {}", attn.detail.trim());
    let _ = writeln!(out, "Saved screen: `{}`", screen.display());
    append_answer_guidance(&mut out, &attn.role, "to get unstuck");
    out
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
