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
            "cache_write_tokens"
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
    // The written rows stream through the generic metrics path unchanged.
    let streamed = stream_usage_file(&usage_path(&studio, "producer"), None).unwrap();
    assert_eq!(streamed.len(), 1);
    assert_eq!(streamed[0].input_tokens, 130);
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
