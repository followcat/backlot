//! Numeric per-turn usage readers for runner session files (AD-3).
//!
//! These readers extract counts only. Runner transcript text, paths,
//! prompts and tool data never leave the parser; unsupported or
//! unreadable input is `None`, never zero.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) use crate::usage_runner_readers::read_turn_usage;

/// One numeric turn usage record appended to `roles/<role>/usage.jsonl`.
/// `model` and `session` are the only string fields by contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    pub ts_ms: u64,
    pub session: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_calls: Option<u64>,
}

impl UsageRecord {
    fn jsonl(&self) -> String {
        let mut s = serde_json::to_string(self).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// Numeric usage extracted from one runner turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TurnUsage {
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub llm_calls: Option<u64>,
    /// A reader-supplied timestamp that identifies the turn when the runner
    /// can emit more than one stop-like signal for it (agy). `None` keeps the
    /// caller's stop timestamp, which is already turn-stable elsewhere.
    pub turn_ts_ms: Option<u64>,
}

pub(crate) fn usage_path(dir: &Path, role: &str) -> PathBuf {
    dir.join("roles").join(role).join("usage.jsonl")
}

fn parse_record(line: &str) -> Option<UsageRecord> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    for key in ["ts_ms", "input_tokens", "output_tokens"] {
        obj.get(key)?.as_u64()?;
    }
    if let Some(v) = obj.get("cache_read_tokens")
        && !v.is_null()
    {
        v.as_u64()?;
    }
    if let Some(v) = obj.get("cache_write_tokens")
        && !v.is_null()
    {
        v.as_u64()?;
    }
    if let Some(v) = obj.get("llm_calls")
        && !v.is_null()
    {
        v.as_u64()?;
    }
    for key in ["session", "model"] {
        obj.get(key)?.as_str()?;
    }
    serde_json::from_str(line).ok()
}

/// Whether `path` holds a record for `session` at or after `since_ms`
/// (`None` means any record). Close-time flushes use this to anchor a
/// non-`agy` turn that has no `Stop` signal, so a retry cannot append a
/// second record for the same turn.
pub(crate) fn has_record_since(path: &Path, session: &str, since_ms: Option<u64>) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| parse_record(&line))
        .any(|r| r.session == session && since_ms.is_none_or(|cutoff| r.ts_ms >= cutoff))
}

/// Whether `path` already holds this turn. `ts_ms + session` is the
/// idempotency key: hook tails are resampled every second and stages
/// restart, while the runner file may flush after the Stop hook.
fn already_recorded(path: &Path, ts_ms: u64, session: &str) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| parse_record(&line))
        .any(|r| r.ts_ms == ts_ms && r.session == session)
}

/// Capture one turn's usage. All filesystem and runner-format failures are
/// quiet: usage is observational, never part of the ledger, and a failure
/// must not disturb the role or the stage.
///
/// Returns `true` once the turn is settled on disk — written, or already
/// present and identical — and `false` when the runner file was unreadable or
/// incomplete, so the caller can retry while the same stop is newest.
///
/// The record's `ts_ms` is the reader's turn timestamp when it supplies one
/// (agy), else the stop's. A turn's record is idempotent on
/// `(ts_ms, session)`: a second signal for the same turn is a no-op, and a
/// later, more complete read of the same turn replaces the earlier partial
/// record instead of appending a duplicate.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_turn_usage(
    dir: &Path,
    role: &str,
    runner: &str,
    home: &Path,
    cwd: &str,
    session: &str,
    fallback_model: &str,
    ts_ms: u64,
) -> bool {
    let path = usage_path(dir, role);
    // Non-agy runners emit one stop per turn, so the stop timestamp alone is
    // the idempotency key and an idle resample can skip the read entirely.
    if runner != "agy" && already_recorded(&path, ts_ms, session) {
        return true;
    }
    let Some(usage) = read_turn_usage(runner, home, cwd, session, fallback_model) else {
        return false;
    };
    let record = UsageRecord {
        ts_ms: usage.turn_ts_ms.unwrap_or(ts_ms),
        session: session.to_string(),
        model: usage.model.unwrap_or_else(|| fallback_model.to_string()),
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_write_tokens: usage.cache_write_tokens,
        llm_calls: usage.llm_calls,
    };
    write_record(&path, record)
}

/// Write `record` unless an identical `(ts_ms, session)` record is already
/// present. A differing record for the same turn is replaced atomically, so
/// a partial read cannot stick once the runner finishes flushing.
pub(crate) fn write_record(path: &Path, record: UsageRecord) -> bool {
    let existing = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return false,
    };
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    for line in &mut lines {
        let Some(parsed) = parse_record(line) else {
            continue;
        };
        if parsed.ts_ms != record.ts_ms || parsed.session != record.session {
            continue;
        }
        if parsed == record {
            return true;
        }
        *line = record.jsonl().trim_end().to_string();
        return write_lines(path, &lines);
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut f) => f.write_all(record.jsonl().as_bytes()).is_ok(),
        Err(_) => false,
    }
}

/// Replace `path` with `lines` through a sibling temp file, so a concurrent
/// `metrics` read never sees a half-written record.
fn write_lines(path: &Path, lines: &[String]) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("usage.jsonl");
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let mut body = lines.join("\n");
    body.push('\n');
    if fs::write(&tmp, body).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

/// Stream numeric usage records within `since_ms`. Malformed lines and
/// lines outside the window are ignored; a missing file is an empty vec.
pub(crate) fn stream_usage_file(path: &Path, since_ms: Option<u64>) -> Option<Vec<UsageRecord>> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut out = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Some(record) = parse_record(&line) else {
            continue;
        };
        if since_ms.is_none_or(|cutoff| record.ts_ms >= cutoff) {
            out.push(record);
        }
    }
    Some(out)
}
