//! Tests for stage-managed idle context rotation and rework fresh-session resets.

use std::fs;
use std::path::Path;

use backlot_model::event::{Event, EventKind, LEDGER_VERSION};
use backlot_model::summary::Work;
use backlot_model::{EventBy, testkit};
use serde_json::json;

use crate::reconcile::context_rotate;
use crate::test_support::TestDir;
use crate::usage_pi::pi_sessions_dir;
use crate::usage_readers::usage_path;

fn evt(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}

fn started(seq: u64, ts_ms: u64, role: &str, runner: &str, session: &str) -> Event {
    let mut actor = testkit::actor("a");
    actor.runner = runner.into();
    actor.model = "model-a".into();
    evt(
        seq,
        ts_ms,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-{role}")),
            actor: Some(actor),
            session_id: Some(session.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn write_ledger(dir: &Path, events: &[Event]) {
    fs::create_dir_all(dir).unwrap();
    let body: String = events
        .iter()
        .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
        .collect();
    fs::write(dir.join("events.jsonl"), body).unwrap();
}

fn write_usage(dir: &Path, role: &str, session: &str, ts_ms: u64, mean_ctx: u64, calls: u64) {
    let path = usage_path(dir, role);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let line = json!({
        "ts_ms": ts_ms,
        "session": session,
        "model": "model-a",
        "input_tokens": mean_ctx * calls / 10,
        "output_tokens": 500,
        "cache_read_tokens": mean_ctx * calls * 9 / 10,
        "llm_calls": calls,
    });
    fs::write(path, format!("{line}\n")).unwrap();
}

#[tokio::test]
async fn idle_non_compacting_fixed_role_rotates_past_limit_and_native_compact_skips() {
    let tmp = TestDir::new("ctx-rotate-fixed");
    let dir = tmp.path().join("studio");
    let events = vec![
        evt(1, 1_000, "user", testkit::studio_kind()),
        started(2, 2_000, "director", "devin", "s-dir"),
        started(3, 2_100, "producer", "agy", "s-prod"),
    ];
    write_ledger(&dir, &events);
    write_usage(&dir, "director", "s-dir", 5_000, 195_000, 10);
    write_usage(&dir, "producer", "s-prod", 5_000, 260_000, 10);

    let stage = crate::daemon_tests::stage().await;
    stage
        .work
        .borrow_mut()
        .insert(("acme".into(), "director".into()), Work::Waiting);
    stage
        .work
        .borrow_mut()
        .insert(("acme".into(), "producer".into()), Work::Waiting);

    let state = crate::store::load_state(&dir).unwrap();
    assert!(context_rotate::pass(&stage, "acme", &dir, &state, 10_000).unwrap());

    let after = crate::store::load_state(&dir).unwrap();
    let dir_req = after.roles["director"]
        .restart
        .as_ref()
        .expect("bloated devin director should get fresh restart");
    assert!(dir_req.fresh);
    assert!(
        dir_req
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("context rotation")
    );
    assert!(
        after.roles["producer"].restart.is_none(),
        "agy supports native compaction so stage should not force-rotate it"
    );

    // Second pass while restart is pending is a no-op.
    assert!(!context_rotate::pass(&stage, "acme", &dir, &after, 11_000).unwrap());
}

#[tokio::test]
async fn working_or_mail_pending_fixed_role_does_not_rotate() {
    let tmp = TestDir::new("ctx-rotate-guards");
    let dir = tmp.path().join("studio");
    let events = vec![
        evt(1, 1_000, "user", testkit::studio_kind()),
        started(2, 2_000, "director", "devin", "s-dir"),
        evt(
            3,
            3_000,
            "producer",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/3-note.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    ];
    write_ledger(&dir, &events);
    write_usage(&dir, "director", "s-dir", 5_000, 220_000, 5);

    let stage = crate::daemon_tests::stage().await;
    stage
        .work
        .borrow_mut()
        .insert(("acme".into(), "director".into()), Work::Waiting);
    let state = crate::store::load_state(&dir).unwrap();
    assert!(
        !context_rotate::pass(&stage, "acme", &dir, &state, 10_000).unwrap(),
        "pending mail must block idle rotation"
    );
}

#[tokio::test]
async fn repeated_rework_actor_gets_fresh_session_reset_before_delivery3() {
    let tmp = TestDir::new("ctx-rotate-rework");
    let dir = tmp.path().join("studio");
    let events = vec![
        evt(1, 1_000, "user", testkit::studio_kind()),
        evt(2, 1_500, "director", testkit::task_created("t1", "code", 1)),
        evt(3, 1_600, "director", testkit::cast("t1", "actor-a", "a")),
        started(4, 2_000, "actor-t1-c1", "pi", "sess-pi-1"),
        evt(
            5,
            4_000,
            "actor-t1-c1",
            testkit::delivered("t1", 1, "c1", 1),
        ),
        evt(
            6,
            4_500,
            "director",
            testkit::reviewed(
                "t1",
                1,
                backlot_model::event::Verdict::ChangesRequested,
                vec![],
            ),
        ),
        evt(
            7,
            6_000,
            "actor-t1-c1",
            testkit::delivered("t1", 2, "c2", 1),
        ),
        evt(
            8,
            6_500,
            "director",
            testkit::reviewed(
                "t1",
                2,
                backlot_model::event::Verdict::ChangesRequested,
                vec![],
            ),
        ),
        evt(
            9,
            6_600,
            "stage",
            EventKind::MessageQueued {
                to: "actor-t1-c1".into(),
                file: Some("messages/8-rework.md".into()),
                purpose: None,
                source_seq: Some(8),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    ];
    write_ledger(&dir, &events);

    // Put bloated context directly in pi-sessions to also verify pi fallback reading.
    let sdir = pi_sessions_dir(&dir, "actor-t1-c1");
    fs::create_dir_all(&sdir).unwrap();
    fs::write(
        sdir.join("2026-12-14T00-00-00-000Z_sess-pi-1.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type": "session", "version": 3, "id": "sess-pi-1"}),
            json!({"type": "message", "timestamp": "2026-12-14T00:01:00.000Z", "message": {"role": "assistant", "model": "deepseek-v4.1-flash-eco", "usage": {"input": 50000, "output": 1000, "cacheRead": 200000, "cacheWrite": 0}}}),
        ),
    )
    .unwrap();

    let stage = crate::daemon_tests::stage().await;
    stage
        .work
        .borrow_mut()
        .insert(("acme".into(), "actor-t1-c1".into()), Work::Waiting);

    let state = crate::store::load_state(&dir).unwrap();
    assert!(context_rotate::pass(&stage, "acme", &dir, &state, 10_000).unwrap());

    let after = crate::store::load_state(&dir).unwrap();
    let req = after.roles["actor-t1-c1"]
        .restart
        .as_ref()
        .expect("bloated d3 rework actor should get fresh reset");
    assert!(req.fresh);
    assert!(
        req.reason
            .as_deref()
            .unwrap_or("")
            .contains("rework context reset (d3")
    );
}
