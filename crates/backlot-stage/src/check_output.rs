//! Output summarization and log targets for `backlot check-run` (S7-4b):
//! one-line PASS, a `<= 25`-line / 2 KiB FAIL excerpt, and the shared
//! report-body cap the supervision audit brief uses.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cli::Fail;

const FAILURE_MARKERS: &[&str] = &["FAILED", "error", "panicked", "Error:", "✗", "failures:"];
pub(crate) const KEEP_LOGS: usize = 20;
const COMPACT_LINES: usize = 25;
const COMPACT_BYTES: usize = 2_048;
const COMPACT_MARKERS: usize = 10;
const COMPACT_TAIL: usize = 12;
const REPORT_LINES: usize = 25;
const REPORT_BYTES: usize = 1_500;
const REPORT_HEAD_LINES: usize = 20;

/// The log directory and filename prefix for one caller: a role keeps
/// its own history; a caller outside a role writes `checks/manual-*.log`.
pub(crate) fn resolve_log_target(studio_dir: &Path, role: Option<&str>) -> (PathBuf, &'static str) {
    match role.map(str::trim).filter(|r| !r.is_empty()) {
        Some(role) => (studio_dir.join("roles").join(role).join("check-runs"), ""),
        None => (studio_dir.join("checks"), "manual-"),
    }
}

pub(crate) fn next_log_path(
    log_dir: &Path,
    prefix: &str,
    check_name: &str,
) -> Result<PathBuf, Fail> {
    let mut ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    for _ in 0..10_000 {
        let candidate = log_dir.join(format!("{prefix}{ts_ms}-{check_name}.log"));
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

/// Rotate only logs carrying `prefix`, keeping `keep` newest. In
/// `checks/`, `manual-` leaves the stage's `<seq>-<name>.log` audits
/// untouched.
pub(crate) fn rotate_logs(log_dir: &Path, prefix: &str, keep: usize) -> Result<(), Fail> {
    let entries =
        fs::read_dir(log_dir).map_err(|e| Fail::refused(format!("read check logs: {e}")))?;
    let mut logs: Vec<(u64, String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Fail::refused(format!("read check log entry: {e}")))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log") || !name.starts_with(prefix) || !path.is_file() {
            continue;
        }
        let stamp = name.strip_prefix(prefix).unwrap_or(&name);
        let ts = stamp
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

/// Default summary: one line on PASS, a `<= 25`-line / 2 KiB excerpt on
/// FAIL with the saved log path on the final line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn format_compact(
    name: &str,
    status: &str,
    elapsed: Duration,
    log_path: &Path,
    passed: bool,
    expect_failed: Option<&str>,
    raw_output: &[u8],
) -> String {
    let text = String::from_utf8_lossy(raw_output);
    let count = text.lines().count();
    if passed {
        return format!(
            "check {name}: pass (exit 0, {}, {count} lines) — log: {}",
            format_duration(elapsed),
            log_path.display()
        );
    }
    let head = format!(
        "check {name}: {status} ({}, {count} lines)",
        format_duration(elapsed)
    );
    let log_line = format!("log: {}", log_path.display());
    let fixed: Vec<String> = std::iter::once(head)
        .chain(expect_failed.map(|r| format!("expect: {r}")))
        .collect();
    let overhead: usize = fixed.iter().map(|l| l.len() + 1).sum::<usize>() + log_line.len();
    let mut remaining = COMPACT_BYTES.saturating_sub(overhead);
    let mut body: Vec<String> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let add = |line: &str, body: &mut Vec<String>, remaining: &mut usize| {
        if body.len() + fixed.len() + 1 >= COMPACT_LINES || *remaining <= 1 {
            return;
        }
        let (line, cost) = if line.len() < *remaining {
            (line.to_string(), line.len() + 1)
        } else {
            (truncate_front(line, *remaining - 1), *remaining)
        };
        if !line.is_empty() {
            body.push(line);
            *remaining -= cost;
        }
    };
    for line in lines
        .iter()
        .filter(|l| FAILURE_MARKERS.iter().any(|m| l.contains(m)))
        .take(COMPACT_MARKERS)
    {
        add(line, &mut body, &mut remaining);
    }
    let tail_start = lines.len().saturating_sub(COMPACT_TAIL);
    for line in &lines[tail_start..] {
        if !body.iter().any(|b| b == line) {
            add(line, &mut body, &mut remaining);
        }
    }
    let mut out = fixed.join("\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(&body.join("\n"));
    }
    out.push('\n');
    out.push_str(&log_line);
    out
}

/// The first `max` bytes of `s`, cut on a UTF-8 char boundary.
pub(crate) fn truncate_front(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Cap a delivery report inlined into the supervision audit brief at
/// 25 lines / 1,500 bytes, with a pointer to the archived report.
pub(crate) fn truncate_report_body(body: &str, report_rel: &str) -> String {
    let trimmed = body.trim_end();
    if trimmed.lines().count() <= REPORT_LINES && trimmed.len() <= REPORT_BYTES {
        return trimmed.to_string();
    }
    let label = if report_rel.is_empty() {
        "(none)"
    } else {
        report_rel
    };
    let marker = format!("\n... [truncated; full report: {label}]");
    if marker.len() >= REPORT_BYTES {
        return marker.trim_start_matches('\n').to_string();
    }
    let prefix: String = trimmed
        .lines()
        .take(REPORT_HEAD_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = truncate_front(&prefix, REPORT_BYTES - marker.len());
    out.push_str(&marker);
    out
}

pub(crate) fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    format!("{:.2}s", d.as_secs_f64())
}
