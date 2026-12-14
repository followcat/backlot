//! Runner-specific numeric usage extraction.
//!
//! These parsers look only at numeric usage fields. Text, prompts, paths
//! and tool payloads are examined solely to find turn boundaries and are
//! never copied into usage records.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::usage_readers::TurnUsage;

fn req_num(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|n| n.as_u64())
}

pub(crate) fn parse_iso_utc_ms(s: &str) -> Option<u64> {
    if let Some(ms) = crate::usage_agy::iso_to_ms(s) {
        return Some(ms);
    }
    if let Some(stem) = s.strip_suffix("+00:00").or_else(|| s.strip_suffix('z')) {
        return crate::usage_agy::iso_to_ms(&format!("{stem}Z"));
    }
    None
}

/// Extract a turn-stable Unix epoch millisecond timestamp from a transcript row,
/// when present. Absent or unparseable timestamps return `None` without failing
/// the usage read.
fn row_ts_ms(v: &Value) -> Option<u64> {
    for key in ["timestamp", "created_at", "createdAt"] {
        if let Some(ts) = v
            .get(key)
            .and_then(Value::as_str)
            .and_then(parse_iso_utc_ms)
        {
            return Some(ts);
        }
    }
    for key in ["ts_ms", "timestamp_ms"] {
        if let Some(ts) = v.get(key).and_then(Value::as_u64).filter(|&n| n > 0) {
            return Some(ts);
        }
    }
    None
}

fn bump_earliest(slot: &mut Option<u64>, ts: Option<u64>) {
    if let Some(ts) = ts {
        *slot = Some(slot.map_or(ts, |prev| prev.min(ts)));
    }
}

pub(crate) fn safe_id(s: &str) -> bool {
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
        "agy" => crate::usage_agy::read_agy(home, session),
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

/// Read the current turn's usage for a `devin` session, falling back to
/// `sessions.db` when `transcripts/<session>.json` is missing or stale (older
/// than `min_turn_ts_ms`, e.g. when closed mid-turn before `Stop` exports the
/// updated JSON).
pub(crate) fn read_devin_since(
    home: &Path,
    session: &str,
    min_turn_ts_ms: Option<u64>,
    fallback_model: &str,
) -> Option<TurnUsage> {
    if !safe_id(session) {
        return None;
    }
    let transcript = read_devin_transcript(home, session);
    let fresh_transcript = transcript
        .filter(|u| !min_turn_ts_ms.is_some_and(|min| u.turn_ts_ms.is_some_and(|ts| ts < min)));
    let mut usage = match fresh_transcript {
        Some(u) => u,
        None => {
            let db_usage = crate::usage_devin_db::read_devin_sessions_db(home, session)?;
            if min_turn_ts_ms.is_some_and(|min| db_usage.turn_ts_ms.is_some_and(|ts| ts < min)) {
                return None;
            }
            db_usage
        }
    };
    if usage.model.is_none() {
        if fallback_model.is_empty() {
            return None;
        }
        usage.model = Some(fallback_model.to_string());
    }
    Some(usage)
}

/// Devin writes `<home>/.local/share/devin/cli/transcripts/<session>.json` once
/// a turn completes, and commits every LLM step immediately into
/// `<home>/.local/share/devin/cli/sessions.db`. Read the JSON transcript first
/// and fall back to `sessions.db` when the transcript file has not been written
/// yet (e.g. a one-shot audit/build role closed on `PostToolUse` before `Stop`).
fn read_devin(home: &Path, session: &str) -> Option<TurnUsage> {
    read_devin_transcript(home, session)
        .or_else(|| crate::usage_devin_db::read_devin_sessions_db(home, session))
}

/// Read `<home>/.local/share/devin/cli/transcripts/<session>.json`.
/// Its steps carry numeric `metrics`; the current turn is the run of
/// `agent` steps after the last `user` step. A first turn launched from
/// `--prompt-file` has a `system` step instead, so when no user step exists
/// yet the turn starts at the beginning. Once a user step lands later turns
/// slice after it, so older turns are not counted again.
fn read_devin_transcript(home: &Path, session: &str) -> Option<TurnUsage> {
    let path = home
        .join(".local/share/devin/cli/transcripts")
        .join(format!("{session}.json"));
    let text = fs::read_to_string(path).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    let steps = root.get("steps")?.as_array()?;
    let start = steps
        .iter()
        .rposition(|s| s.get("source").and_then(|v| v.as_str()) == Some("user"))
        .map_or(0, |i| i + 1);
    let mut out = TurnUsage::default();
    let mut rows = 0usize;
    let mut incomplete = false;
    let mut earliest: Option<u64> = None;
    for step in &steps[start..] {
        if step.get("source").and_then(|v| v.as_str()) != Some("agent") {
            continue;
        }
        let Some(metrics) = step.get("metrics") else {
            continue;
        };
        rows += 1;
        bump_earliest(&mut earliest, row_ts_ms(step));
        let (Some(prompt), Some(completion)) = (
            req_num(metrics, "prompt_tokens"),
            req_num(metrics, "completion_tokens"),
        ) else {
            incomplete = true;
            continue;
        };
        // Devin omits cached_tokens when it is zero; a present non-numeric
        // value is malformed. prompt_tokens includes cache reads and, when
        // metrics.extra reports it, cache writes; input is normalized to the
        // ordinary-input billing bucket.
        let cached = match metrics.get("cached_tokens") {
            None => 0,
            Some(v) => match v.as_u64() {
                Some(n) => n,
                None => {
                    incomplete = true;
                    continue;
                }
            },
        };
        let cache_write = match metrics
            .get("extra")
            .and_then(|x| x.get("cache_creation_input_tokens"))
        {
            None => None,
            Some(v) => match v.as_u64() {
                Some(n) => Some(n),
                None => {
                    incomplete = true;
                    continue;
                }
            },
        };
        let Some(cache_total) = cached.checked_add(cache_write.unwrap_or(0)) else {
            incomplete = true;
            continue;
        };
        let Some(input) = prompt.checked_sub(cache_total) else {
            incomplete = true;
            continue;
        };
        out.input_tokens = out.input_tokens.saturating_add(input);
        out.output_tokens = out.output_tokens.saturating_add(completion);
        out.cache_read_tokens = Some(out.cache_read_tokens.unwrap_or(0).saturating_add(cached));
        if let Some(cache_write) = cache_write {
            out.cache_write_tokens = Some(
                out.cache_write_tokens
                    .unwrap_or(0)
                    .saturating_add(cache_write),
            );
        }
        if let Some(model) = step.get("model_name").and_then(|v| v.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    out.llm_calls = (rows > 0 && !incomplete).then_some(rows as u64);
    out.turn_ts_ms = earliest;
    (rows > 0 && !incomplete).then_some(out)
}

fn message_role(v: &Value) -> Option<&str> {
    v.get("message")
        .and_then(|m| m.get("role"))
        .or_else(|| v.get("message").and_then(|m| m.get("type")))
        .or_else(|| v.get("role"))
        .and_then(|r| r.as_str())
}

fn message_is_user_prompt(v: &Value) -> bool {
    if v.get("isMeta").and_then(|x| x.as_bool()) == Some(true)
        || v.get("isCompactSummary").and_then(|x| x.as_bool()) == Some(true)
    {
        return false;
    }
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
    let mut rows = 0usize;
    let mut incomplete = false;
    let mut earliest: Option<u64> = None;
    for v in &lines[boundary + 1..] {
        if message_role(v) != Some("assistant") {
            continue;
        }
        let Some(usage) = v.get("usage") else {
            continue;
        };
        rows += 1;
        bump_earliest(&mut earliest, row_ts_ms(v));
        let (Some(raw_input), Some(output), Some(cache_read), Some(cache_write)) = (
            req_num(usage, "inputTokens"),
            req_num(usage, "outputTokens"),
            req_num(usage, "cacheReadTokens"),
            req_num(usage, "cacheWriteTokens"),
        ) else {
            incomplete = true;
            continue;
        };
        // Command Code's inputTokens is the whole prompt. Normalize input
        // to the ordinary-input bucket by removing both cache buckets.
        let cached = cache_read.saturating_add(cache_write);
        let Some(input) = raw_input.checked_sub(cached) else {
            incomplete = true;
            continue;
        };
        out.input_tokens = out.input_tokens.saturating_add(input);
        out.output_tokens = out.output_tokens.saturating_add(output);
        out.cache_read_tokens = Some(
            out.cache_read_tokens
                .unwrap_or(0)
                .saturating_add(cache_read),
        );
        out.cache_write_tokens = Some(
            out.cache_write_tokens
                .unwrap_or(0)
                .saturating_add(cache_write),
        );
        if let Some(model) = v.get("model").and_then(|m| m.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    out.llm_calls = (rows > 0 && !incomplete).then_some(rows as u64);
    out.turn_ts_ms = earliest;
    (rows > 0 && !incomplete).then_some(out)
}

fn jsonl_values(path: &Path) -> Option<Vec<Value>> {
    let file = fs::File::open(path).ok()?;
    let mut lines = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line.ok()?;
        if line.trim().is_empty() {
            continue;
        }
        lines.push(serde_json::from_str::<Value>(&line).ok()?);
    }
    Some(lines)
}

fn claude_response_key(v: &Value) -> Option<String> {
    let message = v.get("message")?;
    if let Some(id) = message
        .get("id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(format!("message:{id}"));
    }
    v.get("requestId")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|id| format!("request:{id}"))
}

/// Claude writes one JSONL row per assistant content block, repeating the
/// response's usage. Keep the last row for each stable response identity
/// (so a streaming final row wins) and count rows without an identity on
/// their own. Summation order is irrelevant, but replacing in place keeps
/// the first response's position for readability.
fn dedupe_claude_rows<'a>(rows: impl IntoIterator<Item = &'a Value>) -> Vec<&'a Value> {
    let mut out: Vec<&Value> = Vec::new();
    let mut keys = BTreeMap::new();
    for row in rows {
        if let Some(key) = claude_response_key(row) {
            if let Some(index) = keys.get(&key).copied() {
                out[index] = row;
            } else {
                keys.insert(key, out.len());
                out.push(row);
            }
        } else {
            out.push(row);
        }
    }
    out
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
    let mut rows = 0usize;
    let mut incomplete = false;
    let mut earliest: Option<u64> = None;
    let assistant_rows = lines[boundary + 1..]
        .iter()
        .filter(|v| message_role(v) == Some("assistant"));
    for v in dedupe_claude_rows(assistant_rows) {
        let Some(message) = v.get("message") else {
            continue;
        };
        let Some(usage) = message.get("usage") else {
            continue;
        };
        rows += 1;
        bump_earliest(&mut earliest, row_ts_ms(v));
        let (Some(input), Some(output), Some(cache_read), Some(cache_write)) = (
            req_num(usage, "input_tokens"),
            req_num(usage, "output_tokens"),
            req_num(usage, "cache_read_input_tokens"),
            req_num(usage, "cache_creation_input_tokens"),
        ) else {
            incomplete = true;
            continue;
        };
        // Claude's input_tokens is already exclusive of cache reads/writes.
        out.input_tokens = out.input_tokens.saturating_add(input);
        out.output_tokens = out.output_tokens.saturating_add(output);
        out.cache_read_tokens = Some(
            out.cache_read_tokens
                .unwrap_or(0)
                .saturating_add(cache_read),
        );
        out.cache_write_tokens = Some(
            out.cache_write_tokens
                .unwrap_or(0)
                .saturating_add(cache_write),
        );
        if let Some(model) = message.get("model").and_then(|m| m.as_str()) {
            out.model = Some(model.to_string());
        }
    }
    out.llm_calls = (rows > 0 && !incomplete).then_some(rows as u64);
    out.turn_ts_ms = earliest;
    (rows > 0 && !incomplete).then_some(out)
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
    let mut rows = 0usize;
    let mut incomplete = false;
    let mut earliest: Option<u64> = None;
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
        rows += 1;
        bump_earliest(&mut earliest, row_ts_ms(v));
        let (Some(raw_input), Some(output), Some(cache_read)) = (
            req_num(usage, "input_tokens"),
            req_num(usage, "output_tokens"),
            req_num(usage, "cached_input_tokens"),
        ) else {
            incomplete = true;
            continue;
        };
        // Codex input_tokens includes cached input. It exposes no separate
        // cache-write bucket, so writes remain in the ordinary-input bucket.
        let Some(input) = raw_input.checked_sub(cache_read) else {
            incomplete = true;
            continue;
        };
        out.input_tokens = out.input_tokens.saturating_add(input);
        out.output_tokens = out.output_tokens.saturating_add(output);
        out.cache_read_tokens = Some(
            out.cache_read_tokens
                .unwrap_or(0)
                .saturating_add(cache_read),
        );
    }
    out.llm_calls = (rows > 0 && !incomplete).then_some(rows as u64);
    out.turn_ts_ms = earliest.or_else(|| row_ts_ms(&lines[boundary]));
    (rows > 0 && !incomplete).then_some(out)
}
