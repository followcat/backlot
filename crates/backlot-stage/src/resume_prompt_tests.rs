//! A resumed role learns that its prompt changed (0.5.1): every resume
//! renders the role's prompt, compares its hash with the last recorded
//! one, and — when it differs, or none is recorded — queues one notice
//! naming the file, delivered like any message only when the role is
//! idle. An unchanged hash sends nothing, and the hash lands on
//! `role.resumed` so a second resume stays quiet.

use std::path::{Path, PathBuf};

use backlot_model::event::EventKind;
use backlot_model::summary::Work;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::daemon::Stage;
use crate::deliver::{SCREEN_STABLE_MS, Screen, outbox};
use crate::reconcile::{Action, LiveTerminal, Resume, RoleKind, Start};
use crate::store::{self, Pending};
use crate::test_support::TestDir;

const STUDIO: &str = "acme-shop";

fn tmp(label: &str) -> TestDir {
    TestDir::new(&format!("backlot-resume-prompt-{label}"))
}

fn actor(runner: &str) -> backlot_model::event::ActorIdentity {
    backlot_model::event::ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn append(dir: &Path, kind: EventKind) {
    store::append::<(), _>(dir, move |_, _| {
        Ok(Pending {
            event: NewEvent::new(EventBy::role("stage"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

/// A `no_git` studio — every role runs in the bound path, so a launch
/// needs no worktree — under its own state base.
fn studio(base: &Path, runner: &str) -> PathBuf {
    let dir = store::studio_dir(base, STUDIO);
    std::fs::create_dir_all(&dir).unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    append(
        &dir,
        EventKind::StudioCreated {
            studio_kind: None,
            title: STUDIO.into(),
            repo: repo.to_string_lossy().into_owned(),
            members: Vec::new(),
            no_git: true,
            mode: backlot_model::event::StudioMode::Standard,
            roles: Box::new(backlot_model::event::RoleConfigs {
                producer: actor(runner),
                director: actor(runner),
                writer: actor(runner),
                supervisor: None,
            }),
            candidates: Vec::new(),
            rework_cap: 2,
            stall_limit_s: 600,
            nudge_after_s: 180,
            escalate_after_s: 600,
            check_env: Vec::new(),
            checks: Vec::new(),
            task_budget_s: None,
            check_timeout_s: None,
            verify_auto_allow: false,
            readonly_roots: Vec::new(),
            limits: Default::default(),
            max_actors: backlot_model::event::default_max_actors(),
            push: Default::default(),
            design_gate: backlot_model::event::DesignGate::Off,
            machine: None,
            compaction: Default::default(),
            park_after_s: backlot_model::park::default_park_after_s(),
        },
    );
    dir
}

/// A `terminal.run` answering fake core.
const METHODS: &[&str] = &[
    "terminal.run",
    "terminal.kill",
    "terminal.rm",
    "terminal.read",
    "terminal.list",
    "terminal.send",
    "terminal.keys",
    "terminal.set_labels",
];

async fn serve(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write
        .write_all(
            serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": 0,
                "result": {
                    "generation": 1, "version": "fake-core 0.0", "framed": true,
                    "core": { "id": "core-fake-1", "name": "host-a" },
                    "methods": METHODS, "features": [],
                }
            }))
            .unwrap()
            .as_bytes(),
        )
        .await
        .unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let request: Value = serde_json::from_slice(&frame.payload).unwrap();
        let params = request["params"].clone();
        let result = match request["method"].as_str().unwrap_or("") {
            "terminal.run" => json!({
                "address": "t7",
                "name": params["name"],
                "labels": params["labels"],
                "argv": params["argv"],
                "cwd": "/tmp",
                "state": "live",
                "pid": 4242,
                "created_ms": 1_700_000_000_000u64,
                "screen": "ok",
                "cols": 80,
                "rows": 24
            }),
            _ => json!({}),
        };
        let body = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
        write
            .write_all(&Frame::data(0, serde_json::to_vec(&body).unwrap()).encode())
            .await
            .unwrap();
    }
}

async fn stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(serve(core_side));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client);
    // `runner_version` asks the program's `--version`; the fake never
    // answers, so keep the stage from spawning the real binary.
    stage.exec = Box::new(|_| Err("no runner".into()));
    stage
}

/// The start a `restart` resume produces: the producer, resuming a
/// recorded session.
fn resume_start(runner: &str) -> Start {
    Start {
        role: "producer".into(),
        kind: RoleKind::Producer,
        task: None,
        terminal: "bl-acme-shop-producer".into(),
        actor: actor(runner),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: true,
        resume: Some(Resume {
            session: "sess-1".into(),
            reason: "restarted",
        }),
    }
}

async fn act_start(stage: &Stage, dir: &Path, start: Start) -> bool {
    let state = store::load_state(dir).unwrap();
    let mut free = true;
    stage
        .act(
            STUDIO,
            dir,
            &state,
            &Action::Start(start),
            &mut free,
            &std::collections::BTreeSet::new(),
        )
        .await
        .unwrap();
    free
}

fn messages(dir: &Path) -> Vec<backlot_model::state::Message> {
    store::load_state(dir).unwrap().messages
}

/// The single `prompt` notice a resume queued, if any.
fn prompt_notices(dir: &Path) -> Vec<backlot_model::state::Message> {
    messages(dir)
        .into_iter()
        .filter(|m| m.purpose.as_deref() == Some("prompt"))
        .collect()
}

fn notifications(dir: &Path) -> usize {
    prompt_notices(dir).len()
}

#[tokio::test]
async fn a_changed_prompt_on_resume_queues_one_notice_naming_the_file() {
    let base = tmp("changed");
    let dir = studio(&base, "fake");
    // A recorded start with a hash that predates the new prompt.
    append(
        &dir,
        EventKind::RoleStarted {
            role: "producer".into(),
            terminal: Some("bl-acme-shop-producer".into()),
            actor: Some(actor("fake")),
            session_id: Some("sess-1".into()),
            reason: None,
            prompt_hash: Some("old-hash".into()),
            prompt_bytes: None,
            compact_tokens: None,
        },
    );

    let stage = stage().await;
    act_start(&stage, &dir, resume_start("fake")).await;

    let notices = prompt_notices(&dir);
    assert_eq!(notices.len(), 1, "exactly one notice");
    let notice = &notices[0];
    assert_eq!(notice.to, "producer");
    let file = notice.file.as_deref().expect("a notice body file");
    let body = std::fs::read_to_string(dir.join(file)).unwrap();
    assert!(
        body.contains(&format!("backlot {}", env!("CARGO_PKG_VERSION"))),
        "the notice names the version: {body}"
    );
    // It names the absolute path of the rendered prompt file.
    let prompt = dir.join("prompts").join("producer.md");
    assert!(
        body.contains(prompt.to_string_lossy().as_ref()),
        "the notice names the file: {body}"
    );
    assert!(prompt.is_file(), "the file exists with the new content");
    assert!(body.contains("follow it from here on"), "{body}");
    // The resumed record carries the new hash so it never repeats.
    let state = store::load_state(&dir).unwrap();
    let recorded = state.roles["producer"].prompt_hash.clone();
    assert!(recorded.is_some() && recorded.as_deref() != Some("old-hash"));
    // And it is the identity hash a fresh render produces (excluded spans
    // removed), which this fixture has none of.
    let expected =
        crate::prompts::prepare_hashed(&dir, STUDIO, &resume_start("fake"), &state).unwrap();
    assert_eq!(recorded, Some(expected.hash));

    // The queued notice would go out as its own text.
    let out = outbox(&state, &dir);
    let sent = out.iter().find(|o| o.role == "producer").unwrap();
    assert_eq!(sent.text.trim_end(), body.trim_end());
}

#[tokio::test]
async fn a_changed_prompt_on_a_parked_wake_queues_the_notice() {
    let base = tmp("parked-wake");
    let dir = studio(&base, "fake");
    append(
        &dir,
        EventKind::RoleStarted {
            role: "producer".into(),
            terminal: Some("bl-acme-shop-producer".into()),
            actor: Some(actor("fake")),
            session_id: Some("sess-1".into()),
            reason: None,
            prompt_hash: Some("old-hash".into()),
            prompt_bytes: None,
            compact_tokens: None,
        },
    );
    let mut start = resume_start("fake");
    start.resume.as_mut().unwrap().reason = backlot_model::event::PARKED;

    let stage = stage().await;
    act_start(&stage, &dir, start).await;
    let notices = prompt_notices(&dir);
    assert_eq!(
        notices.len(),
        1,
        "a parked wake uses the resume prompt check"
    );
    let state = store::load_state(&dir).unwrap();
    assert!(state.roles["producer"].prompt_hash.is_some());
}

#[tokio::test]
async fn an_unchanged_prompt_on_resume_queues_nothing() {
    let base = tmp("unchanged");
    let dir = studio(&base, "fake");
    let start = resume_start("fake");
    // Render the prompt once, record its hash as the last start, then
    // resume with the very same prompt.
    let state = store::load_state(&dir).unwrap();
    let prepared = crate::prompts::prepare_hashed(&dir, STUDIO, &start, &state).unwrap();
    let hash = prepared.hash;
    append(
        &dir,
        EventKind::RoleStarted {
            role: "producer".into(),
            terminal: Some("bl-acme-shop-producer".into()),
            actor: Some(actor("fake")),
            session_id: Some("sess-1".into()),
            reason: None,
            prompt_hash: Some(hash),
            prompt_bytes: None,
            compact_tokens: None,
        },
    );

    let stage = stage().await;
    act_start(&stage, &dir, start).await;
    assert_eq!(notifications(&dir), 0, "an unchanged hash sends nothing");
}

#[tokio::test]
async fn a_second_resume_with_the_same_prompt_queues_nothing() {
    let base = tmp("twice");
    let dir = studio(&base, "fake");
    let stage = stage().await;

    // First resume: no recorded hash, so the notice goes out once.
    act_start(&stage, &dir, resume_start("fake")).await;
    assert_eq!(notifications(&dir), 1);

    // A second resume renders the same prompt; its hash is now
    // recorded, so nothing more is queued.
    act_start(&stage, &dir, resume_start("fake")).await;
    assert_eq!(notifications(&dir), 1, "the same prompt never repeats");
}

/// An old ledger: a `role.started` with no `prompt_hash` and a
/// `role.resumed` with no new field — the resume still tells the role
/// once, and its own record carries the hash.
#[tokio::test]
async fn an_old_ledger_resumed_once_queues_the_notice() {
    let base = tmp("old");
    let dir = studio(&base, "fake");
    // Replay a pre-field `role.resumed` written by an older backlot:
    // no `prompt_hash` key at all, after the studio created above.
    let mut lines = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    lines.push_str(
        "{\"v\":1,\"seq\":2,\"ts_ms\":2000,\"by\":{\"role\":\"stage\"},\"kind\":\"role.resumed\",\"role\":\"producer\",\"terminal\":\"bl-acme-shop-producer\",\"session_id\":\"sess-1\",\"reason\":\"restarted\"}\n",
    );
    std::fs::write(dir.join("events.jsonl"), lines).unwrap();
    let state = store::load_state(&dir).unwrap();
    assert_eq!(state.roles["producer"].prompt_hash, None);

    let stage = stage().await;
    act_start(&stage, &dir, resume_start("fake")).await;
    assert_eq!(notifications(&dir), 1, "an old ledger still hears once");
}

#[tokio::test]
async fn the_notice_waits_for_an_idle_role() {
    let base = tmp("idle");
    let dir = studio(&base, "fake");
    let stage = stage().await;
    act_start(&stage, &dir, resume_start("fake")).await;
    assert_eq!(notifications(&dir), 1);

    let mut state = store::load_state(&dir).unwrap();
    // The role is `working` — the gate stays shut, nothing is sent.
    let role = state.roles.get_mut("producer").unwrap();
    role.live = true;
    role.since_ms = 0;
    stage
        .work
        .borrow_mut()
        .insert((STUDIO.into(), "producer".into()), Work::Working);
    let live = [LiveTerminal {
        name: crate::reconcile::terminal_name(STUDIO, "producer").unwrap(),
        address: "t7".into(),
        ..Default::default()
    }];
    stage
        .deliver(STUDIO, &dir, &state, &live, 10_000)
        .await
        .unwrap();
    assert!(
        !messages(&dir).iter().any(|m| m.delivered),
        "a working role is never typed over"
    );

    // Idle and stable: the notice goes out.
    stage
        .work
        .borrow_mut()
        .insert((STUDIO.into(), "producer".into()), Work::Waiting);
    stage.screens.borrow_mut().insert(
        (STUDIO.into(), "producer".into()),
        Screen {
            text: "…".into(),
            same_since_ms: 0,
            at_ms: SCREEN_STABLE_MS,
        },
    );
    stage
        .deliver(STUDIO, &dir, &state, &live, 10_000)
        .await
        .unwrap();
    for _ in 0..100 {
        if messages(&dir).iter().any(|m| m.delivered) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stage
        .deliver(STUDIO, &dir, &state, &live, 16_000)
        .await
        .unwrap();
    assert!(
        messages(&dir)
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("prompt"))
            .any(|m| m.delivered),
        "an idle role is told"
    );
}

/// A fresh start renders the prompt and records its hash, but queues no
/// notice; a `--fresh` restart is the same.
#[tokio::test]
async fn a_fresh_start_records_a_hash_with_no_notice() {
    let base = tmp("fresh");
    let dir = studio(&base, "fake");
    let mut start = resume_start("fake");
    start.resume = None;
    let stage = stage().await;
    act_start(&stage, &dir, start).await;
    assert_eq!(notifications(&dir), 0, "a fresh start sends no notice");
    let state = store::load_state(&dir).unwrap();
    assert!(
        state.roles["producer"].prompt_hash.is_some(),
        "the fresh start records its prompt hash"
    );
}

/// The `role.resumed.prompt_hash` field round-trips, and a resume line
/// from an older writer (no field) replays as before.
#[test]
fn role_resumed_prompt_hash_round_trips_and_old_lines_replay() {
    let base = tmp("replay");
    let dir = studio(&base, "fake");
    append(
        &dir,
        EventKind::RoleResumed {
            role: "producer".into(),
            terminal: Some("bl-acme-shop-producer".into()),
            actor: Some(actor("fake")),
            session_id: Some("sess-1".into()),
            reason: Some("restarted".into()),
            prompt_hash: Some("abc123".into()),
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    );
    let state = store::load_state(&dir).unwrap();
    assert_eq!(
        state.roles["producer"].prompt_hash.as_deref(),
        Some("abc123")
    );

    // A raw line with no `prompt_hash` key at all still replays.
    let raw = "{\"v\":1,\"seq\":99,\"ts_ms\":99000,\"by\":{\"role\":\"stage\"},\"kind\":\"role.resumed\",\"role\":\"writer\",\"terminal\":\"bl-acme-shop-writer\",\"session_id\":\"sess-w\",\"reason\":\"reopened\"}\n";
    std::fs::write(dir.join("events.jsonl"), raw).unwrap();
    let state = store::load_state(&dir).unwrap();
    assert_eq!(state.roles["writer"].prompt_hash, None);
    assert_eq!(state.roles["writer"].session_id.as_deref(), Some("sess-w"));
}
