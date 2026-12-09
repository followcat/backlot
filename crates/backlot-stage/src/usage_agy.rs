//! Antigravity (`agy`) numeric usage reader (AD-3).
//!
//! agy keeps one JSONL transcript per conversation under
//! `<home>/.gemini/antigravity-cli/brain/<session>/.system_generated/logs/transcript.jsonl`.
//! Each `PLANNER_RESPONSE` row is one model step; a user turn is the run of
//! planner rows after the latest `USER_INPUT` step. Only numeric fields are
//! read — `content`, `thinking` and `tool_calls` are never copied anywhere.
//! Unsupported, unreadable or incomplete input is `None`, never zero.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::usage_readers::TurnUsage;

const PLANNER: &str = "PLANNER_RESPONSE";
const USER: &str = "USER_INPUT";

/// Read the current user turn's numeric usage for an agy session. `home`
/// is the stage's `HOME`, where agy keeps its per-conversation tree.
pub(crate) fn read_agy(home: &Path, session: &str) -> Option<TurnUsage> {
    let path = home
        .join(".gemini/antigravity-cli/brain")
        .join(session)
        .join(".system_generated/logs/transcript.jsonl");
    let text = std::fs::read_to_string(path).ok()?;
    read_transcript(&text)
}

/// One planner step inside the current user turn, already validated.
struct PlannerRow {
    created_ms: u64,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
}

/// Parse a transcript. Truncated or malformed JSONL is unavailable for the
/// whole read, so a flush retry can succeed later. `CHECKPOINT` rows carry
/// token-looking fields but are never model usage; only `PLANNER_RESPONSE`
/// rows count. A `CANCELED` planner response still carries real usage and
/// counts when its numeric fields are valid, so status is never filtered.
fn read_transcript(text: &str) -> Option<TurnUsage> {
    let mut boundary: Option<u64> = None;
    let mut planners: Vec<Value> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        match v.get("type").and_then(Value::as_str) {
            Some(USER) => {
                if let Some(step) = v.get("step_index").and_then(Value::as_u64) {
                    boundary = Some(boundary.map_or(step, |b| b.max(step)));
                }
            }
            Some(PLANNER) => planners.push(v),
            _ => {}
        }
    }
    // No user input yet means no user turn to attribute usage to.
    let boundary = boundary?;
    current_turn(&planners, boundary)
}

/// Validate a current-turn planner row's required fields: a parseable
/// `created_at`, a non-empty `model`, and the three integer token buckets.
/// `step_index` is checked by the caller to place the row against the
/// `USER_INPUT` boundary. `input_tokens` is uncached input only and is never
/// reduced by `cache_read_tokens`.
fn planner_row(v: &Value) -> Option<PlannerRow> {
    Some(PlannerRow {
        created_ms: v
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(iso_to_ms)?,
        model: v
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())?
            .to_string(),
        input: v.get("input_tokens").and_then(Value::as_u64)?,
        output: v.get("output_tokens").and_then(Value::as_u64)?,
        cache_read: v.get("cache_read_tokens").and_then(Value::as_u64)?,
    })
}

/// Sum the planner rows after the latest user input. agy exposes no separate
/// cache-write bucket, so `cache_write_tokens` stays `None` rather than zero.
/// A turn that mixes models cannot be priced as one model, so it is
/// unavailable. The earliest planner row's `created_at` is the turn's stable
/// idempotency timestamp: it does not move as later rows flush, so two
/// Stop-like signals for one turn dedupe to a single record.
fn current_turn(planners: &[Value], boundary: u64) -> Option<TurnUsage> {
    let mut out = TurnUsage::default();
    let mut models = BTreeSet::new();
    let mut earliest: Option<u64> = None;
    let mut count = 0usize;
    for v in planners {
        // A row at or before the latest user input belongs to an older turn;
        // only its step index is needed to place it.
        if v.get("step_index").and_then(Value::as_u64)? <= boundary {
            continue;
        }
        let row = planner_row(v)?;
        count += 1;
        out.input_tokens = out.input_tokens.saturating_add(row.input);
        out.output_tokens = out.output_tokens.saturating_add(row.output);
        out.cache_read_tokens = Some(
            out.cache_read_tokens
                .unwrap_or(0)
                .saturating_add(row.cache_read),
        );
        models.insert(row.model);
        earliest = Some(earliest.map_or(row.created_ms, |e| e.min(row.created_ms)));
    }
    if count == 0 || models.len() != 1 {
        return None;
    }
    out.model = models.into_iter().next();
    out.cache_write_tokens = None;
    out.llm_calls = Some(count as u64);
    out.turn_ts_ms = earliest;
    Some(out)
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → Unix epoch milliseconds. Any other shape is
/// unparseable, which makes the turn unavailable rather than guessed.
pub(crate) fn iso_to_ms(s: &str) -> Option<u64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if d.next().is_some() {
        return None;
    }
    let (hms, frac) = match time.split_once('.') {
        Some((hms, frac)) => (hms, Some(frac)),
        None => (time, None),
    };
    let mut t = hms.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next()?.parse().ok()?;
    if t.next().is_some()
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let millis = match frac {
        None => 0u64,
        Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            let digits: String = f.chars().take(3).collect();
            format!("{digits:0<3}").parse().ok()?
        }
        Some(_) => return None,
    };
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    let secs = days as u64 * 86_400 + hour as u64 * 3_600 + minute as u64 * 60 + second as u64;
    Some(secs * 1_000 + millis)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
