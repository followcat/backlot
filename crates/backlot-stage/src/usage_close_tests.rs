//! Close/exit observational usage capture tests (AD-82).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::{Event, EventKind, LEDGER_VERSION};
use backlot_model::metrics::{
    MetricsInput, RoleUsageLine, StudioEventsInput, compute_metrics_with_signals,
};
use backlot_model::state::StudioState;
use backlot_model::{EventBy, testkit};

use crate::daemon::Stage;
use crate::reconcile::Action;
use crate::test_support::TestDir;
use crate::usage_readers::UsageRecord;

fn evt(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}

fn started(seq: u64, ts_ms: u64, role: &str, runner: &str, session: Option<&str>) -> Event {
    let mut actor = testkit::actor("a");
    actor.runner = runner.into();
    actor.model = "model-a".into();
    evt(
        seq,
        ts_ms,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: None,
            actor: Some(actor),
            session_id: session.map(str::to_string),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn closed(seq: u64, ts_ms: u64, role: &str) -> Event {
    evt(
        seq,
        ts_ms,
        "stage",
        EventKind::RoleClosed {
            role: role.into(),
            reason: Some("verdict given".into()),
        },
    )
}

fn state_of(events: &[Event]) -> StudioState {
    backlot_model::state::replay(events)
}

fn ledger(dir: &Path, events: &[Event]) {
    fs::create_dir_all(dir).unwrap();
    let text: String = events
        .iter()
        .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
        .collect();
    fs::write(dir.join("events.jsonl"), text).unwrap();
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn records(dir: &Path, role: &str) -> Vec<UsageRecord> {
    let text = fs::read_to_string(crate::usage_readers::usage_path(dir, role)).unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
fn agy_path(home: &Path, session: &str) -> PathBuf {
    home.join(".gemini/antigravity-cli/brain")
        .join(session)
        .join(".system_generated/logs/transcript.jsonl")
}

fn write_agy(home: &Path, session: &str, rows: &[(u64, u64)]) {
    let mut text = String::from(
        "{\"type\":\"USER_INPUT\",\"step_index\":0,\"created_at\":\"2026-01-02T03:04:00Z\"}\n",
    );
    for (i, (input, output)) in rows.iter().enumerate() {
        text.push_str(&format!(
            "{{\"type\":\"PLANNER_RESPONSE\",\"step_index\":{},\"created_at\":\"2026-01-02T03:04:{:02}Z\",\"model\":\"model-a\",\"input_tokens\":{},\"output_tokens\":{},\"cache_read_tokens\":1}}\n",
            i + 1, 5 + i, input, output
        ));
    }
    write(&agy_path(home, session), &text);
}

fn write_devin(home: &Path, session: &str) {
    let agent = r#"{"source":"agent","model_name":"model-a","metrics":{"prompt_tokens":100,"completion_tokens":20}}"#;
    write(
        &home.join(format!(".local/share/devin/cli/transcripts/{session}.json")),
        &format!(
            "{{\"session_id\":\"{session}\",\"steps\":[{{\"source\":\"user\",\"content\":\"private\"}},{agent}]}}"
        ),
    );
}

fn append_cmd_turn(home: &Path, cwd: &str, session: &str, input: u64) {
    let path = home
        .join(".commandcode/projects")
        .join(crate::runners::cmd::slug(cwd))
        .join(format!("{session}.jsonl"));
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    text.push_str(&format!(
        "{{\"role\":\"user\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"private\"}}]}}}}\n\
         {{\"role\":\"assistant\",\"model\":\"model-a\",\"message\":{{\"content\":[]}},\
         \"usage\":{{\"inputTokens\":{input},\"outputTokens\":20,\"cacheReadTokens\":7,\"cacheWriteTokens\":3}}}}\n"
    ));
    write(&path, &text);
}

fn sig(ts_ms: u64, session: &str, event: &str) -> String {
    format!("{{\"ts_ms\":{ts_ms},\"session_id\":\"{session}\",\"event\":\"{event}\"}}\n")
}

fn write_signals(dir: &Path, role: &str, lines: &str) {
    write(&crate::signals::signals_path(dir, role), lines);
}

async fn local_stage(home: &Path) -> Stage {
    let mut stage = crate::daemon_tests::stage().await;
    stage
        .env_vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    stage
}
fn usage_records(dir: &Path, role: &str) -> Vec<RoleUsageLine> {
    records(dir, role)
        .into_iter()
        .filter_map(|r| {
            let mut v = serde_json::to_value(r).ok()?;
            v["role"] = role.into();
            serde_json::from_value(v).ok()
        })
        .collect()
}

fn metrics_input(dir: &Path, studio: &str, events: Vec<Event>, roles: &[&str]) -> MetricsInput {
    MetricsInput {
        studios: vec![StudioEventsInput {
            studio: studio.into(),
            events,
            signals: Some(Vec::new()),
            usage: Some(roles.iter().flat_map(|r| usage_records(dir, r)).collect()),
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: BTreeMap::new(),
        since_ms: None,
        now_ms: 10_000,
    }
}
async fn act(stage: &Stage, dir: &Path, action: Action, now_ms: u64) {
    let state = crate::store::load_state(dir).unwrap();
    let mut free = true;
    stage
        .act_at(
            "acme",
            dir,
            &state,
            &action,
            &mut free,
            &BTreeSet::new(),
            now_ms,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn closed_audit_and_supervisor_agy_close_without_stop_and_lose_no_miss() {
    let tmp = TestDir::new("usage-close-metrics");
    let (dir, home) = (tmp.path().join("studio"), tmp.path().join("home"));
    fs::create_dir_all(&dir).unwrap();
    let mut events = vec![
        evt(1, 1_000, "user", testkit::studio_kind()),
        evt(
            2,
            2_000,
            "director",
            testkit::task_created("t9", "audit", 1),
        ),
        started(3, 3_000, "actor-t9-c1", "agy", Some("s-audit")),
        started(4, 4_000, "supervisor", "agy", Some("s-sup")),
    ];
    write_agy(&home, "s-audit", &[(100, 20), (30, 5)]);
    write_agy(&home, "s-sup", &[(70, 9)]);
    // agy emits `UserPromptSubmit` ~4 ms after intermediate Stops; a one-shot
    // audit/supervisor closes before the final Stop settles on disk.
    write_signals(
        &dir,
        "actor-t9-c1",
        &sig(3_500, "s-audit", "UserPromptSubmit"),
    );
    write_signals(&dir, "supervisor", &sig(4_500, "s-sup", "UserPromptSubmit"));
    let stage = local_stage(&home).await;
    let live = state_of(&events);
    assert!(stage.flush_role_usage("acme-shop", &dir, &live, "actor-t9-c1", 5_000));
    assert!(stage.flush_role_usage("acme-shop", &dir, &live, "supervisor", 6_000));
    events.push(closed(5, 5_000, "actor-t9-c1"));
    events.push(closed(6, 6_000, "supervisor"));
    let input = metrics_input(&dir, "acme-shop", events, &["actor-t9-c1", "supervisor"]);
    let tokens = compute_metrics_with_signals(&input, &BTreeMap::new(), &BTreeMap::new()).studios
        [0]
    .tokens
    .clone()
    .expect("usage is available");
    assert_eq!(tokens.audit_actor.roles_missing, 0, "audit +miss");
    assert!(
        tokens.audit_actor.total_tokens.unwrap_or(0) > 0,
        "audit tok"
    );
    assert_eq!(tokens.supervisor.roles_missing, 0, "supervisor +miss");
    assert!(
        tokens.supervisor.total_tokens.unwrap_or(0) > 0,
        "supervisor tok"
    );
}

#[tokio::test]
async fn agy_close_upgrades_partial_and_recovers_a_post_launch_session() {
    let tmp = TestDir::new("usage-close-agy");
    let (dir, home) = (tmp.path().join("studio"), tmp.path().join("home"));
    write_agy(&home, "s-new", &[(20, 2)]);
    write_agy(&home, "s-old", &[(10, 1)]);
    let stage = local_stage(&home).await;
    // A partial mid-turn capture is replaced atomically on close.
    let partial = state_of(&[started(1, 3_000, "producer", "agy", Some("s-new"))]);
    assert!(stage.flush_role_usage("acme", &dir, &partial, "producer", 5_000));
    write_agy(&home, "s-new", &[(20, 2), (5, 1)]);
    assert!(stage.flush_role_usage("acme", &dir, &partial, "producer", 6_000));
    let rows = records(&dir, "producer");
    assert_eq!(rows.len(), 1, "the partial row must be replaced");
    assert_eq!(rows[0].input_tokens, 25);
    // `PostLaunch` lost the `RoleSession` race: read the newest session from
    // the signals, guarded by this role's start (no cross-consult bleed).
    let mut lines = sig(1_000, "s-old", "UserPromptSubmit");
    lines.push_str(&sig(6_000, "s-new", "UserPromptSubmit"));
    write_signals(&dir, "supervisor", &lines);
    let launch = state_of(&[started(2, 5_000, "supervisor", "agy", None)]);
    assert!(stage.flush_role_usage("acme", &dir, &launch, "supervisor", 7_000));
    assert_eq!(records(&dir, "supervisor")[0].session, "s-new");
    let remote = state_of(&[
        evt(4, 0, "user", testkit::studio_on_machine("host-a")),
        started(5, 3_000, "writer", "agy", Some("s-old")),
    ]);
    assert!(!stage.flush_role_usage("acme", &dir, &remote, "writer", 13_000));
    assert!(records(&dir, "writer").is_empty());
}

#[tokio::test]
async fn cmd_stop_mid_turn_and_lost_then_close_capture_once() {
    let tmp = TestDir::new("usage-close-nonagy");
    let (dir, home) = (tmp.path().join("studio"), tmp.path().join("home"));
    let cwd = "/home/user/acme-shop";
    append_cmd_turn(&home, cwd, "s-cmd", 100);
    write_devin(&home, "s-w");
    let stage = local_stage(&home).await;
    stage
        .role_cwd
        .borrow_mut()
        .insert(("acme".into(), "director".into()), cwd.into());
    let state = state_of(&[started(1, 3_000, "director", "cmd", Some("s-cmd"))]);
    // Polling already captured the Stop turn; the close must not add it again.
    write_signals(
        &dir,
        "director",
        &(sig(3_000, "s-cmd", "UserPromptSubmit") + &sig(4_000, "s-cmd", "Stop")),
    );
    write(
        &crate::usage_readers::usage_path(&dir, "director"),
        "{\"ts_ms\":4000,\"session\":\"s-cmd\",\"model\":\"model-a\",\
         \"input_tokens\":93,\"output_tokens\":20,\"cache_read_tokens\":7,\"cache_write_tokens\":3}\n",
    );
    assert!(stage.flush_role_usage("acme", &dir, &state, "director", 5_000));
    assert_eq!(records(&dir, "director").len(), 1);
    // An un-stopped second turn anchors at its prompt and captures once.
    append_cmd_turn(&home, cwd, "s-cmd", 200);
    write_signals(
        &dir,
        "director",
        &(sig(3_000, "s-cmd", "UserPromptSubmit")
            + &sig(4_000, "s-cmd", "Stop")
            + &sig(9_000, "s-cmd", "UserPromptSubmit")),
    );
    assert!(stage.flush_role_usage("acme", &dir, &state, "director", 9_500));
    assert!(stage.flush_role_usage("acme", &dir, &state, "director", 9_700));
    let rows = records(&dir, "director");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].ts_ms, 9_000);
    // A hookless devin turn captured on loss is not captured again on close.
    let live = state_of(&[started(2, 3_000, "writer", "devin", Some("s-w"))]);
    assert!(stage.flush_role_usage("acme", &dir, &live, "writer", 8_000));
    let lost = state_of(&[
        started(2, 3_000, "writer", "devin", Some("s-w")),
        evt(
            3,
            8_000,
            "stage",
            EventKind::RoleLost {
                role: "writer".into(),
                reason: Some("gone".into()),
            },
        ),
    ]);
    assert!(stage.flush_role_usage("acme", &dir, &lost, "writer", 9_000));
    assert_eq!(records(&dir, "writer").len(), 1);
}

#[tokio::test]
async fn actions_flush_usage_and_broken_transcripts_never_block_close() {
    let tmp = TestDir::new("usage-close-actions");
    let (dir, home) = (tmp.path().join("studio"), tmp.path().join("home"));
    ledger(
        &dir,
        &[
            evt(1, 1_000, "user", testkit::studio_kind()),
            started(2, 3_000, "writer", "devin", Some("s-w")),
            started(3, 3_000, "director", "devin", Some("s-d")),
            started(4, 3_000, "producer", "agy", Some("s-broken")),
            started(5, 3_000, "supervisor", "agy", Some("s-missing")),
            evt(
                6,
                4_000,
                "stage",
                EventKind::RoleLost {
                    role: "director".into(),
                    reason: Some("gone".into()),
                },
            ),
        ],
    );
    write_devin(&home, "s-w");
    write_devin(&home, "s-d");
    write(&agy_path(&home, "s-broken"), "{not json\n");
    let stage = local_stage(&home).await;
    act(
        &stage,
        &dir,
        Action::Lost {
            role: "writer".into(),
            reason: "gone".into(),
        },
        8_000,
    )
    .await;
    act(
        &stage,
        &dir,
        Action::Close {
            role: "director".into(),
            reason: "no longer desired".into(),
        },
        9_000,
    )
    .await;
    for role in ["producer", "supervisor"] {
        act(
            &stage,
            &dir,
            Action::Stop {
                role: role.into(),
                terminal: format!("bl-acme-{role}"),
                address: "t1".into(),
                close: true,
                reason: "verdict given".into(),
            },
            5_000,
        )
        .await;
    }
    let state = crate::store::load_state(&dir).unwrap();
    assert!(!state.roles["writer"].live);
    for role in ["director", "producer", "supervisor"] {
        assert!(state.roles[role].closed, "{role} must close");
    }
    assert_eq!(records(&dir, "writer")[0].ts_ms, 8_000);
    assert_eq!(records(&dir, "director")[0].ts_ms, 9_000);
    assert!(records(&dir, "producer").is_empty());
    assert!(records(&dir, "supervisor").is_empty());
}

/// M-15 regression:
/// 1) Non-agy transcripts carrying timestamps populate `turn_ts_ms`, so an idle
///    resume (`RoleResumed` without a new turn -> close) never double-counts,
///    while a genuine new turn with a newer timestamp still records.
/// 2) Timestamp-less transcripts (e.g. `devin` without timestamps) also avoid
///    double-counting across an idle resume.
/// 3) When `role_cwd` has no entry, `flush_role_usage` falls back to `sig.cwd`
///    and then to `workareas::role_dir`.
#[tokio::test]
async fn idle_resume_does_not_double_count_and_cwd_falls_back() {
    let tmp = TestDir::new("usage-close-m15");
    let (dir, home) = (tmp.path().join("studio"), tmp.path().join("home"));
    fs::create_dir_all(&dir).unwrap();
    let stage = local_stage(&home).await;

    // 1. Timestamped Claude transcript with empty `role_cwd` -> falls back to
    //    `workareas::role_dir` (no_git=true => cfg.repo) and populates `turn_ts_ms`.
    let mut created = testkit::studio_kind();
    let repo_dir = tmp.path().join("repo-root");
    fs::create_dir_all(&repo_dir).unwrap();
    if let EventKind::StudioCreated { repo, no_git, .. } = &mut created {
        *repo = repo_dir.to_string_lossy().into_owned();
        *no_git = true;
    }
    let cwd = repo_dir.to_string_lossy().into_owned();
    let claude_slug = cwd.replace(['/', '.'], "-");
    let claude_path = home
        .join(".claude/projects")
        .join(&claude_slug)
        .join("s-claude.jsonl");
    let turn1 = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2026-01-02T03:04:00Z\",\"message\":{\"role\":\"user\",\"content\":\"first\"}}\n",
        "{\"type\":\"assistant\",\"timestamp\":\"2026-01-02T03:04:05Z\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"model\":\"model-a\",\"content\":[],\"usage\":{\"input_tokens\":50,\"output_tokens\":10,\"cache_read_input_tokens\":2,\"cache_creation_input_tokens\":1}}}\n"
    );
    write(&claude_path, turn1);

    let mut claude_actor = testkit::actor("a");
    claude_actor.runner = "claude".into();
    claude_actor.model = "model-a".into();
    let live_t1 = state_of(&[
        evt(1, 1_000, "user", created.clone()),
        started(2, 3_000, "producer", "claude", Some("s-claude")),
    ]);
    // Notice `stage.role_cwd` is empty — must still locate transcript via workareas::role_dir.
    assert!(stage.flush_role_usage("acme", &dir, &live_t1, "producer", 8_000));
    let rows = records(&dir, "producer");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].ts_ms,
        crate::usage_agy::iso_to_ms("2026-01-02T03:04:05Z").unwrap()
    );

    // Unpark (`RoleResumed`) without a new turn, then park/flush again -> still 1 record!
    let resumed_idle = state_of(&[
        evt(1, 1_000, "user", created.clone()),
        started(2, 3_000, "producer", "claude", Some("s-claude")),
        closed(3, 8_000, "producer"),
        evt(
            4,
            20_000,
            "stage",
            EventKind::RoleResumed {
                role: "producer".into(),
                terminal: None,
                actor: Some(claude_actor.clone()),
                session_id: Some("s-claude".into()),
                reason: Some("parked".into()),
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
                conversation_db_bytes: None,
            },
        ),
    ]);
    assert!(stage.flush_role_usage("acme", &dir, &resumed_idle, "producer", 30_000));
    assert_eq!(
        records(&dir, "producer").len(),
        1,
        "idle resume must not double-count turn 1"
    );

    // Now a genuine Turn 2 arrives with a newer timestamp -> records a 2nd row.
    let turn2 = format!(
        "{turn1}\
         {{\"type\":\"user\",\"timestamp\":\"2026-01-02T03:06:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"second\"}}}}\n\
         {{\"type\":\"assistant\",\"timestamp\":\"2026-01-02T03:06:05Z\",\"message\":{{\"id\":\"m2\",\"role\":\"assistant\",\"model\":\"model-a\",\"content\":[],\"usage\":{{\"input_tokens\":60,\"output_tokens\":12,\"cache_read_input_tokens\":3,\"cache_creation_input_tokens\":1}}}}}}\n"
    );
    write(&claude_path, &turn2);
    assert!(stage.flush_role_usage("acme", &dir, &resumed_idle, "producer", 40_000));
    assert_eq!(records(&dir, "producer").len(), 2);

    // 2. Timestamp-less devin transcript: idle resume also avoids double-counting.
    write_devin(&home, "s-devin-idle");
    let mut devin_actor = testkit::actor("a");
    devin_actor.runner = "devin".into();
    devin_actor.model = "model-a".into();
    let devin_t1 = state_of(&[
        evt(1, 1_000, "user", created.clone()),
        started(2, 3_000, "writer", "devin", Some("s-devin-idle")),
    ]);
    assert!(stage.flush_role_usage("acme", &dir, &devin_t1, "writer", 8_000));
    assert_eq!(records(&dir, "writer").len(), 1);
    let devin_resumed = state_of(&[
        evt(1, 1_000, "user", created),
        started(2, 3_000, "writer", "devin", Some("s-devin-idle")),
        closed(3, 8_000, "writer"),
        evt(
            4,
            20_000,
            "stage",
            EventKind::RoleResumed {
                role: "writer".into(),
                terminal: None,
                actor: Some(devin_actor),
                session_id: Some("s-devin-idle".into()),
                reason: Some("parked".into()),
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
                conversation_db_bytes: None,
            },
        ),
    ]);
    assert!(stage.flush_role_usage("acme", &dir, &devin_resumed, "writer", 30_000));
    assert_eq!(
        records(&dir, "writer").len(),
        1,
        "timestamp-less idle resume must not double-count"
    );

    // 3. `sig.cwd` fallback works for `cmd` even when `role_cwd` is empty.
    let sig_cwd = "/home/user/sig-cwd-repo";
    append_cmd_turn(&home, sig_cwd, "s-cmd-sig", 120);
    write_signals(
        &dir,
        "director",
        &format!(
            "{{\"ts_ms\":4000,\"session_id\":\"s-cmd-sig\",\"event\":\"Stop\",\"cwd\":\"{sig_cwd}\"}}\n"
        ),
    );
    let cmd_state = state_of(&[started(1, 3_000, "director", "cmd", Some("s-cmd-sig"))]);
    assert!(stage.flush_role_usage("acme", &dir, &cmd_state, "director", 5_000));
    assert_eq!(records(&dir, "director").len(), 1);
}
