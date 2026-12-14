//! Neutral fixture tests for `pi` session usage capture and metrics fallback.

use std::fs;
use std::path::Path;

use backlot_model::event::{Event, EventKind, LEDGER_VERSION};
use backlot_model::{EventBy, testkit};
use serde_json::{Value, json};

use crate::args::Common;
use crate::cli::Env;
use crate::test_support::TestDir;
use crate::usage_pi::{
    pi_sessions_dir, read_role_pi_records, session_stamp, sync_pi_session_usage,
};
use crate::usage_readers::{stream_usage_file, usage_path};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn jsonl(rows: &[Value]) -> String {
    rows.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn evt(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}

#[test]
fn pi_sync_parses_multi_turn_skips_errors_and_upgrades_idempotently() {
    let tmp = TestDir::new("usage-pi-multi");
    let studio = tmp.path().join("studio");
    let session = "8e9d68e0-5c23-4b88-a7fb-5396051ff4ec";
    let session_file = pi_sessions_dir(&studio, "actor-t1-c1")
        .join(format!("2026-12-11T21-34-01-878Z_{session}.jsonl"));

    let mut rows = vec![
        json!({"type": "session", "version": 3, "id": session, "timestamp": "2026-12-11T21:34:01.878Z", "cwd": "/private/secret/path"}),
        json!({"type": "model_change", "provider": "p", "modelId": "model-p"}),
        json!({"type": "message", "timestamp": "2026-12-11T21:34:02.000Z", "message": {"role": "user", "content": [{"type": "text", "text": "private prompt 1"}]}}),
        json!({"type": "message", "timestamp": "2026-12-11T21:34:04.714Z", "message": {"role": "assistant", "model": "model-p", "stopReason": "toolUse", "content": [{"type": "text", "text": "private thought"}], "usage": {"input": 2500, "output": 70, "cacheRead": 0, "cacheWrite": 0, "reasoning": 10, "totalTokens": 2570}}}),
        json!({"type": "message", "timestamp": "2026-12-11T21:34:05.000Z", "message": {"role": "toolResult", "content": "private tool output"}}),
        // Zero-token aborted/error call should be skipped.
        json!({"type": "message", "timestamp": "2026-12-11T21:34:06.000Z", "message": {"role": "assistant", "model": "model-p", "stopReason": "error", "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0}}}),
        json!({"type": "message", "timestamp": "2026-12-11T21:34:08.500Z", "message": {"role": "assistant", "model": "model-p", "stopReason": "stop", "usage": {"input": 400, "output": 130, "cacheRead": 2048, "cacheWrite": 0, "totalTokens": 2578}}}),
    ];
    write(&session_file, &jsonl(&rows));

    let stamp1 = session_stamp(&studio, "actor-t1-c1", session).unwrap();
    assert!(sync_pi_session_usage(
        &studio,
        "actor-t1-c1",
        session,
        "fallback"
    ));

    let ufile = usage_path(&studio, "actor-t1-c1");
    let raw = fs::read_to_string(&ufile).unwrap();
    assert!(!raw.contains("private"), "must never leak transcript text");
    let recs = stream_usage_file(&ufile, None).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].session, session);
    assert_eq!(recs[0].model, "model-p");
    assert_eq!(recs[0].input_tokens, 2900);
    assert_eq!(recs[0].output_tokens, 200);
    assert_eq!(recs[0].cache_read_tokens, Some(2048));
    assert_eq!(recs[0].cache_write_tokens, Some(0));
    assert_eq!(recs[0].llm_calls, Some(2));
    let turn1_ts = recs[0].ts_ms;

    // Second sync with unchanged file is idempotent.
    assert!(sync_pi_session_usage(
        &studio,
        "actor-t1-c1",
        session,
        "fallback"
    ));
    assert_eq!(stream_usage_file(&ufile, None).unwrap().len(), 1);

    // Append another assistant call to turn 1 AND a second user turn with a model change.
    rows.push(json!({"type": "message", "timestamp": "2026-12-11T21:34:10.000Z", "message": {"role": "assistant", "model": "model-p", "stopReason": "stop", "usage": {"input": 100, "output": 50, "cacheRead": 512, "cacheWrite": 0}}}));
    rows.push(json!({"type": "model_change", "provider": "p", "modelId": "model-q"}));
    rows.push(json!({"type": "message", "timestamp": "2026-12-11T21:35:00.000Z", "message": {"role": "user", "content": "turn 2"}}));
    rows.push(json!({"type": "message", "timestamp": "2026-12-11T21:35:05.000Z", "message": {"role": "assistant", "stopReason": "stop", "usage": {"input": 300, "output": 80, "cacheRead": 1000, "cacheWrite": 64}}}));
    write(&session_file, &jsonl(&rows));

    let stamp2 = session_stamp(&studio, "actor-t1-c1", session).unwrap();
    assert_ne!(stamp1, stamp2);
    assert!(sync_pi_session_usage(
        &studio,
        "actor-t1-c1",
        session,
        "fallback"
    ));

    let recs = stream_usage_file(&ufile, None).unwrap();
    assert_eq!(recs.len(), 2);
    // Turn 1 upgraded in-place on its stable ts_ms.
    assert_eq!(recs[0].ts_ms, turn1_ts);
    assert_eq!(recs[0].input_tokens, 3000);
    assert_eq!(recs[0].output_tokens, 250);
    assert_eq!(recs[0].cache_read_tokens, Some(2560));
    assert_eq!(recs[0].llm_calls, Some(3));
    // Turn 2 picked up model_change and cacheWrite.
    assert_eq!(recs[1].model, "model-q");
    assert_eq!(recs[1].input_tokens, 300);
    assert_eq!(recs[1].output_tokens, 80);
    assert_eq!(recs[1].cache_read_tokens, Some(1000));
    assert_eq!(recs[1].cache_write_tokens, Some(64));
    assert_eq!(recs[1].llm_calls, Some(1));
}

#[test]
fn pi_live_sync_retries_on_truncated_line_while_readonly_recovers_history() {
    let tmp = TestDir::new("usage-pi-partial");
    let studio = tmp.path().join("studio");
    let session = "sess-partial";
    let session_file = pi_sessions_dir(&studio, "actor-t2-c1").join(format!("{session}.jsonl"));
    let body = format!(
        "{}\n{}\n{{\"type\":\"message\",\"trunc",
        json!({"type": "session", "version": 3, "id": session}),
        json!({"type": "message", "timestamp": "2026-12-11T21:34:04.000Z", "message": {"role": "assistant", "model": "model-p", "usage": {"input": 120, "output": 30, "cacheRead": 0, "cacheWrite": 0}}}),
    );
    write(&session_file, &body);

    // Live sync rejects half-written JSON so polling retries once flushed.
    assert!(!sync_pi_session_usage(
        &studio,
        "actor-t2-c1",
        session,
        "fallback"
    ));
    // Read-only metrics scan still recovers the completed turns.
    let hist = read_role_pi_records(&studio, "actor-t2-c1", None, "fallback");
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].input_tokens, 120);
    assert_eq!(hist[0].output_tokens, 30);
}

#[tokio::test]
async fn pi_close_flush_works_without_home_or_signals_and_metrics_fallback_dedupes() {
    let tmp = TestDir::new("usage-pi-close-metrics");
    let base = tmp.path().join("state");
    let studio_dir = base.join("studios/acme");
    let s1 = "11111111-1111-4111-8111-111111111111";
    let s2 = "22222222-2222-4222-8222-222222222222";

    // Role 1: flushed on close by Stage::flush_role_usage (even with no HOME).
    let mut actor = testkit::actor("p");
    actor.runner = "pi".into();
    actor.model = "model-p".into();
    let events = vec![
        evt(1, 1_700_000_000_000, "user", testkit::studio_kind()),
        evt(
            2,
            1_700_000_001_000,
            "director",
            testkit::task_created("t1", "Build", 1),
        ),
        evt(
            3,
            1_700_000_002_000,
            "stage",
            EventKind::RoleStarted {
                role: "actor-t1-c1".into(),
                terminal: None,
                actor: Some(actor.clone()),
                session_id: Some(s1.into()),
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
        evt(
            4,
            1_700_000_010_000,
            "director",
            testkit::task_created("t2", "Historical", 1),
        ),
        evt(
            5,
            1_700_000_011_000,
            "stage",
            EventKind::RoleStarted {
                role: "actor-t2-c1".into(),
                terminal: None,
                actor: Some(actor),
                session_id: Some(s2.into()),
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
    ];
    write(
        &studio_dir.join("events.jsonl"),
        &events
            .iter()
            .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
            .collect::<String>(),
    );

    write(
        &pi_sessions_dir(&studio_dir, "actor-t1-c1")
            .join(format!("2023-11-14T22-13-22-000Z_{s1}.jsonl")),
        &jsonl(&[
            json!({"type": "session", "version": 3, "id": s1}),
            json!({"type": "message", "timestamp": "2023-11-14T22:13:25.000Z", "message": {"role": "assistant", "model": "model-p", "usage": {"input": 500, "output": 100, "cacheRead": 200, "cacheWrite": 0}}}),
        ]),
    );
    // Role 2: historical pi role with NO usage.jsonl on disk.
    write(
        &pi_sessions_dir(&studio_dir, "actor-t2-c1")
            .join(format!("2023-11-14T22-13-31-000Z_{s2}.jsonl")),
        &jsonl(&[
            json!({"type": "session", "version": 3, "id": s2}),
            json!({"type": "message", "timestamp": "2023-11-14T22:13:35.000Z", "message": {"role": "assistant", "usage": {"input": 700, "output": 50, "cacheRead": 300, "cacheWrite": 0}}}),
        ]),
    );

    // Flush role 1 with HOME removed (pi sessions live under the studio dir).
    write(
        &studio_dir.join("roles/actor-t2-c1/pi-signals.jsonl"),
        &jsonl(&[
            json!({"ts_ms": 1_700_000_012_000_u64, "event": "PreToolUse", "decision": "allow", "tool_name": "read_files", "tool_input": {"path": "/tmp/a"}}),
            json!({"ts_ms": 1_700_000_013_000_u64, "event": "PreToolUse", "decision": "allow", "tool_name": "run_commands", "tool_input": {"command": "backlot status --studio acme"}}),
            json!({"ts_ms": 1_700_000_014_000_u64, "event": "PermitAutoAllow", "decision": "allow", "runner": "pi"}),
        ]),
    );
    let mut stage = crate::daemon_tests::stage().await;
    stage.env_vars.remove("HOME");
    let state = backlot_model::state::replay(&events);
    assert!(stage.flush_role_usage(
        "acme",
        &studio_dir,
        &state,
        "actor-t1-c1",
        1_700_000_009_000
    ));
    assert!(usage_path(&studio_dir, "actor-t1-c1").is_file());
    assert!(!usage_path(&studio_dir, "actor-t2-c1").exists());

    // Run `backlot metrics --json`: role 1 is NOT double-counted and role 2 is
    // recovered read-only (using cast fallback model) without writing usage.jsonl.
    let common = Common {
        studio: Some("acme".into()),
        ..Default::default()
    };
    let env = Env {
        vars: std::collections::BTreeMap::new(),
    };
    let json_out = crate::metrics_cli::metrics(&common, &env, &base, true, false, None).unwrap();
    let v: Value = serde_json::from_str(&json_out).unwrap();
    let build = &v["studios"][0]["tokens"]["build_actor"];
    assert_eq!(build["input_tokens"].as_u64(), Some(1200));
    assert_eq!(build["output_tokens"].as_u64(), Some(150));
    assert_eq!(build["cache_read_tokens"].as_u64(), Some(500));
    assert_eq!(build["turns"].as_u64(), Some(2));
    assert_eq!(build["roles_reporting"].as_u64(), Some(2));
    assert_eq!(build["roles_missing"].as_u64(), Some(0));
    let calls = &v["studios"][0]["calls"]["build_actor"];
    assert_eq!(calls["tool_calls"].as_u64(), Some(2));
    let wakes = &v["studios"][0]["wakes"]["by_reason"]["dispatch_build"];
    assert_eq!(wakes["tool_calls"].as_u64(), Some(2));
    assert_eq!(wakes["status_tool_calls"].as_u64(), Some(1));
    assert!(!usage_path(&studio_dir, "actor-t2-c1").exists());
}
