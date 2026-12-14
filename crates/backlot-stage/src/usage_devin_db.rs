//! Read-only SQLite fallback for `devin` turn usage (`sessions.db`).
//!
//! `devin` writes `<home>/.local/share/devin/cli/transcripts/<session>.json`
//! when a turn settles, but one-shot audit/build roles are often closed right
//! after a `PostToolUse` verdict/delivery before `Stop` fires. Every LLM call
//! is already committed to `<home>/.local/share/devin/cli/sessions.db`
//! (`message_nodes`, indexed on `session_id`) before the tool call runs.
//!
//! This reader extracts ONLY numeric usage fields, model names and timestamps
//! via SQLite `json_extract` — message text, prompts and tool payloads never
//! leave the database.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::discover::{ExecCall, real_exec};
use crate::usage_readers::TurnUsage;
use crate::usage_runner_readers::{parse_iso_utc_ms, safe_id};

const DB_TIMEOUT: Duration = Duration::from_millis(1_500);

const PYTHON_QUERY: &str = "\
import json, sqlite3, sys, urllib.parse
uri = 'file:' + urllib.parse.quote(sys.argv[1], safe='/') + '?mode=ro'
con = sqlite3.connect(uri, uri=True, timeout=1.0)
q1 = \"\"\"SELECT m.node_id, m.parent_node_id,
    json_extract(m.chat_message, '$.role'),
    json_type(m.chat_message, '$.metadata.metrics'),
    json_extract(m.chat_message, '$.metadata.created_at'),
    json_extract(m.chat_message, '$.metadata.generation_model'),
    json_extract(m.chat_message, '$.metadata.metrics.input_tokens'),
    json_extract(m.chat_message, '$.metadata.metrics.output_tokens'),
    json_extract(m.chat_message, '$.metadata.metrics.cache_read_tokens'),
    json_extract(m.chat_message, '$.metadata.metrics.cache_creation_tokens'),
    s.main_chain_id, s.model
    FROM message_nodes m LEFT JOIN sessions s ON s.id = m.session_id
    WHERE m.session_id = ? ORDER BY m.node_id ASC\"\"\"
try:
    rows = con.execute(q1, (sys.argv[2],)).fetchall()
except sqlite3.OperationalError:
    q2 = \"\"\"SELECT node_id, parent_node_id,
        json_extract(chat_message, '$.role'),
        json_type(chat_message, '$.metadata.metrics'),
        json_extract(chat_message, '$.metadata.created_at'),
        json_extract(chat_message, '$.metadata.generation_model'),
        json_extract(chat_message, '$.metadata.metrics.input_tokens'),
        json_extract(chat_message, '$.metadata.metrics.output_tokens'),
        json_extract(chat_message, '$.metadata.metrics.cache_read_tokens'),
        json_extract(chat_message, '$.metadata.metrics.cache_creation_tokens'),
        NULL, NULL
        FROM message_nodes WHERE session_id = ? ORDER BY node_id ASC\"\"\"
    rows = con.execute(q2, (sys.argv[2],)).fetchall()
keys = (
    'node_id', 'parent_node_id', 'role', 'has_metrics', 'created_at', 'model',
    'input_tokens', 'output_tokens', 'cache_read_tokens', 'cache_creation_tokens',
    'main_chain_id', 'session_model'
)
print(json.dumps([dict(zip(keys, r)) for r in rows]))
";

/// Read the current turn's numeric usage from `<home>/.local/share/devin/cli/sessions.db`.
/// Uses indexed single-session queries (`message_nodes(session_id)` and
/// `sessions(id)`) with a 1.5 s ceiling; tries `sqlite3 -readonly -json` first
/// and falls back to read-only `python3` sqlite3 for headless hosts without
/// the `sqlite3` CLI.
pub(crate) fn read_devin_sessions_db(home: &Path, session: &str) -> Option<TurnUsage> {
    if !safe_id(session) {
        return None;
    }
    let db = home.join(".local/share/devin/cli/sessions.db");
    if !db.is_file() {
        return None;
    }
    let rows = query_session_rows(&db, session)?;
    parse_devin_db_rows(&rows)
}

fn query_session_rows(db: &Path, session: &str) -> Option<Vec<Value>> {
    let db_str = db.to_string_lossy().into_owned();
    let cwd = db
        .parent()
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".to_string());
    // `session` was already validated by `safe_id` (`[A-Za-z0-9_-]+`).
    let sql = format!(
        "SELECT \
            m.node_id AS node_id, \
            m.parent_node_id AS parent_node_id, \
            json_extract(m.chat_message, '$.role') AS role, \
            json_type(m.chat_message, '$.metadata.metrics') AS has_metrics, \
            json_extract(m.chat_message, '$.metadata.created_at') AS created_at, \
            json_extract(m.chat_message, '$.metadata.generation_model') AS model, \
            json_extract(m.chat_message, '$.metadata.metrics.input_tokens') AS input_tokens, \
            json_extract(m.chat_message, '$.metadata.metrics.output_tokens') AS output_tokens, \
            json_extract(m.chat_message, '$.metadata.metrics.cache_read_tokens') AS cache_read_tokens, \
            json_extract(m.chat_message, '$.metadata.metrics.cache_creation_tokens') AS cache_creation_tokens, \
            s.main_chain_id AS main_chain_id, \
            s.model AS session_model \
         FROM message_nodes m \
         LEFT JOIN sessions s ON s.id = m.session_id \
         WHERE m.session_id = '{session}' \
         ORDER BY m.node_id ASC;"
    );
    let sqlite_out = real_exec(&ExecCall {
        argv: vec![
            "sqlite3".into(),
            "-readonly".into(),
            "-json".into(),
            db_str.clone(),
            sql,
        ],
        cwd: cwd.clone(),
        timeout: DB_TIMEOUT,
    })
    .ok()
    .and_then(|raw| serde_json::from_str::<Vec<Value>>(raw.trim()).ok());
    if let Some(rows) = sqlite_out {
        return Some(rows);
    }
    let py_out = real_exec(&ExecCall {
        argv: vec![
            "python3".into(),
            "-c".into(),
            PYTHON_QUERY.into(),
            db_str,
            session.into(),
        ],
        cwd,
        timeout: DB_TIMEOUT,
    })
    .ok()?;
    serde_json::from_str::<Vec<Value>>(py_out.trim()).ok()
}

fn parse_devin_db_rows(rows: &[Value]) -> Option<TurnUsage> {
    if rows.is_empty() {
        return None;
    }
    let by_id: HashMap<i64, &Value> = rows
        .iter()
        .filter_map(|r| r.get("node_id").and_then(Value::as_i64).map(|id| (id, r)))
        .collect();
    let main_chain_id = rows
        .iter()
        .find_map(|r| r.get("main_chain_id").and_then(Value::as_i64));
    let session_model = rows.iter().find_map(|r| {
        r.get("session_model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    });
    // Prefer `sessions.main_chain_id` so compaction/summarization side-branches
    // created at higher node_ids never hijack the main conversation chain.
    let head = match main_chain_id {
        Some(id) if by_id.contains_key(&id) => id,
        _ => *by_id.keys().max()?,
    };
    let mut visited = HashSet::new();
    let mut chain = Vec::new();
    let mut cur = head;
    while visited.insert(cur)
        && let Some(node) = by_id.get(&cur).copied()
    {
        chain.push(node);
        let Some(parent) = node.get("parent_node_id").and_then(Value::as_i64) else {
            break;
        };
        cur = parent;
    }
    chain.reverse();

    let start = chain
        .iter()
        .rposition(|r| r.get("role").and_then(Value::as_str) == Some("user"))
        .map_or(0, |i| i + 1);
    let mut out = TurnUsage::default();
    let mut count = 0usize;
    let mut incomplete = false;
    let mut earliest: Option<u64> = None;

    for row in &chain[start..] {
        if row.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if row.get("has_metrics").and_then(Value::as_str) != Some("object") {
            continue;
        }
        count += 1;
        if let Some(ts) = row
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(parse_iso_utc_ms)
        {
            earliest = Some(earliest.map_or(ts, |prev| prev.min(ts)));
        }
        let (Some(input), Some(output)) = (
            row.get("input_tokens").and_then(Value::as_u64),
            row.get("output_tokens").and_then(Value::as_u64),
        ) else {
            incomplete = true;
            continue;
        };
        // In `sessions.db`, `metadata.metrics.input_tokens` is already the
        // ordinary (non-cached) input bucket (`input_tokens + cache_read_tokens
        // == context_input_tokens`), so unlike `transcripts/<session>.json` we
        // do not subtract cached tokens.
        let cached = match row.get("cache_read_tokens") {
            None | Some(Value::Null) => 0,
            Some(v) => match v.as_u64() {
                Some(n) => n,
                None => {
                    incomplete = true;
                    continue;
                }
            },
        };
        let cache_write = match row.get("cache_creation_tokens") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(n) => Some(n),
                None => {
                    incomplete = true;
                    continue;
                }
            },
        };
        out.input_tokens = out.input_tokens.saturating_add(input);
        out.output_tokens = out.output_tokens.saturating_add(output);
        out.cache_read_tokens = Some(out.cache_read_tokens.unwrap_or(0).saturating_add(cached));
        if let Some(cw) = cache_write {
            out.cache_write_tokens = Some(out.cache_write_tokens.unwrap_or(0).saturating_add(cw));
        }
        if let Some(model) = row
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or(session_model)
        {
            out.model = Some(model.to_string());
        }
    }
    out.llm_calls = (count > 0 && !incomplete).then_some(count as u64);
    out.turn_ts_ms = earliest;
    (count > 0 && !incomplete).then_some(out)
}
