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
    for key in ["session", "model"] {
        obj.get(key)?.as_str()?;
    }
    serde_json::from_str(line).ok()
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

/// Append one turn record unless already present. All filesystem and
/// runner-format failures are quiet: usage is observational, never part
/// of the ledger, and a failure must not disturb the role or the stage.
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
) {
    let path = usage_path(dir, role);
    if already_recorded(&path, ts_ms, session) {
        return;
    }
    let Some(usage) = read_turn_usage(runner, home, cwd, session, fallback_model) else {
        return;
    };
    let record = UsageRecord {
        ts_ms,
        session: session.to_string(),
        model: usage.model.unwrap_or_else(|| fallback_model.to_string()),
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_write_tokens: usage.cache_write_tokens,
    };
    if already_recorded(&path, ts_ms, session) {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(record.jsonl().as_bytes());
    }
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
