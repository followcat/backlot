//! `backlot check-run [<name>]`: run the studio's declared `[[checks]]` in the
//! caller's current work area (`work/<task>` for actors, `work/integration`
//! for the director) using the stage's check runner (`checkrun` / `checks`),
//! write full logs under `roles/<role>/check-runs/<unix-ms>-<name>.log`,
//! rotate to keep the 20 newest logs, print a <= 6 KB report per check, and
//! record nothing in `events.jsonl`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use backlot_model::event::CheckDecl;
use backlot_model::state::StudioState;

use crate::args::Common;
use crate::check_env::env_for_check_run;
use crate::checkrun::{self, BoundedOut};
use crate::checks;
use crate::cli::{Caller, Env, Fail};

const MAX_REPORT_BYTES: usize = 6 * 1024;
const MAX_FAILURE_LINES: usize = 40;
const MAX_TAIL_LINES: usize = 60;
const KEEP_LOGS: usize = 20;
const FAILURE_MARKERS: &[&str] = &["FAILED", "error", "panicked", "Error:", "✗", "failures:"];

/// Run all declared `[[checks]]` (or one named check) in the caller's work area.
pub(crate) fn run(
    common: &Common,
    env: &Env,
    base: &Path,
    name: Option<&str>,
    subset: &[String],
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
    let log_dir = dir.join("roles").join(&role).join("check-runs");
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
        let log_path = next_log_path(&log_dir, &check.name)?;
        fs::write(&log_path, &raw_output)
            .map_err(|e| Fail::refused(format!("write check log {}: {e}", log_path.display())))?;
        rotate_logs(&log_dir, KEEP_LOGS)?;

        blocks.push(format_check_report(
            &check.name,
            &status_label,
            elapsed,
            &work_area,
            &log_path,
            passed,
            expect_failed.as_deref(),
            &raw_output,
        ));
    }

    let rendered = blocks.join("\n\n").trim_end_matches('\n').to_string();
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

fn next_log_path(log_dir: &Path, check_name: &str) -> Result<PathBuf, Fail> {
    let mut ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    for _ in 0..10_000 {
        let candidate = log_dir.join(format!("{ts_ms}-{check_name}.log"));
        if !candidate.exists() {
            return Ok(candidate);
        }
        ts_ms = ts_ms.saturating_add(1);
    }
    Err(Fail::refused(format!(
        "could not allocate unique log path in {}",
        log_dir.display()
    )))
}

fn rotate_logs(log_dir: &Path, keep: usize) -> Result<(), Fail> {
    let entries =
        fs::read_dir(log_dir).map_err(|e| Fail::refused(format!("read check-runs dir: {e}")))?;
    let mut logs: Vec<(u64, String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Fail::refused(format!("read check-runs entry: {e}")))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log") || !path.is_file() {
            continue;
        }
        let ts = name
            .split('-')
            .next()
            .and_then(|p| p.parse::<u64>().ok())
            .unwrap_or(0);
        logs.push((ts, name, path));
    }
    logs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, _, old) in logs.into_iter().skip(keep) {
        fs::remove_file(&old)
            .map_err(|e| Fail::refused(format!("remove old check log {}: {e}", old.display())))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn format_check_report(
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

    let summary_section = if !passed {
        let matched: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| FAILURE_MARKERS.iter().any(|m| line.contains(m)))
            .take(MAX_FAILURE_LINES)
            .collect();
        if matched.is_empty() {
            String::new()
        } else {
            format!(
                "failure summary ({} matching lines):\n{}\n",
                matched.len(),
                matched.join("\n")
            )
        }
    } else {
        String::new()
    };

    let tail_start = lines.len().saturating_sub(MAX_TAIL_LINES);
    let tail_slice = &lines[tail_start..];
    let tail_section = if tail_slice.is_empty() {
        "(no output)\n".to_string()
    } else {
        format!(
            "last {} lines:\n{}\n",
            tail_slice.len(),
            tail_slice.join("\n")
        )
    };

    let fixed_len = head.len() + expect_line.len() + footer.len();
    if fixed_len >= MAX_REPORT_BYTES {
        let combined = format!("{head}{expect_line}{footer}");
        return truncate_front(&combined, MAX_REPORT_BYTES);
    }

    let budget = MAX_REPORT_BYTES - fixed_len;
    let body = fit_body(&summary_section, &tail_section, budget);
    let mut out = String::with_capacity(head.len() + expect_line.len() + body.len() + footer.len());
    out.push_str(&head);
    out.push_str(&expect_line);
    out.push_str(&body);
    out.push_str(&footer);
    if out.len() > MAX_REPORT_BYTES {
        out = truncate_front(&out, MAX_REPORT_BYTES);
    }
    out
}

fn fit_body(summary: &str, tail: &str, budget: usize) -> String {
    if summary.len() + tail.len() <= budget {
        return format!("{summary}{tail}");
    }
    if summary.is_empty() {
        return fit_tail(tail, budget);
    }
    let summary_cap = (budget / 2).min(summary.len());
    let fitted_summary = fit_prefix(summary, summary_cap);
    let tail_cap = budget.saturating_sub(fitted_summary.len());
    let fitted_tail = fit_tail(tail, tail_cap);
    format!("{fitted_summary}{fitted_tail}")
}

fn fit_prefix(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let marker = "[summary truncated]\n";
    if cap <= marker.len() {
        return truncate_front(s, cap);
    }
    let take = cap - marker.len();
    let prefix = truncate_front(s, take);
    let cut = prefix.rfind('\n').map(|i| &prefix[..=i]).unwrap_or(&prefix);
    if cut.is_empty() {
        format!("{prefix}\n{marker}").chars().take(cap).collect()
    } else {
        format!("{cut}{marker}")
    }
}

fn fit_tail(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let marker = "...[tail truncated]\n";
    if cap <= marker.len() {
        return truncate_back(s, cap);
    }
    let keep = cap - marker.len();
    let suffix = truncate_back(s, keep);
    format!("{marker}{suffix}")
}

fn truncate_front(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn truncate_back(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1_000 {
        format!("{ms}ms")
    } else {
        format!("{:.2}s", d.as_secs_f64())
    }
}
