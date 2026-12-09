//! Neutral fixture tests for the agy numeric usage reader (AD-3).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::test_support::TestDir;
use crate::usage_agy::iso_to_ms;
use crate::usage_readers::{append_turn_usage, read_turn_usage, stream_usage_file, usage_path};

const SESSION: &str = "sess-agy";

fn transcript_path(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli/brain")
        .join(SESSION)
        .join(".system_generated/logs/transcript.jsonl")
}

fn write_rows(home: &Path, rows: &[Value]) {
    let text = rows
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let path = transcript_path(home);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn user_input(step: u64) -> Value {
    json!({
        "type": "USER_INPUT",
        "step_index": step,
        "created_at": "2026-01-02T03:04:00Z",
        "content": "private user text"
    })
}

fn planner(step: u64, created: &str, model: &str, input: u64, output: u64, read: u64) -> Value {
    json!({
        "type": "PLANNER_RESPONSE",
        "status": "DONE",
        "step_index": step,
        "created_at": created,
        "model": model,
        "input_tokens": input,
        "output_tokens": output,
        "cache_read_tokens": read,
        "content": "private answer",
        "thinking": "private thought",
        "tool_calls": [{"name": "private_tool"}]
    })
}

fn read(home: &Path) -> Option<crate::usage_readers::TurnUsage> {
    read_turn_usage("agy", home, "/home/user/repo", SESSION, "fallback")
}

#[test]
fn agy_sums_planner_rows_of_the_current_turn_and_writes_one_record() {
    let tmp = TestDir::new("usage-agy-turn");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    write_rows(
        &home,
        &[
            user_input(0),
            planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7),
            planner(2, "2026-01-02T03:04:06Z", "model-a", 30, 5, 2),
        ],
    );

    let usage = read(&home).expect("current turn usage");
    assert_eq!(usage.input_tokens, 130);
    assert_eq!(usage.output_tokens, 25);
    assert_eq!(usage.cache_read_tokens, Some(9));
    assert_eq!(usage.cache_write_tokens, None);
    assert_eq!(usage.llm_calls, Some(2));
    assert_eq!(usage.model.as_deref(), Some("model-a"));
    // The first planner row's timestamp is the turn's stable identity.
    assert_eq!(usage.turn_ts_ms, iso_to_ms("2026-01-02T03:04:05Z"));

    assert!(append_turn_usage(
        &studio,
        "producer",
        "agy",
        &home,
        "/home/user/repo",
        SESSION,
        "fallback",
        9_999,
    ));

    let written = fs::read_to_string(usage_path(&studio, "producer")).unwrap();
    assert_eq!(written.lines().count(), 1, "{written}");
    assert!(!written.contains("private"));
    assert!(!written.contains("/home/user"));
    let value: Value = serde_json::from_str(written.trim()).unwrap();
    assert_eq!(value["ts_ms"], usage.turn_ts_ms.unwrap());
    assert_eq!(value["session"], SESSION);
    assert_eq!(value["model"], "model-a");
    assert_eq!(value["input_tokens"], 130);
    assert_eq!(value["output_tokens"], 25);
    assert_eq!(value["cache_read_tokens"], 9);
    assert_eq!(value["cache_write_tokens"], Value::Null);
    assert_eq!(value["llm_calls"], 2);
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
    // The written rows stream through the generic metrics path unchanged.
    let streamed = stream_usage_file(&usage_path(&studio, "producer"), None).unwrap();
    assert_eq!(streamed.len(), 1);
    assert_eq!(streamed[0].input_tokens, 130);
    assert_eq!(streamed[0].llm_calls, Some(2));
}

#[test]
fn agy_ignores_planner_rows_before_the_latest_user_input() {
    let tmp = TestDir::new("usage-agy-prefix");
    let home = tmp.path().join("home");
    write_rows(
        &home,
        &[
            planner(0, "2026-01-02T03:03:00Z", "model-a", 900, 90, 9),
            planner(1, "2026-01-02T03:03:10Z", "model-a", 900, 90, 9),
            // An older turn's row may be incomplete; it must not poison the
            // current turn's read.
            json!({"type": "PLANNER_RESPONSE", "step_index": 2, "input_tokens": 5}),
            user_input(5),
            planner(6, "2026-01-02T03:04:05Z", "model-a", 10, 2, 1),
        ],
    );
    let usage = read(&home).expect("current turn usage");
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 2);
    assert_eq!(usage.cache_read_tokens, Some(1));
    assert_eq!(usage.turn_ts_ms, iso_to_ms("2026-01-02T03:04:05Z"));
}

#[test]
fn agy_counts_canceled_planner_rows_and_excludes_checkpoints() {
    let tmp = TestDir::new("usage-agy-canceled");
    let home = tmp.path().join("home");
    let mut canceled = planner(2, "2026-01-02T03:04:06Z", "model-a", 30, 5, 2);
    canceled["status"] = json!("CANCELED");
    write_rows(
        &home,
        &[
            user_input(0),
            planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7),
            canceled,
            json!({
                "type": "CHECKPOINT",
                "step_index": 3,
                "created_at": "2026-01-02T03:04:07Z",
                "input_tokens": 7_000,
                "output_tokens": 700,
                "cache_read_tokens": 70
            }),
        ],
    );
    let usage = read(&home).expect("current turn usage");
    assert_eq!(usage.input_tokens, 130);
    assert_eq!(usage.output_tokens, 25);
    assert_eq!(usage.cache_read_tokens, Some(9));
}

#[test]
fn agy_mixed_models_make_the_turn_unavailable() {
    let tmp = TestDir::new("usage-agy-mixed");
    let home = tmp.path().join("home");
    write_rows(
        &home,
        &[
            user_input(0),
            planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7),
            planner(2, "2026-01-02T03:04:06Z", "model-b", 30, 5, 2),
        ],
    );
    assert!(read(&home).is_none());
}

#[test]
fn agy_planner_row_with_missing_number_makes_the_turn_unavailable() {
    let tmp = TestDir::new("usage-agy-incomplete");
    let home = tmp.path().join("home");
    let mut row = planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7);
    row.as_object_mut().unwrap().remove("output_tokens");
    write_rows(&home, &[user_input(0), row]);
    assert!(read(&home).is_none());
}

#[test]
fn agy_malformed_jsonl_makes_the_read_unavailable_for_retry() {
    let tmp = TestDir::new("usage-agy-malformed");
    let home = tmp.path().join("home");
    let good = [
        user_input(0),
        planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7),
    ];
    let mut text = good
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    text.push_str("\n{\"type\":\"PLANNER_RESPONSE\"");
    let path = transcript_path(&home);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    assert!(read(&home).is_none());

    // The runner finishes flushing: the same turn is readable again.
    write_rows(&home, &good);
    assert_eq!(read(&home).unwrap().input_tokens, 100);
}

#[test]
fn agy_no_current_turn_rows_writes_nothing() {
    let tmp = TestDir::new("usage-agy-no-rows");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    write_rows(&home, &[user_input(0)]);
    assert!(read(&home).is_none());
    assert!(!append_turn_usage(
        &studio,
        "producer",
        "agy",
        &home,
        "/home/user/repo",
        SESSION,
        "fallback",
        1_000,
    ));
    assert!(!usage_path(&studio, "producer").exists());

    // Without any user input there is no user turn to attribute usage to.
    let other = tmp.path().join("home-empty");
    write_rows(
        &other,
        &[planner(1, "2026-01-02T03:04:05Z", "model-a", 9, 1, 0)],
    );
    assert!(read(&other).is_none());
}

#[test]
fn agy_duplicate_stops_with_different_timestamps_write_one_record() {
    let tmp = TestDir::new("usage-agy-dupe");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    write_rows(
        &home,
        &[
            user_input(0),
            planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7),
            planner(2, "2026-01-02T03:04:06Z", "model-a", 30, 5, 2),
        ],
    );
    for stop_ms in [4_000, 4_003] {
        assert!(append_turn_usage(
            &studio,
            "producer",
            "agy",
            &home,
            "/home/user/repo",
            SESSION,
            "fallback",
            stop_ms,
        ));
    }
    let written = fs::read_to_string(usage_path(&studio, "producer")).unwrap();
    assert_eq!(written.lines().count(), 1, "{written}");
    let value: Value = serde_json::from_str(written.trim()).unwrap();
    assert_eq!(value["input_tokens"], 130);
    assert_eq!(value["output_tokens"], 25);
    assert_eq!(value["cache_read_tokens"], 9);
}

#[test]
fn agy_later_complete_read_replaces_a_partial_record() {
    let tmp = TestDir::new("usage-agy-partial");
    let home = tmp.path().join("home");
    let studio = tmp.path().join("studio");
    let first = planner(1, "2026-01-02T03:04:05Z", "model-a", 100, 20, 7);
    write_rows(&home, &[user_input(0), first.clone()]);
    assert!(append_turn_usage(
        &studio,
        "producer",
        "agy",
        &home,
        "/home/user/repo",
        SESSION,
        "fallback",
        4_000,
    ));
    assert_eq!(
        stream_usage_file(&usage_path(&studio, "producer"), None)
            .unwrap()
            .len(),
        1
    );

    // The next planner row flushes; a second stop for the same turn updates
    // the one record to the full turn instead of appending a duplicate.
    write_rows(
        &home,
        &[
            user_input(0),
            first,
            planner(2, "2026-01-02T03:04:06Z", "model-a", 30, 5, 2),
        ],
    );
    assert!(append_turn_usage(
        &studio,
        "producer",
        "agy",
        &home,
        "/home/user/repo",
        SESSION,
        "fallback",
        4_500,
    ));
    let written = fs::read_to_string(usage_path(&studio, "producer")).unwrap();
    assert_eq!(written.lines().count(), 1, "{written}");
    let value: Value = serde_json::from_str(written.trim()).unwrap();
    assert_eq!(value["input_tokens"], 130);
    assert_eq!(value["output_tokens"], 25);
}

#[test]
fn agy_iso_timestamps_convert_to_epoch_millis() {
    assert_eq!(iso_to_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(iso_to_ms("1970-01-01T00:00:01Z"), Some(1_000));
    assert_eq!(iso_to_ms("2000-01-01T00:00:00Z"), Some(946_684_800_000));
    assert_eq!(iso_to_ms("2026-01-02T03:04:05Z"), Some(1_767_323_045_000));
    assert_eq!(
        iso_to_ms("2026-01-02T03:04:05.250Z"),
        Some(1_767_323_045_250)
    );
    assert_eq!(iso_to_ms("2026-01-02T03:04:05"), None);
    assert_eq!(iso_to_ms("not-a-time"), None);
    assert_eq!(iso_to_ms("2026-13-02T03:04:05Z"), None);
}

#[test]
fn usage_stream_accepts_legacy_omitted_and_skips_malformed_llm_calls() {
    let tmp = TestDir::new("usage-llm-calls-stream");
    let path = usage_path(tmp.path(), "producer");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines = [
        json!({
            "ts_ms": 1_000,
            "session": "s1",
            "model": "m1",
            "input_tokens": 10,
            "output_tokens": 2
        })
        .to_string(),
        json!({
            "ts_ms": 2_000,
            "session": "s2",
            "model": "m1",
            "input_tokens": 10,
            "output_tokens": 2,
            "llm_calls": "two"
        })
        .to_string(),
        json!({
            "ts_ms": 3_000,
            "session": "s3",
            "model": "m1",
            "input_tokens": 10,
            "output_tokens": 2,
            "llm_calls": Value::Null
        })
        .to_string(),
        json!({
            "ts_ms": 4_000,
            "session": "s4",
            "model": "m1",
            "input_tokens": 10,
            "output_tokens": 2,
            "llm_calls": 3
        })
        .to_string(),
    ];
    fs::write(&path, lines.join("\n") + "\n").unwrap();

    let records = stream_usage_file(&path, None).unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].session, "s1");
    assert_eq!(records[0].llm_calls, None);
    assert_eq!(records[1].session, "s3");
    assert_eq!(records[1].llm_calls, None);
    assert_eq!(records[2].session, "s4");
    assert_eq!(records[2].llm_calls, Some(3));
}

#[test]
fn runner_readers_report_llm_calls_when_turn_complete() {
    let tmp = TestDir::new("usage-runner-llm-calls");
    let cwd = "/home/user/repo";

    // Devin: 2 agent steps with metrics after user step.
    let devin_home = tmp.path().join("devin");
    let devin_path = devin_home
        .join(".local/share/devin/cli/transcripts")
        .join("sess-devin.json");
    fs::create_dir_all(devin_path.parent().unwrap()).unwrap();
    fs::write(
        &devin_path,
        json!({
            "steps": [
                {"source": "user"},
                {"source": "agent"},
                {"source": "agent", "model_name": "m-d", "metrics": {"prompt_tokens": 50, "completion_tokens": 10, "cached_tokens": 5}},
                {"source": "agent", "model_name": "m-d", "metrics": {"prompt_tokens": 30, "completion_tokens": 5}}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let devin = read_turn_usage("devin", &devin_home, cwd, "sess-devin", "fallback").unwrap();
    assert_eq!(devin.llm_calls, Some(2));
    assert_eq!(devin.input_tokens, 75);
    assert_eq!(devin.output_tokens, 15);

    // Command Code: 2 assistant usage lines after user prompt.
    let cmd_home = tmp.path().join("cmd");
    let cmd_path = cmd_home
        .join(".commandcode/projects")
        .join(crate::runners::cmd::slug(cwd))
        .join("sess-cmd.jsonl");
    fs::create_dir_all(cmd_path.parent().unwrap()).unwrap();
    fs::write(
        &cmd_path,
        [
            json!({"message": {"role": "user", "content": "go"}}).to_string(),
            json!({"message": {"role": "assistant"}, "model": "m-c", "usage": {"inputTokens": 40, "outputTokens": 8, "cacheReadTokens": 10, "cacheWriteTokens": 0}}).to_string(),
            json!({"message": {"role": "assistant"}, "model": "m-c", "usage": {"inputTokens": 20, "outputTokens": 4, "cacheReadTokens": 0, "cacheWriteTokens": 0}}).to_string(),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let cmd = read_turn_usage("cmd", &cmd_home, cwd, "sess-cmd", "fallback").unwrap();
    assert_eq!(cmd.llm_calls, Some(2));
    assert_eq!(cmd.input_tokens, 50);
    assert_eq!(cmd.output_tokens, 12);

    // Claude: duplicate rows sharing message.id dedupe to 2 distinct LLM calls.
    let claude_home = tmp.path().join("claude");
    let claude_path = claude_home
        .join(".claude/projects")
        .join(cwd.replace(['/', '.'], "-"))
        .join("sess-claude.jsonl");
    fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
    fs::write(
        &claude_path,
        [
            json!({"message": {"role": "user", "content": "go"}}).to_string(),
            json!({"message": {"role": "assistant", "id": "msg-1", "model": "m-cl", "usage": {"input_tokens": 10, "output_tokens": 1, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}}).to_string(),
            json!({"message": {"role": "assistant", "id": "msg-1", "model": "m-cl", "usage": {"input_tokens": 15, "output_tokens": 3, "cache_read_input_tokens": 2, "cache_creation_input_tokens": 0}}}).to_string(),
            json!({"message": {"role": "assistant", "id": "msg-2", "model": "m-cl", "usage": {"input_tokens": 25, "output_tokens": 5, "cache_read_input_tokens": 1, "cache_creation_input_tokens": 0}}}).to_string(),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let claude = read_turn_usage("claude", &claude_home, cwd, "sess-claude", "fallback").unwrap();
    assert_eq!(claude.llm_calls, Some(2));
    assert_eq!(claude.input_tokens, 40);
    assert_eq!(claude.output_tokens, 8);

    // Codex: 2 token_usage_record lines after task_started.
    let codex_home = tmp.path().join("codex");
    let codex_path = codex_home.join(".codex/sessions/2026/01/02/rollout-1.jsonl");
    fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
    fs::write(
        &codex_path,
        [
            json!({"type": "session_meta", "payload": {"id": "sess-codex"}}).to_string(),
            json!({"type": "event_msg", "payload": {"type": "task_started"}}).to_string(),
            json!({"type": "turn_context", "payload": {"model": "m-cx"}}).to_string(),
            json!({"type": "token_usage_record", "payload": {"usage": {"input_tokens": 30, "output_tokens": 6, "cached_input_tokens": 5}}}).to_string(),
            json!({"type": "token_usage_record", "payload": {"usage": {"input_tokens": 20, "output_tokens": 4, "cached_input_tokens": 0}}}).to_string(),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let codex = read_turn_usage("codex", &codex_home, cwd, "sess-codex", "fallback").unwrap();
    assert_eq!(codex.llm_calls, Some(2));
    assert_eq!(codex.input_tokens, 45);
    assert_eq!(codex.output_tokens, 10);

    // Incomplete or zero-row turns must still return None.
    fs::write(
        &devin_path,
        json!({"steps": [{"source": "user"}, {"source": "agent", "metrics": {"prompt_tokens": 10}}]}).to_string(),
    )
    .unwrap();
    assert!(read_turn_usage("devin", &devin_home, cwd, "sess-devin", "fallback").is_none());
    fs::write(
        &devin_path,
        json!({"steps": [{"source": "user"}]}).to_string(),
    )
    .unwrap();
    assert!(read_turn_usage("devin", &devin_home, cwd, "sess-devin", "fallback").is_none());
}
