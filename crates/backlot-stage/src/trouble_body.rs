//! Markdown body builders for stage-initiated supervisor trouble consults.

use std::fmt::Write as _;
use std::path::Path;

use backlot_model::state::{
    Attention, DeliveryRecord, ReviewRecord, StudioState, Task, actor_task,
};

use crate::msg_show_fmt::format_findings;
use crate::verdict_notice::findings_file;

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

/// Self-contained supervisor prompt for a below-cap rework review.
pub(crate) fn rework_body(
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

/// Self-contained supervisor prompt for a stuck role (`stalled`,
/// `looping`, or `no progress`).
pub(crate) fn stuck_body(dir: &Path, state: &StudioState, attn: &Attention) -> String {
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
