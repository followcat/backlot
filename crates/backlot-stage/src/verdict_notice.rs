//! The producer's per-review `verdict` notice body. The notice is a
//! short fact sheet — what verdict landed, what it reviewed, and how
//! many tasks are done — ending with the producer's briefing rule.

use std::path::{Path, PathBuf};

use backlot_model::event::Verdict;
use backlot_model::state::{ReviewRecord, StudioState, Task, TaskStatus};

const CONCLUSION_CHARS: usize = 200;
const CLOSE_LINE: &str = "Brief the person if this changes what they know; routine accepts may wait for the next milestone.";

/// The verdict in the CLI's spelling.
fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Accepted => "accepted",
        Verdict::PartiallyAccepted => "partially-accepted",
        Verdict::ChangesRequested => "changes-requested",
        Verdict::Blocked => "blocked",
    }
}

/// The conclusion's first line, capped on a character boundary.
fn conclusion_line(conclusion: &str) -> String {
    conclusion
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(CONCLUSION_CHARS)
        .collect()
}

/// The copied findings file for review `seq`, when the review had
/// one. `backlot review` copies it as
/// `reports/<seq>-findings-<original name>` before the review lands;
/// the event keeps the parsed findings, not the source file's name.
pub(crate) fn findings_file(dir: &Path, seq: u64) -> Option<PathBuf> {
    let prefix = format!("{seq}-findings-");
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir.join("reports"))
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// The body's deterministic text. Paths are absolute like the other
/// stage notices: the producer reads them on the machine the stage
/// writes them.
pub(crate) fn body(state: &StudioState, task: &Task, review: &ReviewRecord, dir: &Path) -> String {
    let conclusion = conclusion_line(&review.conclusion);
    let verdict = verdict_word(review.verdict);
    let mut out = format!(
        "# review verdict: {} delivery {} {}\n\nTask `{}`: {}\nDelivery: {}\nVerdict: {}\nConclusion: {}\n",
        task.id,
        review.delivery,
        verdict,
        task.id,
        task.title,
        review.delivery,
        verdict,
        conclusion,
    );
    match task.deliveries.iter().find(|d| d.n == review.delivery) {
        Some(d) => {
            let commits = if d.commits.is_empty() {
                "(none — readonly)"
            } else {
                d.commits.as_str()
            };
            out.push_str(&format!("Commits: `{commits}`\n"));
            if !d.report.is_empty() {
                out.push_str(&format!("Report: `{}`\n", dir.join(&d.report).display()));
            }
        }
        None => out.push_str("Commits: (delivery record missing)\n"),
    }
    if let Some(file) = findings_file(dir, review.seq) {
        out.push_str(&format!("Findings: `{}`\n", file.display()));
    }
    if review.verdict == Verdict::Blocked {
        out.push_str(&format!("Block reason: {conclusion}\n"));
    }
    let accepted = state
        .tasks
        .values()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Accepted | TaskStatus::PartiallyAccepted
            )
        })
        .count();
    out.push_str(&format!(
        "tasks accepted {}/{}\n\n{CLOSE_LINE}\n",
        accepted,
        state.tasks.len(),
    ));
    out
}
