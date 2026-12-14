//! Neutral fixture tests for numeric usage readers (AD-3).

use std::collections::BTreeSet;
use std::fs;

use serde_json::{Value, json};

use crate::test_support::TestDir;
use crate::usage_readers::{append_turn_usage, read_turn_usage, stream_usage_file, usage_path};

fn write(path: &std::path::Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn devin_fixture(home: &std::path::Path) {
    let transcript = json!({
        "schema_version": 1,
        "session_id": "sess-1",
        "steps": [
            {"source": "system", "content": "private system text"},
            {"source": "user", "content": "old private prompt"},
            {"source": "agent", "model_name": "model-a", "metrics": {"prompt_tokens": 900, "completion_tokens": 90, "cached_tokens": 9}, "private": "old"},
            {"source": "user", "content": "current private prompt"},
            {"source": "agent", "model_name": "model-a", "metrics": {"prompt_tokens": 100, "completion_tokens": 10, "cached_tokens": 7}, "private": "first"},
            {"source": "agent", "model_name": "model-a", "metrics": {"prompt_tokens": 20, "completion_tokens": 3, "cached_tokens": 2}, "private_path": "/home/user/private"}
        ]
    });
    write(
        &home.join(".local/share/devin/cli/transcripts/sess-1.json"),
        &transcript.to_string(),
    );
}

fn cmd_fixture(home: &std::path::Path, cwd: &str) {
    let lines = [
        json!({"type": "session", "private_path": "/home/user/private"}),
        json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "old private prompt"}]}}),
        json!({"type": "message", "model": "model-b", "message": {"role": "assistant", "content": [{"type": "text", "text": "private answer"}]}, "usage": {"inputTokens": 900, "outputTokens": 90, "cacheReadTokens": 9, "cacheWriteTokens": 8, "costUsd": 1.0}}),
        json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "current private prompt"}]}}),
        json!({"type": "message", "model": "model-b", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "private_tool"}]}, "usage": {"inputTokens": 100, "outputTokens": 10, "cacheReadTokens": 7, "cacheWriteTokens": 5, "costUsd": 0.2}}),
        json!({"type": "message", "message": {"role": "user", "content": [{"type": "tool_result", "content": "private output"}]}}),
        json!({"type": "message", "model": "model-b", "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": "private thought"}]}, "usage": {"inputTokens": 20, "outputTokens": 3, "cacheReadTokens": 2, "cacheWriteTokens": 1, "costUsd": 0.1}}),
    ];
    let text = lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let path = home
        .join(".commandcode/projects")
        .join(crate::runners::cmd::slug(cwd))
        .join("sess-1.jsonl");
    write(&path, &text);
}

fn claude_fixture(home: &std::path::Path, cwd: &str) {
    let lines = [
        json!({"type": "user", "message": {"role": "user", "content": "old private prompt"}}),
        json!({"type": "assistant", "message": {"role": "assistant", "model": "model-c", "content": [{"type": "text", "text": "private answer"}], "usage": {"input_tokens": 900, "output_tokens": 90, "cache_read_input_tokens": 9, "cache_creation_input_tokens": 8}}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "current private prompt"}]}}),
        json!({"type": "assistant", "message": {"role": "assistant", "model": "model-c", "content": [{"type": "tool_use", "name": "private_tool"}], "usage": {"input_tokens": 100, "output_tokens": 10, "cache_read_input_tokens": 7, "cache_creation_input_tokens": 5}}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": "private output"}]}}),
        json!({"type": "assistant", "message": {"role": "assistant", "model": "model-c", "content": [{"type": "text", "text": "private answer"}], "usage": {"input_tokens": 20, "output_tokens": 3, "cache_read_input_tokens": 2, "cache_creation_input_tokens": 1}}}),
    ];
    let text = lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let slug = cwd.replace(['/', '.'], "-");
    write(
        &home
            .join(".claude/projects")
            .join(slug)
            .join("sess-1.jsonl"),
        &text,
    );
}

fn codex_fixture(home: &std::path::Path) {
    let lines = [
        json!({"type": "session_meta", "payload": {"id": "sess-1", "cwd": "/home/user/private"}}),
        json!({"type": "event_msg", "payload": {"type": "task_started", "turn_id": "old"}}),
        json!({"type": "token_usage_record", "payload": {"usage": {"input_tokens": 900, "output_tokens": 90, "cached_input_tokens": 9, "total_tokens": 990}, "turn_token_usage": {"input_tokens": 900, "output_tokens": 90, "cached_input_tokens": 9}}}),
        json!({"type": "event_msg", "payload": {"type": "task_started", "turn_id": "current"}}),
        json!({"type": "turn_context", "payload": {"model": "model-d", "cwd": "/home/user/private"}}),
        json!({"type": "token_usage_record", "payload": {"usage": {"input_tokens": 100, "output_tokens": 10, "cached_input_tokens": 7, "total_tokens": 110}, "turn_token_usage": {"input_tokens": 100, "output_tokens": 10, "cached_input_tokens": 7}}}),
        json!({"type": "token_usage_record", "payload": {"usage": {"input_tokens": 20, "output_tokens": 3, "cached_input_tokens": 2, "total_tokens": 23}, "turn_token_usage": {"input_tokens": 120, "output_tokens": 13, "cached_input_tokens": 9}}}),
    ];
    let text = lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write(
        &home.join(".codex/sessions/2026/01/02/rollout-test.jsonl"),
        &text,
    );
}

#[test]
fn devin_reads_numeric_current_turn_only_and_never_copies_text() {
    let tmp = TestDir::new("usage-devin");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    devin_fixture(&home);

    let usage = read_turn_usage("devin", &home, "/home/user/repo", "sess-1", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 111);
    assert_eq!(usage.output_tokens, 13);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, None);
    assert_eq!(usage.model.as_deref(), Some("model-a"));

    append_turn_usage(
        &studio,
        "actor-t1-c1",
        "devin",
        &home,
        "/home/user/repo",
        "sess-1",
        "fallback",
        1234,
    );
    let text = fs::read_to_string(usage_path(&studio, "actor-t1-c1")).unwrap();
    assert!(!text.contains("private"));
    assert!(!text.contains("/home/user"));
    let value: Value = serde_json::from_str(text.trim()).unwrap();
    let keys: BTreeSet<_> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "ts_ms",
            "session",
            "model",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "llm_calls"
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
    assert_eq!(value["input_tokens"], 111);
    assert_eq!(value["output_tokens"], 13);
    assert_eq!(value["cache_read_tokens"], 9);
    assert_eq!(value["llm_calls"], 2);
}

#[test]
fn cmd_reads_numeric_current_turn_and_ignores_tool_results_as_boundary() {
    let tmp = TestDir::new("usage-cmd");
    let home = tmp.path().join("home");
    let cwd = "/home/user/repo";
    cmd_fixture(&home, cwd);

    let usage = read_turn_usage("cmd", &home, cwd, "sess-1", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 105);
    assert_eq!(usage.output_tokens, 13);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, Some(6));
    assert_eq!(usage.model.as_deref(), Some("model-b"));
}

#[test]
fn claude_reads_nested_numeric_current_turn_usage() {
    let tmp = TestDir::new("usage-claude");
    let home = tmp.path().join("home");
    let cwd = "/home/user/repo";
    claude_fixture(&home, cwd);

    let usage = read_turn_usage("claude", &home, cwd, "sess-1", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 120);
    assert_eq!(usage.output_tokens, 13);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, Some(6));
    assert_eq!(usage.model.as_deref(), Some("model-c"));
}

#[test]
fn codex_sums_response_deltas_in_current_turn_not_cumulative_turn_totals() {
    let tmp = TestDir::new("usage-codex");
    let home = tmp.path().join("home");
    codex_fixture(&home);

    let usage = read_turn_usage("codex", &home, "/home/user/repo", "sess-1", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 111);
    assert_eq!(usage.output_tokens, 13);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, None);
    assert_eq!(usage.model.as_deref(), Some("model-d"));
}

#[test]
fn incomplete_usage_writes_nothing_and_can_be_retried_after_flush() {
    let tmp = TestDir::new("usage-incomplete");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    let path = home.join(".local/share/devin/cli/transcripts/sess-1.json");
    let incomplete = json!({"steps": [
        {"source": "user", "content": "private prompt"},
        {"source": "agent", "model_name": "model-a", "metrics": {"completion_tokens": 3}}
    ]});
    write(&path, &incomplete.to_string());

    assert!(read_turn_usage("devin", &home, "/home/user/repo", "sess-1", "fallback").is_none());
    append_turn_usage(
        &studio,
        "director",
        "devin",
        &home,
        "/home/user/repo",
        "sess-1",
        "fallback",
        1234,
    );
    assert!(!usage_path(&studio, "director").exists());

    let complete = json!({"steps": [
        {"source": "user", "content": "private prompt"},
        {"source": "agent", "model_name": "model-a", "metrics": {"prompt_tokens": 10, "completion_tokens": 3, "cached_tokens": 2}}
    ]});
    write(&path, &complete.to_string());
    append_turn_usage(
        &studio,
        "director",
        "devin",
        &home,
        "/home/user/repo",
        "sess-1",
        "fallback",
        1234,
    );
    let text = fs::read_to_string(usage_path(&studio, "director")).unwrap();
    assert!(text.contains("\"input_tokens\":8"));
}

#[test]
fn no_current_turn_usage_rows_and_missing_cache_write_write_nothing() {
    let tmp = TestDir::new("usage-no-rows");
    let home = tmp.path().join("home");
    let cwd = "/home/user/repo";
    let empty_turn = json!({"steps": [{"source": "user", "content": "private prompt"}]});
    write(
        &home.join(".local/share/devin/cli/transcripts/sess-1.json"),
        &empty_turn.to_string(),
    );
    assert!(read_turn_usage("devin", &home, cwd, "sess-1", "fallback").is_none());

    let lines = [
        json!({"type": "message", "message": {"role": "user", "content": "private prompt"}}),
        json!({"type": "message", "model": "model-b", "message": {"role": "assistant", "content": "private"}, "usage": {"inputTokens": 10, "outputTokens": 3, "cacheReadTokens": 2}}),
    ];
    let text = lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write(
        &home
            .join(".commandcode/projects")
            .join(crate::runners::cmd::slug(cwd))
            .join("sess-1.jsonl"),
        &text,
    );
    assert!(read_turn_usage("cmd", &home, cwd, "sess-1", "fallback").is_none());
}

#[test]
fn append_is_idempotent_across_resampled_stop_hooks() {
    let tmp = TestDir::new("usage-dupe");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    devin_fixture(&home);
    for _ in 0..3 {
        append_turn_usage(
            &studio,
            "director",
            "devin",
            &home,
            "/home/user/repo",
            "sess-1",
            "fallback",
            1234,
        );
    }
    let text = fs::read_to_string(usage_path(&studio, "director")).unwrap();
    assert_eq!(text.lines().count(), 1);
}

#[test]
fn unsupported_and_unreadable_runners_produce_no_zero_records() {
    let tmp = TestDir::new("usage-null");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    append_turn_usage(
        &studio,
        "producer",
        "agy",
        &home,
        "/home/user/repo",
        "sess-1",
        "fallback",
        1234,
    );
    assert!(!usage_path(&studio, "producer").exists());
    append_turn_usage(
        &studio,
        "director",
        "devin",
        &home,
        "/home/user/repo",
        "missing-session",
        "fallback",
        1234,
    );
    assert!(!usage_path(&studio, "director").exists());
}

#[test]
fn stream_usage_filters_malformed_and_out_of_window_lines() {
    let tmp = TestDir::new("usage-stream");
    let path = tmp.path().join("usage.jsonl");
    write(
        &path,
        concat!(
            "{\"ts_ms\":10,\"session\":\"s\",\"model\":\"m\",\"input_tokens\":1,\"output_tokens\":2,\"cache_read_tokens\":3}\n",
            "{\"ts_ms\":20,\"session\":\"s\",\"model\":\"m\",\"input_tokens\":\"bad\",\"output_tokens\":2,\"cache_read_tokens\":3}\n",
            "not json\n"
        ),
    );
    assert_eq!(stream_usage_file(&path, None).unwrap().len(), 1);
    assert!(stream_usage_file(&path, Some(11)).unwrap().is_empty());
    assert!(
        stream_usage_file(&tmp.path().join("missing"), None)
            .unwrap()
            .is_empty()
    );
}

fn devin_step(prompt: u64, completion: u64, cached: u64, cache_write: Option<u64>) -> Value {
    let mut step = json!({
        "source": "agent",
        "model_name": "model-a",
        "metrics": {"prompt_tokens": prompt, "completion_tokens": completion, "cached_tokens": cached},
        "private": "text"
    });
    if let Some(cache_write) = cache_write {
        step["metrics"]["extra"] = json!({"cache_creation_input_tokens": cache_write});
    }
    step
}

#[test]
fn devin_system_prompt_first_turn_and_cache_write_are_counted() {
    let tmp = TestDir::new("usage-devin-system");
    let home = tmp.path().join("home");
    let transcript = json!({
        "session_id": "sess-system",
        "steps": [
            {"source": "system", "content": "private prompt file"},
            devin_step(100, 20, 7, Some(5)),
            devin_step(20, 1, 2, Some(1))
        ]
    });
    write(
        &home.join(".local/share/devin/cli/transcripts/sess-system.json"),
        &transcript.to_string(),
    );
    let usage = read_turn_usage("devin", &home, "", "sess-system", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 105);
    assert_eq!(usage.output_tokens, 21);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, Some(6));
}

#[test]
fn devin_user_boundary_excludes_system_first_turn_after_followup() {
    let tmp = TestDir::new("usage-devin-followup");
    let home = tmp.path().join("home");
    let transcript = json!({
        "session_id": "sess-follow",
        "steps": [
            {"source": "system", "content": "private prompt file"},
            devin_step(100, 20, 7, Some(5)),
            {"source": "user", "content": "private followup"},
            devin_step(10, 5, 0, None)
        ]
    });
    write(
        &home.join(".local/share/devin/cli/transcripts/sess-follow.json"),
        &transcript.to_string(),
    );
    let usage = read_turn_usage("devin", &home, "", "sess-follow", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(0));
    assert_eq!(usage.cache_write_tokens, None);
}

fn claude_usage_row(id: &str, input: u64, output: u64, read: u64, write: u64) -> Value {
    json!({
        "type": "assistant",
        "requestId": format!("req-{id}"),
        "message": {
            "id": id,
            "role": "assistant",
            "model": "model-c",
            "content": [{"type": "text", "text": "private answer"}],
            "usage": {
                "input_tokens": input,
                "output_tokens": output,
                "cache_read_input_tokens": read,
                "cache_creation_input_tokens": write
            }
        }
    })
}

#[test]
fn claude_stream_duplicates_count_once_and_meta_rows_do_not_move_boundary() {
    let tmp = TestDir::new("usage-claude-dupe");
    let home = tmp.path().join("home");
    let cwd = "/home/user/repo";
    let lines = [
        json!({"type":"user", "message":{"role":"user", "content":[{"type":"text","text":"private prompt"}]}}),
        claude_usage_row("msg-1", 30, 6, 1, 2),
        claude_usage_row("msg-1", 35, 7, 3, 4),
        json!({"type":"user", "isMeta":true, "message":{"role":"user", "content":[{"type":"text","text":"synthetic"}]}}),
        json!({"type":"user", "isCompactSummary":true, "message":{"role":"user", "content":[{"type":"text","text":"compact"}]}}),
        claude_usage_row("msg-2", 10, 2, 0, 0),
    ];
    let text = lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write(
        &home.join(".claude/projects/-home-user-repo/sess-claude.jsonl"),
        &text,
    );
    let usage = read_turn_usage("claude", &home, cwd, "sess-claude", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 45);
    assert_eq!(usage.output_tokens, 9);
    assert_eq!(usage.cache_read_tokens, Some(3));
    assert_eq!(usage.cache_write_tokens, Some(4));
}

#[test]
fn malformed_runner_jsonl_waits_for_complete_rewrite() {
    let tmp = TestDir::new("usage-jsonl-flush");
    let home = tmp.path().join("home");
    let cwd = "/home/user/repo";
    let good = [
        json!({"type":"message", "message":{"role":"user", "content":[{"type":"text","text":"private prompt"}]}}),
        json!({"type":"message", "model":"model-b", "message":{"role":"assistant", "content":[{"type":"text","text":"private"}]}, "usage":{"inputTokens":20, "outputTokens":5, "cacheReadTokens":1, "cacheWriteTokens":3}}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    let path = home
        .join(".commandcode/projects")
        .join(crate::runners::cmd::slug(cwd))
        .join("sess-flush.jsonl");
    write(&path, &format!("{good}\n{{\"message\":"));
    assert!(read_turn_usage("cmd", &home, cwd, "sess-flush", "fallback").is_none());
    write(&path, &format!("{good}\n"));
    let usage = read_turn_usage("cmd", &home, cwd, "sess-flush", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 16);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(1));
    assert_eq!(usage.cache_write_tokens, Some(3));
}

fn build_devin_sessions_db(home: &std::path::Path, script_args: &[&str], py_body: &str) {
    let db = home.join(".local/share/devin/cli/sessions.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let status = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_body)
        .arg(&db)
        .args(script_args)
        .status()
        .expect("python3 available for sqlite fixture");
    assert!(status.success(), "python3 sqlite fixture failed");
}

#[test]
fn devin_falls_back_to_sessions_db_and_follows_main_chain_id() {
    let tmp = TestDir::new("usage-devin-db");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    build_devin_sessions_db(
        &home,
        &["sess-db"],
        r#"
import json, sqlite3, sys
con = sqlite3.connect(sys.argv[1])
con.execute("CREATE TABLE sessions (id TEXT PRIMARY KEY, model TEXT, main_chain_id INTEGER)")
con.execute("CREATE TABLE message_nodes (row_id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, node_id INTEGER, parent_node_id INTEGER, chat_message TEXT)")
sid = sys.argv[2]
con.execute("INSERT INTO sessions VALUES (?, ?, ?)", (sid, "swe-2-1-max", 5))
nodes = [
    (0, None, {"role": "system", "content": "private system"}),
    (1, 0, {"role": "user", "content": "old private prompt"}),
    (2, 1, {"role": "assistant", "content": "old private", "metadata": {"created_at": "2026-12-14T01:00:00Z", "generation_model": "swe-2-1-max", "metrics": {"input_tokens": 900, "output_tokens": 90, "cache_read_tokens": 9, "cache_creation_tokens": None}}}),
    (3, 2, {"role": "user", "content": "current private prompt"}),
    (4, 3, {"role": "assistant", "content": "step1 private", "metadata": {"created_at": "2026-12-14T02:32:55.123456Z", "generation_model": "swe-2-1-max", "metrics": {"input_tokens": 100, "output_tokens": 10, "cache_read_tokens": 7, "cache_creation_tokens": None}}}),
    (5, 4, {"role": "assistant", "content": "step2 private", "metadata": {"created_at": "2026-12-14T02:33:01.000000Z", "generation_model": "swe-2-1-max", "metrics": {"input_tokens": 20, "output_tokens": 3, "cache_read_tokens": 2, "cache_creation_tokens": 4}}}),
    # Compaction side-branch at higher node_ids must be ignored because main_chain_id == 5.
    (6, 5, {"role": "user", "content": "Now summarize the conversation above"}),
    (7, 6, {"role": "assistant", "content": "summary", "metadata": {"created_at": "2026-12-14T02:34:00Z", "generation_model": "swe-2-1-max", "metrics": {"input_tokens": 99999, "output_tokens": 9999, "cache_read_tokens": 0, "cache_creation_tokens": None}}}),
]
for nid, pid, msg in nodes:
    con.execute("INSERT INTO message_nodes (session_id, node_id, parent_node_id, chat_message) VALUES (?, ?, ?, ?)", (sid, nid, pid, json.dumps(msg)))
con.commit()
"#,
    );

    let usage = read_turn_usage("devin", &home, "/tmp", "sess-db", "fallback").unwrap();
    assert_eq!(usage.input_tokens, 120);
    assert_eq!(usage.output_tokens, 13);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, Some(4));
    assert_eq!(usage.llm_calls, Some(2));
    assert_eq!(usage.model.as_deref(), Some("swe-2-1-max"));
    assert!(usage.turn_ts_ms.is_some());

    assert!(append_turn_usage(
        &studio,
        "actor-t1-c1",
        "devin",
        &home,
        "/tmp",
        "sess-db",
        "fallback",
        99_999,
    ));
    let raw = fs::read_to_string(usage_path(&studio, "actor-t1-c1")).unwrap();
    assert!(!raw.contains("private"), "must never copy transcript text");
    assert!(!raw.contains("summarize"));
}
