//! `backlot check-run [<name>] [--verbose]`: run the studio's declared
//! `[[checks]]` in the caller's current work area (`work/<task>` for actors,
//! `work/integration` for the director) using the stage's check runner
//! (`checkrun` / `checks`), write full logs under
//! `roles/<role>/check-runs/<unix-ms>-<name>.log` (or
//! `checks/manual-<unix-ms>-<name>.log` outside a role), rotate to keep the
//! 20 newest logs, print one compact line on `PASS` (a `<= 25`-line excerpt
//! on `FAIL`) or the detailed report with `--verbose`, and record nothing in
//! `events.jsonl`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use backlot_model::event::CheckDecl;
use backlot_model::state::StudioState;

use crate::args::Common;
use crate::check_env::env_for_check_run;
use crate::check_output::{
    KEEP_LOGS, format_compact, format_duration, next_log_path, resolve_log_target, rotate_logs,
    truncate_front,
};
use crate::checkrun::{self, BoundedOut};
use crate::checks;
use crate::cli::{Caller, Env, Fail};

const MAX_REPORT_BYTES: usize = 6 * 1024;
const MAX_FAILURE_LINES: usize = 40;
const MAX_TAIL_LINES: usize = 60;
const FAILURE_MARKERS: &[&str] = &["FAILED", "error", "panicked", "Error:", "✗", "failures:"];

/// Run all declared `[[checks]]` (or one named check) in the caller's work area.
pub(crate) fn run(
    common: &Common,
    env: &Env,
    base: &Path,
    name: Option<&str>,
    subset: &[String],
    verbose: bool,
) -> Result<String, Fail> {
    if name.is_none() && !subset.is_empty() {
        return Err(Fail::refused("subset arguments require a check name"));
    }
    let caller = crate::cli::caller(common, env, false)?;
    let resolved = crate::cli::resolve_base(env, common, base, &caller.studio)?;
    let dir = crate::store::studio_dir(&resolved, &caller.studio);
    crate::verbs::require_studio_dir(&dir, &caller.studio)?;
    let state = crate::cli::load(&dir)?;
    let studio = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;

    let role = resolve_work_role(&caller, &state)?;
    let has_work_area = !studio.no_git
        && studio.members.is_empty()
        && (role == "director" || backlot_model::state::actor_task(&role).is_some());
    if !has_work_area {
        return Err(Fail::refused(format!(
            "outside a work area: '{role}' cannot run check-run \
             (only an actor in a task work area or the director in integration)"
        )));
    }
    let work_area = crate::workareas::role_dir(&dir, &studio.repo, &role, studio.no_git);
    if !work_area.is_dir() {
        return Err(Fail::refused(format!(
            "outside a work area: directory {} does not exist",
            work_area.display()
        )));
    }

    let selected: Vec<&CheckDecl> = match name {
        Some(target) => {
            let found = studio
                .checks
                .iter()
                .find(|c| c.name == target)
                .ok_or_else(|| {
                    if studio.checks.is_empty() {
                        Fail::refused(format!(
                            "unknown check '{target}' (this studio declares no checks)"
                        ))
                    } else {
                        let list: Vec<&str> =
                            studio.checks.iter().map(|c| c.name.as_str()).collect();
                        Fail::refused(format!(
                            "unknown check '{target}' (declared: {})",
                            list.join(", ")
                        ))
                    }
                })?;
            vec![found]
        }
        None => {
            if studio.checks.is_empty() {
                return Ok("no checks declared in this studio".to_string());
            }
            studio.checks.iter().collect()
        }
    };

    let mut cmds = Vec::with_capacity(selected.len());
    for check in &selected {
        cmds.push(match subset {
            [] => check.run.clone(),
            _ => crate::check_subset::build_command(&check.run, subset, &work_area)?,
        });
    }

    let check_env = env_for_check_run(&env.vars, &studio.check_env);
    let (log_dir, prefix) = resolve_log_target(&dir, Some(&role));
    fs::create_dir_all(&log_dir)
        .map_err(|e| Fail::refused(format!("create check-runs dir: {e}")))?;

    let mut any_failed = false;
    let mut blocks = Vec::with_capacity(selected.len());
    for (check, cmd_line) in selected.iter().zip(&cmds) {
        let started = Instant::now();
        let outcome = checkrun::run_shell_bounded(
            cmd_line,
            &work_area,
            &check_env,
            Duration::from_secs(check.timeout_s),
        );
        let elapsed = started.elapsed();

        let (passed, status_label, expect_failed, raw_output) = match outcome {
            Ok(BoundedOut {
                exit_code,
                timed_out,
                output,
            }) => {
                let expect_failed = if !timed_out && exit_code == Some(0) {
                    checks::check_expect(check.expect.as_deref(), check.min_matches, &output)
                } else {
                    None
                };
                let passed = !timed_out && exit_code == Some(0) && expect_failed.is_none();
                let label = if passed {
                    "pass (exit 0)".to_string()
                } else if timed_out {
                    format!("FAIL (timed out after {}s)", check.timeout_s)
                } else if let Some(ref reason) = expect_failed {
                    format!("FAIL (exit 0; {reason})")
                } else if let Some(code) = exit_code {
                    format!("FAIL (exit {code})")
                } else {
                    "FAIL (terminated by signal)".to_string()
                };
                (passed, label, expect_failed, output)
            }
            Err(err) => (
                false,
                "FAIL (spawn error)".to_string(),
                None,
                format!("{err}\n").into_bytes(),
            ),
        };

        if !passed {
            any_failed = true;
        }
        let log_path = next_log_path(&log_dir, prefix, &check.name)?;
        fs::write(&log_path, &raw_output)
            .map_err(|e| Fail::refused(format!("write check log {}: {e}", log_path.display())))?;
        rotate_logs(&log_dir, prefix, KEEP_LOGS)?;

        let mut preflight_note = String::new();
        if passed
            && subset.is_empty()
            && let Some(task_id) = backlot_model::state::actor_task(&role)
            && state
                .tasks
                .get(task_id)
                .and_then(|t| t.preflight_check.as_deref())
                == Some(check.name.as_str())
        {
            match crate::evidence::worktree_clean_head(&work_area) {
                Ok((true, head)) => {
                    let short = &head[..head.len().min(12)];
                    crate::evidence::record_preflight_pass(
                        &dir,
                        &caller,
                        task_id,
                        &check.name,
                        &head,
                        Some(log_path.display().to_string()),
                    )?;
                    preflight_note = format!("\npreflight pinned at {short}");
                }
                Ok((false, _)) => {
                    preflight_note =
                        "\npreflight NOT pinned: worktree has uncommitted changes (commit and re-run)".to_string();
                }
                Err(e) => {
                    preflight_note = format!("\npreflight NOT pinned: {}", e.message());
                }
            }
        }

        let mut rendered_block = if verbose {
            format_verbose(
                &check.name,
                &status_label,
                elapsed,
                &work_area,
                &log_path,
                passed,
                expect_failed.as_deref(),
                &raw_output,
            )
        } else {
            format_compact(
                &check.name,
                &status_label,
                elapsed,
                &log_path,
                passed,
                expect_failed.as_deref(),
                &raw_output,
            )
        };
        if !preflight_note.is_empty() {
            rendered_block.push_str(&preflight_note);
        }
        blocks.push(rendered_block);
    }

    let separator = if verbose { "\n\n" } else { "\n" };
    let rendered = blocks.join(separator).trim_end_matches('\n').to_string();
    if any_failed {
        Err(Fail::refused(rendered))
    } else {
        Ok(rendered)
    }
}

fn resolve_work_role(caller: &Caller, state: &StudioState) -> Result<String, Fail> {
    if caller.role != "actor" {
        return Ok(caller.role.clone());
    }
    let Some(task_id) = caller.task.as_deref() else {
        return Err(Fail::refused(
            "outside a work area: 'actor' needs --task <id> or an actor-<task>-c<n> role key",
        ));
    };
    state
        .tasks
        .get(task_id)
        .filter(|t| t.cast.is_some())
        .map(|t| format!("actor-{task_id}-c{}", t.casts.len().max(1)))
        .ok_or_else(|| {
            Fail::refused(format!(
                "outside a work area: task '{task_id}' has no cast actor"
            ))
        })
}

/// `--verbose`: the detailed report this command always printed —
/// header with the work area, up to 60 tail lines and 40 marker lines,
/// capped at 6 KiB with the log path kept on the last line.
#[allow(clippy::too_many_arguments)]
fn format_verbose(
    name: &str,
    status: &str,
    elapsed: Duration,
    work_area: &Path,
    log_path: &Path,
    passed: bool,
    expect_failed: Option<&str>,
    raw_output: &[u8],
) -> String {
    let head = format!(
        "check {name}: {status} in {} (in {})\n",
        format_duration(elapsed),
        work_area.display()
    );
    let expect_line = expect_failed
        .map(|reason| format!("expect: {reason}\n"))
        .unwrap_or_default();
    let footer = format!("log: {}", log_path.display());
    let text = String::from_utf8_lossy(raw_output);
    let lines: Vec<&str> = text.lines().collect();
    let mut summary = String::new();
    if !passed {
        let matched: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| FAILURE_MARKERS.iter().any(|m| line.contains(m)))
            .take(MAX_FAILURE_LINES)
            .collect();
        if !matched.is_empty() {
            let _ = write!(
                summary,
                "failure summary ({} matching lines):\n{}\n",
                matched.len(),
                matched.join("\n")
            );
        }
    }
    let tail = &lines[lines.len().saturating_sub(MAX_TAIL_LINES)..];
    let tail = if tail.is_empty() {
        "(no output)\n".to_string()
    } else {
        format!("last {} lines:\n{}\n", tail.len(), tail.join("\n"))
    };
    let fixed = head.len() + expect_line.len() + footer.len();
    if fixed >= MAX_REPORT_BYTES {
        return truncate_front(&format!("{head}{expect_line}{footer}"), MAX_REPORT_BYTES);
    }
    let body = fit_body(&summary, &tail, MAX_REPORT_BYTES - fixed);
    format!("{head}{expect_line}{body}{footer}")
}

fn fit_body(summary: &str, tail: &str, budget: usize) -> String {
    if summary.len() + tail.len() <= budget {
        return format!("{summary}{tail}");
    }
    if summary.is_empty() {
        return fit_tail(tail, budget);
    }
    let half = budget / 2;
    let kept_summary = truncate_front(summary, half);
    let kept_tail = fit_tail(tail, budget - kept_summary.len());
    format!("{kept_summary}{kept_tail}")
}

fn fit_tail(s: &str, cap: usize) -> String {
    let marker = "...[tail truncated]\n";
    if s.len() <= cap {
        return s.to_string();
    }
    if cap <= marker.len() {
        return truncate_back(s, cap);
    }
    format!("{marker}{}", truncate_back(s, cap - marker.len()))
}

fn truncate_back(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut start = s.len() - max;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}
