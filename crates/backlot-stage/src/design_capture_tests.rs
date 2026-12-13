//! PR 5 (`design-capture`) stage tests: hook ingestion, taint filtering,
//! fallback hard-gate enforcement (`design next`), and `design_gate = off`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use backlot_model::NewEvent;
use backlot_model::design::{DesignSlot, EntrySource};
use backlot_model::event::{ActorIdentity, EventBy, EventKind};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use hc_proto::terminal::Status;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::cli::{Env, Fail};
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, scratch};
use crate::daemon::Stage;
use crate::hook::{run_io_env, run_io_with_delay};
use crate::reconcile::LiveTerminal;
use crate::sample::Watched;
use crate::signals::signals_path;
use crate::store::{self, Pending};

#[derive(Default)]
pub(super) struct FakeCore {
    pub(super) screen: String,
}

async fn serve(stream: DuplexStream, fake: Arc<Mutex<FakeCore>>) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let _hello = reader.read_line().await.unwrap().unwrap();
    let hi = json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0", "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": ["terminal.read"], "features": [],
        }
    });
    write.write_all(format!("{hi}\n").as_bytes()).await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let req: Value = serde_json::from_slice(&frame.payload).unwrap();
        let res = match req["method"].as_str().unwrap_or("") {
            "terminal.read" => json!({
                "text": fake.lock().unwrap().screen.clone(),
                "complete": true, "how": "screen",
            }),
            other => panic!("unexpected rpc method: {other}"),
        };
        let reply =
            serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": req["id"], "result": res }))
                .unwrap();
        write
            .write_all(&Frame::data(0, reply).encode())
            .await
            .unwrap();
    }
}

pub(super) async fn fake_stage(
    base: &Path,
    env_vars: BTreeMap<String, String>,
) -> (Stage, Arc<Mutex<FakeCore>>) {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    let fake = Arc::new(Mutex::new(FakeCore::default()));
    tokio::spawn(serve(core_side, Arc::clone(&fake)));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut st = Stage::for_test(client);
    st.base = base.to_path_buf();
    st.state_dir = base.to_string_lossy().into_owned();
    st.env_vars = env_vars;
    (st, fake)
}

pub(super) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn actor(runner: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

pub(super) fn run_ok(env: &Env, args: &[&str]) -> String {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    crate::cli_testkit::run_no_role_ancestor(&owned, env)
        .unwrap_or_else(|e| panic!("expected Ok for {args:?}: {e:?}"))
}

pub(super) fn run_refused(env: &Env, args: &[&str]) -> String {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    match crate::cli_testkit::run_no_role_ancestor(&owned, env) {
        Err(Fail::Refused(m)) => m,
        other => panic!("expected Refused for {args:?}, got {other:?}"),
    }
}

pub(super) fn setup_studio(
    gate: &str,
    open_waiting: bool,
    runner: &str,
) -> (Scratch, Env, PathBuf) {
    let (scratch, mut env) = scratch();
    let xdg = scratch.dir.join("xdg");
    fs::create_dir_all(&xdg).unwrap();
    env.vars
        .insert("XDG_CONFIG_HOME".into(), xdg.to_string_lossy().into_owned());
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"{gate}\"\n{CAST_TOML}"),
    );
    run_ok(
        &env,
        &[
            "studio",
            "new",
            "--title",
            "Acme Shop",
            "--repo",
            "/home/user/acme-shop",
            "--cast",
            &cast,
        ],
    );
    let req = fixture(&scratch, "req.md", "# Req\nBuild feature.\n");
    run_ok(
        &env,
        &[
            "req",
            "revise",
            "--as",
            "producer",
            "--file",
            &req,
            "--summary",
            "Initial",
        ],
    );
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some("bl-acme-shop-producer".into()),
                    actor: Some(actor(runner)),
                    session_id: Some("s-prod".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    if open_waiting {
        advance_to_waiting_user(&scratch, &env);
    }
    (scratch, env, dir)
}

pub(super) fn advance_to_waiting_user(scratch: &Scratch, env: &Env) {
    run_ok(env, &["design", "open", "--as", "producer", "--req", "1"]);
    let w = fixture(scratch, "w.md", "Proposal\n");
    let d = fixture(scratch, "d.md", "Buildability\n");
    let p = fixture(scratch, "p.md", "Summary\n");
    run_ok(
        env,
        &[
            "design", "write", "--as", "writer", "--slot", "proposal", "--file", &w,
        ],
    );
    run_ok(
        env,
        &[
            "design",
            "write",
            "--as",
            "director",
            "--slot",
            "buildability",
            "--file",
            &d,
        ],
    );
    run_ok(
        env,
        &[
            "design", "write", "--as", "producer", "--slot", "summary", "--file", &p,
        ],
    );
}

pub(super) fn role_env(base_env: &Env, role: &str) -> Env {
    let mut vars = base_env.vars.clone();
    vars.insert("BACKLOT_ROLE".into(), role.into());
    Env { vars }
}

pub(super) fn run_hook_json(
    runner: Option<&str>,
    sig: &Path,
    env: &Env,
    cwd: &Path,
    payload: Value,
) {
    let body = payload.to_string();
    let mut args = vec!["--file".into(), sig.to_string_lossy().into_owned()];
    let mut out = Vec::new();
    if let Some("agy") = runner {
        args.extend(["--runner".into(), "agy".into()]);
        let (code, done) = run_io_with_delay(
            &args,
            env,
            cwd,
            Duration::from_millis(1500),
            None,
            &mut Cursor::new(body.as_bytes()),
            &mut out,
        );
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        return;
    }
    if let Some(r) = runner {
        args.extend(["--runner".into(), r.into()]);
    }
    let code = run_io_env(
        &args,
        env,
        cwd,
        Duration::from_millis(1500),
        &mut Cursor::new(body.as_bytes()),
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(out.is_empty());
}

fn emit_signal_line(dir: &Path, line: Value) {
    let sig = signals_path(dir, "producer");
    fs::create_dir_all(sig.parent().unwrap()).unwrap();
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&sig)
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

pub(super) fn emit_signal(dir: &Path, ts_ms: u64, event: &str, session_id: &str) {
    emit_signal_line(
        dir,
        json!({"ts_ms": ts_ms, "event": event, "session_id": session_id}),
    );
}

pub(super) fn emit_agy_signal(
    dir: &Path,
    ts_ms: u64,
    event: &str,
    invocation: u64,
    session_id: &str,
) {
    emit_signal_line(
        dir,
        json!({"ts_ms": ts_ms, "event": event, "invocation": invocation, "session_id": session_id}),
    );
}

pub(super) fn term_for(status: Option<&str>) -> LiveTerminal {
    LiveTerminal {
        name: "bl-acme-shop-producer".into(),
        address: "t-prod".into(),
        cwd: "/home/user/acme-shop".into(),
        pid: Some(123),
        status: status.map(|s| Status {
            state: s.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(super) async fn sample_prod(
    st: &Stage,
    dir: &Path,
    tm: &LiveTerminal,
    runner: &str,
    now_ms: u64,
) {
    let state = store::load_state(dir).unwrap();
    let w = Watched {
        dir,
        state: &state,
        role: "producer",
        runner,
        term: tm,
    };
    st.sample_work("acme-shop", &w, now_ms).await.unwrap();
}

#[test]
fn stage_ingests_hook_capture_ignores_taint_and_syncs_doc() {
    let rt = runtime();
    let (scratch, env, dir) = setup_studio("required", true, "claude");
    let (st, fake) = rt.block_on(fake_stage(&scratch.dir, env.vars.clone()));
    let prod_env = role_env(&env, "producer");
    let sig = signals_path(&dir, "producer");
    let tm = term_for(Some("waiting"));
    fake.lock().unwrap().screen = "> \n".into();
    let t0 = 1_700_000_000_000u64;

    emit_signal(&dir, t0, "Stop", "s-prod");
    rt.block_on(sample_prod(&st, &dir, &tm, "claude", t0 + 50));

    // Stage-sent turn (tainted) must NOT record as UserInput.
    st.taint_ask("acme-shop", &store::load_state(&dir).unwrap(), "producer");
    run_hook_json(
        None,
        &sig,
        &prod_env,
        &scratch.files,
        json!({"session_id": "s-prod", "hook_event_name": "UserPromptSubmit", "prompt": "synthetic continue"}),
    );
    rt.block_on(sample_prod(&st, &dir, &tm, "claude", t0 + 1_100));
    let round = &store::load_state(&dir).unwrap().design.unwrap().rounds[0];
    assert!(
        !round
            .entries
            .iter()
            .any(|e| e.slot == DesignSlot::UserInput)
    );

    // Settle back to Waiting, then untainted human prompt lands cleanly via EntrySource::Hook.
    emit_signal(&dir, t0 + 1_500, "Stop", "s-prod");
    rt.block_on(sample_prod(&st, &dir, &tm, "claude", t0 + 2_200));
    run_hook_json(
        None,
        &sig,
        &prod_env,
        &scratch.files,
        json!({"session_id": "s-prod", "hook_event_name": "UserPromptSubmit", "prompt": "Adopt token rotation"}),
    );
    rt.block_on(sample_prod(&st, &dir, &tm, "claude", t0 + 3_300));

    let state = store::load_state(&dir).unwrap();
    let ui: Vec<_> = state.design.as_ref().unwrap().rounds[0]
        .entries
        .iter()
        .filter(|e| e.slot == DesignSlot::UserInput)
        .collect();
    assert_eq!(ui.len(), 1, "{ui:?}");
    assert_eq!(ui[0].source, Some(EntrySource::Hook));
    assert!(
        fs::read_to_string(dir.join(&ui[0].file))
            .unwrap()
            .contains("Adopt token rotation")
    );
    let doc = fs::read_to_string(dir.join("design/v1.md")).unwrap();
    assert!(doc.contains("User input · hook"), "{doc}");
    assert!(doc.contains("Adopt token rotation"), "{doc}");
    run_ok(&env, &["design", "next", "--as", "producer"]);
    assert_eq!(store::load_state(&dir).unwrap().design.unwrap().round, 2);
}

#[test]
fn agy_mid_turn_continuation_neither_writes_pending_note_nor_untaints_mid_turn() {
    let rt = runtime();
    let last_sig_ts = |sig: &Path| -> u64 {
        let text = fs::read_to_string(sig).unwrap();
        let last = text.lines().last().unwrap();
        serde_json::from_str::<Value>(last).unwrap()["ts_ms"]
            .as_u64()
            .unwrap()
    };

    // Part 1: `[design] hook_capture = false` fallback on `agy`.
    let (scratch, env, dir) = setup_studio("required", true, "agy");
    let xdg_cfg = scratch.dir.join("xdg").join("backlot").join("config.toml");
    fs::create_dir_all(xdg_cfg.parent().unwrap()).unwrap();
    fs::write(&xdg_cfg, "[design]\nhook_capture = false\n").unwrap();
    let (st, fake) = rt.block_on(fake_stage(&scratch.dir, env.vars.clone()));
    let prod_env = role_env(&env, "producer");
    let sig = signals_path(&dir, "producer");
    fake.lock().unwrap().screen = "> \n".into();
    let mut tm = term_for(Some("working"));

    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PostToolUse", "toolCall": {"name": "run_command"}}),
    );
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 1));

    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PostInvocation", "invocationNum": 0, "cwd": "/home/user/acme-shop"}),
    );
    tm.status = Some(Status {
        state: "waiting".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 1));

    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PreInvocation", "invocationNum": 1, "lastUserInput": "mid-turn step"}),
    );
    tm.status = Some(Status {
        state: "working".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 2));
    assert!(
        !crate::design_capture::pending_note_path(&dir).exists(),
        "mid-turn agy continuation must not create .pending-user-note.json"
    );

    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PostInvocation", "invocationNum": 0, "cwd": "/home/user/acme-shop"}),
    );
    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}),
    );
    tm.status = Some(Status {
        state: "waiting".into(),
        ..Default::default()
    });
    let stop_ts = last_sig_ts(&sig);
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", stop_ts + 5));
    assert!(!crate::design_capture::pending_note_path(&dir).exists());

    // Fast (< 500ms) genuine human prompt after real Stop marks pending note cleanly.
    std::thread::sleep(Duration::from_millis(2));
    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PreInvocation", "lastUserInput": "Use OAuth2"}),
    );
    tm.status = Some(Status {
        state: "working".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 2));
    assert!(
        crate::design_capture::pending_note_path(&dir).exists(),
        "fast real human reply after Stop must mark .pending-user-note.json"
    );

    // Part 2: tainted `agy` turn must NOT untaint mid-turn on PostInvocation.
    let (scratch, env, dir) = setup_studio("required", true, "agy");
    let (st, fake) = rt.block_on(fake_stage(&scratch.dir, env.vars.clone()));
    let prod_env = role_env(&env, "producer");
    let sig = signals_path(&dir, "producer");
    fake.lock().unwrap().screen = "> \n".into();
    let mut tm = term_for(Some("waiting"));
    let t0 = 1_700_000_000_000u64;

    emit_signal(&dir, t0, "Stop", "s-prod");
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 50));

    st.taint_ask("acme-shop", &store::load_state(&dir).unwrap(), "producer");
    emit_signal(&dir, t0 + 100, "PreToolUse", "s-prod");
    tm.status = Some(Status {
        state: "working".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 110));

    // Mid-turn PostInvocation (+89ms -> poll +1ms) must NOT untaint.
    emit_agy_signal(&dir, t0 + 189, "Stop", 0, "s-prod");
    tm.status = Some(Status {
        state: "waiting".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 190));
    assert!(
        st.design_watch.borrow().get("acme-shop").unwrap().tainted,
        "mid-turn PostInvocation must not clear DesignWatch taint"
    );

    emit_agy_signal(&dir, t0 + 192, "UserPromptSubmit", 1, "s-prod");
    tm.status = Some(Status {
        state: "working".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 195));
    assert!(st.design_watch.borrow().get("acme-shop").unwrap().tainted);
    assert!(!crate::design_capture::pending_note_path(&dir).exists());

    // Real Stop ends the tainted turn and untaints; subsequent human reply captures cleanly.
    emit_agy_signal(&dir, t0 + 250, "Stop", 1, "s-prod");
    emit_signal(&dir, t0 + 254, "Stop", "s-prod");
    tm.status = Some(Status {
        state: "waiting".into(),
        ..Default::default()
    });
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 260));
    assert!(
        !st.design_watch.borrow().get("acme-shop").unwrap().tainted,
        "real Stop must untaint after tainted turn finishes"
    );

    run_hook_json(
        Some("agy"),
        &sig,
        &prod_env,
        &scratch.files,
        json!({"conversationId": "s-prod", "hookEventName": "PreInvocation", "lastUserInput": "Adopt token rotation"}),
    );
    st.work_looked.borrow_mut().clear();
    rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 2));

    let state = store::load_state(&dir).unwrap();
    let ui: Vec<_> = state.design.as_ref().unwrap().rounds[0]
        .entries
        .iter()
        .filter(|e| e.slot == DesignSlot::UserInput)
        .collect();
    assert_eq!(ui.len(), 1, "{ui:?}");
    assert_eq!(ui[0].source, Some(EntrySource::Hook));
    assert!(
        fs::read_to_string(dir.join(&ui[0].file))
            .unwrap()
            .contains("Adopt token rotation")
    );
}

#[test]
fn design_watch_untaints_after_unsettled_post_invocation_without_working_poll() {
    let rt = runtime();
    let last_sig_ts = |sig: &Path| -> u64 {
        let text = fs::read_to_string(sig).unwrap();
        let last = text.lines().last().unwrap();
        serde_json::from_str::<Value>(last).unwrap()["ts_ms"]
            .as_u64()
            .unwrap()
    };
    let t0 = 1_700_000_000_000u64;

    // Cover both real `Stop` settle (998ms PostInvocation + Stop at 1002ms)
    // and legacy Stop-less >500ms settle (600ms PostInvocation, polled at 1000ms then 2000ms).
    for (emit_stop, post_inv_offset, reply) in [
        (true, 998u64, "Human reply after Stop settle"),
        (false, 600u64, "Human reply after legacy settle"),
    ] {
        let (scratch, env, dir) = setup_studio("required", true, "agy");
        let (st, fake) = rt.block_on(fake_stage(&scratch.dir, env.vars.clone()));
        let prod_env = role_env(&env, "producer");
        let sig = signals_path(&dir, "producer");
        fake.lock().unwrap().screen = "> \n".into();
        let tm = term_for(Some("waiting"));

        emit_signal(&dir, t0, "Stop", "s-prod");
        rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 50));

        st.taint_ask("acme-shop", &store::load_state(&dir).unwrap(), "producer");
        emit_agy_signal(&dir, t0 + 200, "UserPromptSubmit", 0, "s-prod");
        emit_agy_signal(&dir, t0 + post_inv_offset, "Stop", 0, "s-prod");
        st.work_looked.borrow_mut().clear();
        rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 1000));
        assert!(
            st.design_watch.borrow().get("acme-shop").unwrap().tainted,
            "unsettled <=500ms PostInvocation must not untaint yet (emit_stop={emit_stop})"
        );

        if emit_stop {
            emit_signal(&dir, t0 + 1002, "Stop", "s-prod");
        }
        st.work_looked.borrow_mut().clear();
        rt.block_on(sample_prod(&st, &dir, &tm, "agy", t0 + 2000));
        assert!(
            !st.design_watch.borrow().get("acme-shop").unwrap().tainted,
            "settled poll must untaint without intermediate Working poll (emit_stop={emit_stop})"
        );

        run_hook_json(
            Some("agy"),
            &sig,
            &prod_env,
            &scratch.files,
            json!({"conversationId": "s-prod", "hookEventName": "PreInvocation", "lastUserInput": reply}),
        );
        st.work_looked.borrow_mut().clear();
        rt.block_on(sample_prod(&st, &dir, &tm, "agy", last_sig_ts(&sig) + 2));

        let state = store::load_state(&dir).unwrap();
        let ui: Vec<_> = state.design.as_ref().unwrap().rounds[0]
            .entries
            .iter()
            .filter(|e| e.slot == DesignSlot::UserInput)
            .collect();
        assert_eq!(ui.len(), 1, "{ui:?}");
        assert_eq!(ui[0].source, Some(EntrySource::Hook));
        assert!(
            fs::read_to_string(dir.join(&ui[0].file))
                .unwrap()
                .contains(reply)
        );
    }
}
