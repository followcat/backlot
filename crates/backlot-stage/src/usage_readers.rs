//! Numeric per-turn usage readers for runner session files (AD-3).
//!
//! These readers extract counts only. Runner transcript text, paths,
//! prompts and tool data never leave the parser; unsupported or
//! unreadable input is `None`, never zero.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One numeric turn usage record appended to `roles/<role>/usage.jsonl`.
/// `model` and `session` are the only string fields by contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    pub ts_ms: u64,
    pub session: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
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
    pub cache_read_tokens: u64,
}

pub(crate) fn usage_path(dir: &Path, role: &str) -> PathBuf {
    dir.join("roles").join(role).join("usage.jsonl")
}

fn num(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|n| n.as_u64()).unwrap_or(0)
}

fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Read the current turn's usage for a supported runner. `cwd` is the
/// role terminal's working directory; `fallback_model` is the cast model
/// used only when the runner record omits its own model.
pub(crate) fn read_turn_usage(
    runner: &str,
    home: &Path,
    cwd: &str,
    session: &str,
    fallback_model: &str,
) -> Option<TurnUsage> {
    if !safe_id(session) {
        return None;
    }
    let mut usage = match runner {
        "devin" => read_devin(home, session),
        "cmd" => read_cmd(home, cwd, session),
        "claude" => read_claude_usage(home, cwd, session),
        "codex" => read_codex_usage(home, session),
        _ => None,
    }?;
    if usage.model.is_none() {
        if fallback_model.is_empty() {
            return None;
        }
        usage.model = Some(fallback_model.to_string());
    }
    Some(usage)
}

/// Devin writes `<home>/.local/share/devin/cli/transcripts/<session>.json`.
/// Its steps carry numeric `metrics`; the current turn is the run of
/// `agent` steps after the last `user` step. Older turns in a resumed
/// transcript are not counted again.
fn read_devin(home: &Path, session: &str) -> Option<TurnUsage> {
    let path = home
        .join(".local/share/devin/cli/transcripts")
        .join(format!("{session}.json"));
    let text = fs::read_to_string(path).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    let steps = root.get("steps")?.as_array()?;
    let boundary = steps
        .iter()
        .rposition(|s| s.get("source").and_then(|v| v.as_str()) == Some("user"))?;
    let mut out = TurnUsage::default();
    let mut saw_metrics = false;
    for step in &steps[boundary + 1..] {
        if step.get("source").and_then(|v| v.as_str()) != Some("agent") {
            continue;
        }
        let Some(metrics) = step.get("metrics") else {
            continue;
        };
        saw_metrics = true;
        out.input_tokens = out
            .input_tokens
            .saturating_add(num(metrics, "prompt_tokens"));
        out.output_tokens = out
            .output_tokens
            .saturating_add(num(metrics, "completion_tokens"));
        out.cache_read_tokens = out
            .cache_read_tokens
            .saturating_add(num(metrics, "cached_tokens"));
        if let Some(model) = step.get("model_name").and_then(|v| v.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    saw_metrics.then_some(out)
}

fn message_role(v: &Value) -> Option<&str> {
    v.get("message")
        .and_then(|m| m.get("role"))
        .or_else(|| v.get("message").and_then(|m| m.get("type")))
        .or_else(|| v.get("role"))
        .and_then(|r| r.as_str())
}

fn message_is_user_prompt(v: &Value) -> bool {
    if message_role(v) != Some("user") {
        return false;
    }
    let Some(content) = v.get("message").and_then(|m| m.get("content")) else {
        return false;
    };
    match content {
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(items) => {
            items
                .iter()
                .any(|i| i.get("type").and_then(|t| t.as_str()) == Some("text"))
                && !items
                    .iter()
                    .any(|i| i.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
        }
        _ => false,
    }
}

/// Command Code writes JSONL under
/// `<home>/.commandcode/projects/<slug(cwd)>/<session>.jsonl`. Assistant
/// messages carry numeric `usage`; tool results also use the `user` role,
/// so the turn boundary is a user message with text and no tool result.
fn read_cmd(home: &Path, cwd: &str, session: &str) -> Option<TurnUsage> {
    let path = home
        .join(".commandcode/projects")
        .join(crate::runners::cmd::slug(cwd))
        .join(format!("{session}.jsonl"));
    let lines = jsonl_values(&path)?;
    let boundary = lines.iter().rposition(message_is_user_prompt)?;
    let mut out = TurnUsage::default();
    let mut saw_metrics = false;
    for v in &lines[boundary + 1..] {
        if message_role(v) != Some("assistant") {
            continue;
        }
        let Some(usage) = v.get("usage") else {
            continue;
        };
        saw_metrics = true;
        out.input_tokens = out.input_tokens.saturating_add(num(usage, "inputTokens"));
        out.output_tokens = out.output_tokens.saturating_add(num(usage, "outputTokens"));
        out.cache_read_tokens = out
            .cache_read_tokens
            .saturating_add(num(usage, "cacheReadTokens"));
        if let Some(model) = v.get("model").and_then(|m| m.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    saw_metrics.then_some(out)
}

fn jsonl_values(path: &Path) -> Option<Vec<Value>> {
    let file = fs::File::open(path).ok()?;
    let mut lines = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            lines.push(v);
        }
    }
    Some(lines)
}

/// Claude's project JSONL uses the same user/tool-result shape as Command
/// Code. Its numeric usage and model are nested on the assistant message.
/// File discovery reuses the transcript reader's path logic, including its
/// bounded project-directory fallback.
fn read_claude_usage(home: &Path, cwd: &str, session: &str) -> Option<TurnUsage> {
    let deadline = Instant::now() + Duration::from_millis(750);
    let path = crate::transcript_runners::claude_transcript_path(home, cwd, session, deadline)?;
    let lines = jsonl_values(&path)?;
    let boundary = lines.iter().rposition(message_is_user_prompt)?;
    let mut out = TurnUsage::default();
    let mut saw_metrics = false;
    for v in &lines[boundary + 1..] {
        if message_role(v) != Some("assistant") {
            continue;
        }
        let Some(message) = v.get("message") else {
            continue;
        };
        let Some(usage) = message.get("usage") else {
            continue;
        };
        saw_metrics = true;
        out.input_tokens = out.input_tokens.saturating_add(num(usage, "input_tokens"));
        out.output_tokens = out
            .output_tokens
            .saturating_add(num(usage, "output_tokens"));
        out.cache_read_tokens = out
            .cache_read_tokens
            .saturating_add(num(usage, "cache_read_input_tokens"));
        if let Some(model) = message.get("model").and_then(|m| m.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    saw_metrics.then_some(out)
}

/// Codex rollout files carry one `token_usage_record` per model response.
/// `usage` is the response delta (`turn_token_usage` is cumulative), while
/// `task_started` marks the current turn boundary in a resumed rollout.
fn read_codex_usage(home: &Path, session: &str) -> Option<TurnUsage> {
    let deadline = Instant::now() + Duration::from_millis(750);
    let path = crate::transcript_runners::find_codex_rollout(
        &home.join(".codex").join("sessions"),
        session,
        deadline,
    )?;
    let lines = jsonl_values(&path)?;
    let boundary = lines.iter().rposition(|v| {
        v.get("type").and_then(|t| t.as_str()) == Some("event_msg")
            && v.get("payload")
                .and_then(|p| p.get("type"))
                .and_then(|t| t.as_str())
                == Some("task_started")
    })?;
    let mut out = TurnUsage::default();
    let mut saw_metrics = false;
    for v in &lines[boundary + 1..] {
        let Some(payload) = v.get("payload") else {
            continue;
        };
        if v.get("type").and_then(|t| t.as_str()) == Some("turn_context") {
            if let Some(model) = payload.get("model").and_then(|m| m.as_str()) {
                out.model = Some(model.to_string());
            }
            continue;
        }
        if v.get("type").and_then(|t| t.as_str()) != Some("token_usage_record") {
            continue;
        }
        let Some(usage) = payload.get("usage") else {
            continue;
        };
        saw_metrics = true;
        out.input_tokens = out.input_tokens.saturating_add(num(usage, "input_tokens"));
        out.output_tokens = out
            .output_tokens
            .saturating_add(num(usage, "output_tokens"));
        out.cache_read_tokens = out
            .cache_read_tokens
            .saturating_add(num(usage, "cached_input_tokens"));
    }
    saw_metrics.then_some(out)
}

fn parse_record(line: &str) -> Option<UsageRecord> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    for key in [
        "ts_ms",
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
    ] {
        obj.get(key)?.as_u64()?;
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
