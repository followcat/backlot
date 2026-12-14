//! Numeric per-turn usage reader for `pi` and `omp` session JSONL files.
//!
//! `pi` and `omp` keep per-role transcripts under
//! `<studio>/roles/<role>/{pi,omp}-sessions/*.jsonl` rather than under `$HOME`
//! and use `{pi,omp}-signals.jsonl` instead of `signals.jsonl`.
//! Each `{"type":"message","message":{"role":"user",...}}` entry starts a turn;
//! subsequent `{"role":"assistant","usage":{...}}` entries before the next user
//! message belong to that turn. Only numeric usage fields, model ids and turn
//! timestamps leave this module — message text and tool payloads are never copied.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::usage_readers::{self, UsageRecord};
use crate::usage_runner_readers::{parse_iso_utc_ms, safe_id};

pub(crate) fn pi_sessions_dir(dir: &Path, role: &str) -> PathBuf {
    dir.join("roles").join(role).join("pi-sessions")
}

pub(crate) fn omp_sessions_dir(dir: &Path, role: &str) -> PathBuf {
    dir.join("roles").join(role).join("omp-sessions")
}

pub(crate) fn sessions_dir_for(dir: &Path, role: &str, runner: &str) -> Option<PathBuf> {
    match runner {
        "pi" => Some(pi_sessions_dir(dir, role)),
        "omp" => Some(omp_sessions_dir(dir, role)),
        _ => None,
    }
}

fn filename_matches_session(name: &str, session: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    stem == session
        || stem
            .strip_suffix(session)
            .is_some_and(|prefix| prefix.ends_with('_'))
}

fn filename_session_id(path: &Path) -> Option<String> {
    let stem = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let id = match stem.rsplit_once('_') {
        Some((_, tail)) if safe_id(tail) => tail,
        _ if safe_id(stem) => stem,
        _ => return None,
    };
    Some(id.to_string())
}

fn header_session_id(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(trimmed).ok()?;
        if v.get("type").and_then(Value::as_str) == Some("session") {
            return v
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| safe_id(s))
                .map(str::to_string);
        }
        return None;
    }
    None
}

fn file_mtime_nanos(path: &Path) -> u128 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

pub(crate) fn find_session_file(sessions_dir: &Path, session: &str) -> Option<PathBuf> {
    if !safe_id(session) {
        return None;
    }
    let entries = fs::read_dir(sessions_dir).ok()?;
    let mut jsonl_files = Vec::new();
    let mut matched = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".jsonl") {
            continue;
        }
        if filename_matches_session(name, session) {
            matched.push(path);
        } else {
            jsonl_files.push(path);
        }
    }
    if matched.is_empty() {
        for path in jsonl_files {
            if header_session_id(&path).as_deref() == Some(session) {
                matched.push(path);
            }
        }
    }
    matched
        .into_iter()
        .max_by_key(|p| (file_mtime_nanos(p), p.file_name().map(|n| n.to_os_string())))
}

/// Fingerprint `(len, mtime)` of a `pi` or `omp` session file so idle polling
/// skips reparsing unchanged files while immediately noticing new turns.
pub(crate) fn session_stamp_for(
    dir: &Path,
    role: &str,
    runner: &str,
    session: &str,
) -> Option<u64> {
    let sessions_dir = sessions_dir_for(dir, role, runner)?;
    let path = find_session_file(&sessions_dir, session)?;
    let meta = fs::metadata(&path).ok()?;
    let len = meta.len();
    if len == 0 {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0u64, 0u32), |d| (d.as_secs(), d.subsec_nanos()));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for chunk in [
        len.to_le_bytes().as_slice(),
        mtime.0.to_le_bytes().as_slice(),
        mtime.1.to_le_bytes().as_slice(),
    ] {
        for &b in chunk {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Some(h)
}

#[cfg(test)]
pub(crate) fn session_stamp(dir: &Path, role: &str, session: &str) -> Option<u64> {
    session_stamp_for(dir, role, "pi", session)
}

#[derive(Default)]
struct TurnAcc {
    earliest_ms: Option<u64>,
    model: Option<String>,
    input: u64,
    output: u64,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    calls: u64,
}

impl TurnAcc {
    fn flush_into(&mut self, out: &mut Vec<TurnAcc>) {
        if self.calls > 0 {
            out.push(std::mem::take(self));
        } else {
            *self = Self::default();
        }
    }
}

fn opt_u64_field(obj: &Value, key: &str) -> Result<Option<u64>, ()> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or(()),
    }
}

fn row_ts_ms(outer: &Value, msg: &Value) -> Option<u64> {
    outer
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_iso_utc_ms)
        .or_else(|| {
            msg.get("timestamp")
                .and_then(Value::as_u64)
                .filter(|&n| n > 0)
        })
}

fn parse_pi_session_file(
    path: &Path,
    expected_session: Option<&str>,
    fallback_model: &str,
    allow_partial: bool,
) -> Option<Vec<UsageRecord>> {
    let file = fs::File::open(path).ok()?;
    let mut header_sid: Option<String> = None;
    let mut current_model: Option<String> = None;
    let mut acc = TurnAcc::default();
    let mut turns: Vec<TurnAcc> = Vec::new();

    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) if allow_partial => break,
            Err(_) => return None,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) if allow_partial => continue,
            Err(_) => return None,
        };
        match v.get("type").and_then(Value::as_str) {
            Some("session") => {
                if let Some(id) = v
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(exp) = expected_session
                        && id != exp
                    {
                        return None;
                    }
                    header_sid = Some(id.to_string());
                }
            }
            Some("model_change") => {
                if let Some(m) = v
                    .get("modelId")
                    .or_else(|| v.get("model"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    current_model = Some(m.to_string());
                }
            }
            Some("message") => {
                let Some(msg) = v.get("message") else {
                    continue;
                };
                match msg.get("role").and_then(Value::as_str) {
                    Some("user") => acc.flush_into(&mut turns),
                    Some("assistant") => {
                        let Some(usage) = msg.get("usage").filter(|u| u.is_object()) else {
                            continue;
                        };
                        let stop = msg.get("stopReason").and_then(Value::as_str);
                        let is_abort_or_err = matches!(stop, Some("error" | "aborted"));
                        let parsed = (|| -> Result<(u64, u64, Option<u64>, Option<u64>), ()> {
                            let input = usage.get("input").and_then(Value::as_u64).ok_or(())?;
                            let output = usage.get("output").and_then(Value::as_u64).ok_or(())?;
                            let cache_read = opt_u64_field(usage, "cacheRead")?;
                            let cache_write = opt_u64_field(usage, "cacheWrite")?;
                            Ok((input, output, cache_read, cache_write))
                        })();
                        let (input, output, cache_read, cache_write) = match parsed {
                            Ok(vals) => vals,
                            Err(()) if is_abort_or_err || allow_partial => continue,
                            Err(()) => return None,
                        };
                        if is_abort_or_err
                            && input == 0
                            && output == 0
                            && cache_read.unwrap_or(0) == 0
                            && cache_write.unwrap_or(0) == 0
                        {
                            continue;
                        }
                        let Some(ts_ms) = row_ts_ms(&v, msg) else {
                            if allow_partial {
                                continue;
                            }
                            return None;
                        };
                        let row_model = msg
                            .get("model")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or_else(|| current_model.clone())
                            .or_else(|| {
                                (!fallback_model.is_empty()).then(|| fallback_model.to_string())
                            });
                        let Some(row_model) = row_model else {
                            if allow_partial {
                                continue;
                            }
                            return None;
                        };
                        if acc.calls > 0 && acc.model.as_deref() != Some(row_model.as_str()) {
                            acc.flush_into(&mut turns);
                        }
                        acc.earliest_ms = Some(acc.earliest_ms.map_or(ts_ms, |e| e.min(ts_ms)));
                        acc.model = Some(row_model);
                        acc.input = acc.input.saturating_add(input);
                        acc.output = acc.output.saturating_add(output);
                        if let Some(cr) = cache_read {
                            acc.cache_read = Some(acc.cache_read.unwrap_or(0).saturating_add(cr));
                        }
                        if let Some(cw) = cache_write {
                            acc.cache_write = Some(acc.cache_write.unwrap_or(0).saturating_add(cw));
                        }
                        acc.calls += 1;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    acc.flush_into(&mut turns);
    if turns.is_empty() {
        return None;
    }
    let session = header_sid
        .or_else(|| expected_session.map(str::to_string))
        .or_else(|| filename_session_id(path))?;
    let records: Vec<UsageRecord> = turns
        .into_iter()
        .filter_map(|t| {
            Some(UsageRecord {
                ts_ms: t.earliest_ms?,
                session: session.clone(),
                model: t.model?,
                input_tokens: t.input,
                output_tokens: t.output,
                cache_read_tokens: t.cache_read,
                cache_write_tokens: t.cache_write,
                llm_calls: Some(t.calls),
            })
        })
        .collect();
    (!records.is_empty()).then_some(records)
}

/// Sync every turn of `session` from `<dir>/roles/<role>/{pi,omp}-sessions/*.jsonl`
/// into `<dir>/roles/<role>/usage.jsonl`. Idempotent on `(ts_ms, session)`:
/// unchanged turns are no-ops and growing turns upgrade atomically.
pub(crate) fn sync_session_usage(
    dir: &Path,
    role: &str,
    runner: &str,
    session: &str,
    fallback_model: &str,
) -> bool {
    let Some(sessions_dir) = sessions_dir_for(dir, role, runner) else {
        return false;
    };
    let Some(path) = find_session_file(&sessions_dir, session) else {
        return false;
    };
    let Some(records) = parse_pi_session_file(&path, Some(session), fallback_model, false) else {
        return false;
    };
    let out_path = usage_readers::usage_path(dir, role);
    let mut ok = true;
    for rec in records {
        if !usage_readers::write_record(&out_path, rec) {
            ok = false;
        }
    }
    ok
}

#[cfg(test)]
pub(crate) fn sync_pi_session_usage(
    dir: &Path,
    role: &str,
    session: &str,
    fallback_model: &str,
) -> bool {
    sync_session_usage(dir, role, "pi", session, fallback_model)
}

fn read_sessions_dir_records(
    sessions_dir: &Path,
    since_ms: Option<u64>,
    fallback_model: &str,
) -> Vec<UsageRecord> {
    let Ok(entries) = fs::read_dir(sessions_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".jsonl"))
        })
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let Some(records) = parse_pi_session_file(&path, None, fallback_model, true) else {
            continue;
        };
        out.extend(
            records
                .into_iter()
                .filter(|r| since_ms.is_none_or(|cutoff| r.ts_ms >= cutoff)),
        );
    }
    out
}

/// Read-only scan of every `pi` session file under `<dir>/roles/<role>/pi-sessions/`
/// for `backlot metrics`, recovering historical `pi` turns that predate live capture.
pub(crate) fn read_role_pi_records(
    dir: &Path,
    role: &str,
    since_ms: Option<u64>,
    fallback_model: &str,
) -> Vec<UsageRecord> {
    read_sessions_dir_records(&pi_sessions_dir(dir, role), since_ms, fallback_model)
}

/// Read-only scan of every `omp` session file under `<dir>/roles/<role>/omp-sessions/`
/// for `backlot metrics`, recovering historical `omp` turns that predate live capture.
pub(crate) fn read_role_omp_records(
    dir: &Path,
    role: &str,
    since_ms: Option<u64>,
    fallback_model: &str,
) -> Vec<UsageRecord> {
    read_sessions_dir_records(&omp_sessions_dir(dir, role), since_ms, fallback_model)
}
