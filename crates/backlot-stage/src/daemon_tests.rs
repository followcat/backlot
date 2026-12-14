//! The stage's startup path handling: a state base reached through
//! a symlink resolves to the real path the OS reports to terminals
//! (`term.cwd`) and git (`worktree list`), and a base that cannot
//! resolve keeps the path as given. The tick tests prove one bad
//! studio — an unreadable ledger or a failing pass — is skipped
//! while the rest of the stage carries on.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::EventKind;
use backlot_model::state::{RoleLifecycle, StudioState};
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::{CallError, Client};
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use hc_proto::jsonrpc::RpcError;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::cli::Fail;
use crate::daemon::{Inventory, Stage, keep_or_fail, resolved_base};
use crate::reconcile::Action;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-daemon-test")
}

/// A symlinked base is created first when missing, then resolved to
/// the same path the OS reports — so every path downstream compares
/// equal to a terminal's cwd and a worktree listing.
#[test]
#[cfg(unix)]
fn state_base_resolves_through_a_symlink() {
    let root = tmp();
    // Missing first: created, then resolved.
    let fresh = root.join("fresh");
    assert_eq!(resolved_base(fresh.clone()), fresh.canonicalize().unwrap());
    assert!(fresh.is_dir());
    // Reached through a symlink — macOS's /var tmp: the real path.
    let real = root.join("real");
    fs::create_dir_all(&real).unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let resolved = resolved_base(link.clone());
    assert_eq!(resolved, real.canonicalize().unwrap());
    // A base that cannot resolve keeps the path as given.
    let dangling = root.join("dangling");
    std::os::unix::fs::symlink(root.join("gone"), &dangling).unwrap();
    assert_eq!(resolved_base(dangling.clone()), dangling);
}

/// The `hello` reply the fake cores share — `methods` is what the
/// client offers; a list naming less than everything makes the
/// missing calls `Unsupported` before they reach the wire.
fn hello_reply(methods: &[&str]) -> Vec<u8> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0",
            "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": methods,
            "features": [],
        }
    }))
    .unwrap()
    .into_bytes()
}

const ALL_METHODS: &[&str] = &[
    "terminal.run",
    "terminal.kill",
    "terminal.rm",
    "terminal.read",
    "terminal.list",
    "terminal.send",
    "terminal.keys",
    "events.subscribe",
];

/// Serve `hello` offering every terminal method, then answer each
/// request with a JSON-RPC refusal — an `Rpc` verdict is the
/// tolerated one, so a launch lands `launch refused` instead of a
/// dead-wire `Fail::Core`.
async fn serve(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write.write_all(&hello_reply(ALL_METHODS)).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let request: Value = serde_json::from_slice(&frame.payload).unwrap();
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": request["id"],
            "error": {"code": -32000, "message": "refused"},
        }))
        .unwrap();
        write
            .write_all(&Frame::data(0, reply).encode())
            .await
            .unwrap();
    }
}

/// `hello` with every method, then silence: each call hangs until the
/// client's own deadline, producing a `Timeout` — a refused pass,
/// not a dead wire.
async fn serve_mute(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write.write_all(&hello_reply(ALL_METHODS)).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(_)) = reader.read_frame().await {}
}

/// `hello`, then the wire dies: the next call is `Closed`, the one
/// error that still ends the stage.
async fn serve_drop(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write.write_all(&hello_reply(ALL_METHODS)).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    // `write` drops when this returns — the client's next call is Closed.
}

/// `hello` offering only `terminal.list` — every `terminal.run` is
/// `Unsupported`, a refused pass that never touches the ledger.
async fn serve_no_run(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write
        .write_all(&hello_reply(&["terminal.list"]))
        .await
        .unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(_)) = reader.read_frame().await {}
}

/// A client on a duplex wire to `serve`.
async fn client_on<F, Fut>(serve: F) -> Client
where
    F: FnOnce(DuplexStream) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move { serve(core_side).await });
    let (read, write) = tokio::io::split(client_side);
    Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap()
}

/// A connected stage on a duplex wire to the fake core `serve` runs.
async fn stage_on<F, Fut>(serve: F) -> Stage
where
    F: FnOnce(DuplexStream) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    Stage::for_test(client_on(serve).await)
}

pub(crate) async fn stage() -> Stage {
    stage_on(serve).await
}

/// `studios/<name>` holding a bare `studio.created` — a fresh
/// reconcile wants the fixed roles, and `act` lands the `launch
/// refused` attention the fake core's refusals owe.
fn studio(base: &Path, name: &str) -> PathBuf {
    let dir = store::studio_dir(base, name);
    fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::StudioCreated {
                    studio_kind: None,
                    title: name.into(),
                    repo: repo.to_string_lossy().into_owned(),
                    members: Vec::new(),
                    no_git: false,
                    mode: backlot_model::event::StudioMode::Standard,
                    roles: Box::new(backlot_model::event::RoleConfigs {
                        producer: actor(),
                        director: actor(),
                        writer: actor(),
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
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    dir
}

fn actor() -> backlot_model::event::ActorIdentity {
    backlot_model::event::ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// Whether the ledger shows the studio reconciled: `act` raised the
/// attention its refused launches owe.
fn reconciled(dir: &Path) -> bool {
    store::load_state(dir)
        .unwrap()
        .attention
        .iter()
        .any(|a| a.reason == "launch refused")
}

/// A ledger that cannot be parsed marks its studio broken: the tick
/// skips it but reconciles the good studio beside it, the summary
/// shows the error, and repairing the file brings it back.
#[tokio::test]
async fn a_corrupt_ledger_is_skipped_until_it_loads() {
    let base = tmp();
    let good = studio(&base, "good");
    let bad = store::studio_dir(&base, "bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("events.jsonl"), b"not json\n").unwrap();
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };

    stage.tick(&live).await.unwrap();
    assert!(reconciled(&good), "the good studio was not reconciled");
    let error = stage
        .summary_view(&live.doing)
        .studios
        .into_iter()
        .find(|st| st.id == "bad")
        .and_then(|st| st.error);
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.starts_with("events.jsonl")),
        "the error leads with the reason, not the studio: {error:?}"
    );

    // The person repairs the file; the next tick picks it up again.
    fs::remove_file(bad.join("events.jsonl")).unwrap();
    let bad = studio(&base, "bad");
    stage.tick(&live).await.unwrap();
    let entry = stage
        .summary_view(&live.doing)
        .studios
        .into_iter()
        .find(|st| st.id == "bad")
        .unwrap();
    assert_eq!(entry.error, None, "{entry:?}");
    assert!(reconciled(&bad), "the repaired studio never reconciled");
}

/// A broken ledger is retried every tick: corrupting then repairing
/// its first byte in place — the file's length never changes —
/// still brings the studio back on the next pass.
#[tokio::test]
async fn a_repaired_ledger_recovers_at_the_same_length() {
    let base = tmp();
    let bad = studio(&base, "bad");
    let file = bad.join("events.jsonl");
    let good_bytes = fs::read(&file).unwrap();
    let mut corrupt = good_bytes.clone();
    corrupt[0] = b'x';
    fs::write(&file, &corrupt).unwrap();
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };

    stage.tick(&live).await.unwrap();
    let error = stage
        .summary_view(&live.doing)
        .studios
        .into_iter()
        .find(|st| st.id == "bad")
        .and_then(|st| st.error);
    assert!(error.is_some(), "the broken studio shows no error");

    // Same length, byte for byte except the repair: without the
    // broken retry this studio would stay skipped until an append.
    fs::write(&file, &good_bytes).unwrap();
    stage.tick(&live).await.unwrap();
    let entry = stage
        .summary_view(&live.doing)
        .studios
        .into_iter()
        .find(|st| st.id == "bad")
        .unwrap();
    assert_eq!(entry.error, None, "{entry:?}");
    assert!(reconciled(&bad), "the repaired studio never reconciled");
}

/// A studio whose pass fails mid-tick — its ledger replays but the
/// append an action owes is refused — logs once and the tick moves
/// on to the next studio.
#[tokio::test]
async fn a_failing_pass_does_not_end_the_tick() {
    let base = tmp();
    // `deaf` sorts first: if its error were fatal `good` never runs.
    let deaf = studio(&base, "deaf");
    let good = studio(&base, "good");
    let mut perms = fs::metadata(deaf.join("events.jsonl"))
        .unwrap()
        .permissions();
    perms.set_readonly(true);
    fs::set_permissions(deaf.join("events.jsonl"), perms).unwrap();
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };

    stage.tick(&live).await.unwrap();
    assert!(reconciled(&good), "the tick stopped at the failing studio");
}

/// One listing failure under `studios/` — the directory itself
/// unreadable, the shape a torn mount or a racing cleanup leaves —
/// logs once and never ends the tick: the studios the daemon already
/// knows stay cached and the loop retries next tick.
#[tokio::test]
async fn an_unreadable_studios_dir_does_not_end_the_tick() {
    use std::os::unix::fs::PermissionsExt;

    let base = tmp();
    let good = studio(&base, "good");
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    let inv = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };
    stage.tick(&inv).await.unwrap();
    assert!(stage.cached.contains_key("good"));
    assert!(reconciled(&good));

    let studios = base.join("studios");
    let open = fs::metadata(&studios).unwrap().permissions();
    fs::set_permissions(&studios, fs::Permissions::from_mode(0o000)).unwrap();
    let (res, logs) = crate::stagelog::capture_async(|| async { stage.tick(&inv).await }).await;
    fs::set_permissions(&studios, open.clone()).unwrap();
    assert!(res.is_ok(), "a listing failure ended the tick: {res:?}");
    assert!(
        stage.cached.contains_key("good"),
        "a listing failure must not evict the known studios"
    );
    assert_eq!(
        logs.iter().filter(|l| l.contains("cannot read")).count(),
        1,
        "the listing failure must log once: {logs:?}"
    );

    // The same failure on the next tick is one line, not one per tick.
    fs::set_permissions(&studios, fs::Permissions::from_mode(0o000)).unwrap();
    let (res, logs) = crate::stagelog::capture_async(|| async { stage.tick(&inv).await }).await;
    fs::set_permissions(&studios, open).unwrap();
    assert!(
        res.is_ok(),
        "a repeated listing failure ended the tick: {res:?}"
    );
    assert!(
        logs.iter().all(|l| !l.contains("cannot read")),
        "the same failure must not log again: {logs:?}"
    );

    // A readable directory resumes the ordinary pass.
    stage.tick(&inv).await.unwrap();
    assert!(reconciled(&good), "the good studio stopped ticking");
}

/// One bad `studios/` entry — an entry read or `file_type()` failure,
/// as a concurrent delete gives — is logged once and skipped while
/// every other studio still ticks.
#[tokio::test]
async fn a_bad_studio_entry_is_logged_once_and_the_other_studios_tick() {
    let base = tmp();
    let good = studio(&base, "good");
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    stage
        .listing_errors
        .push("cannot read <base>/studios/bad: entry vanished".into());
    let inv = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };

    let (res, logs) = crate::stagelog::capture_async(|| async { stage.tick(&inv).await }).await;
    assert!(res.is_ok(), "a bad entry ended the tick: {res:?}");
    assert!(reconciled(&good), "the good studio stopped ticking");
    assert_eq!(
        logs.iter().filter(|l| l.contains("studios/bad")).count(),
        1,
        "the bad entry must log once: {logs:?}"
    );

    // The same bad entry on the next tick is not a second line.
    let (res, logs) = crate::stagelog::capture_async(|| async { stage.tick(&inv).await }).await;
    assert!(res.is_ok(), "a repeated bad entry ended the tick: {res:?}");
    assert!(
        logs.iter().all(|l| !l.contains("studios/bad")),
        "the bad entry must log once, not every tick: {logs:?}"
    );
    assert!(reconciled(&good));
}

/// `Fail::call`: only a dead wire — `Closed` or `Protocol` — maps
/// to `Core`; every other `CallError` is one studio's refused pass.
#[test]
fn only_a_dead_wire_is_core() {
    for (e, core) in [
        (CallError::Closed, true),
        (CallError::Protocol("bad frame".into()), true),
        (
            CallError::Rpc(RpcError::new(-32000, "usage", "refused", "ask again")),
            false,
        ),
        (CallError::Timeout, false),
        (
            CallError::Unsupported {
                method: "terminal.run".into(),
                reason: "not offered".into(),
            },
            false,
        ),
        (CallError::TooLarge { size: 4_000_000 }, false),
        (CallError::Full, false),
        (
            CallError::Shape(serde_json::from_str::<Value>("nope").unwrap_err()),
            false,
        ),
    ] {
        match (Fail::call(e), core) {
            (Fail::Core(_), true) | (Fail::Refused(_), false) => {}
            (other, want) => panic!("wrong verdict ({want} core wanted): {other:?}"),
        }
    }
}

/// The refresh decision `run` applies each pass: a dead wire exits
/// the stage; any other failure keeps the last inventory for the
/// next refresh.
#[test]
fn a_failed_refresh_keeps_the_last_inventory() {
    let inv = |n: usize| Inventory {
        terms: (0..n)
            .map(|i| crate::reconcile::LiveTerminal {
                name: format!("t{i}"),
                address: format!("t{i}"),
                argv: Vec::new(),
                cwd: String::new(),
                labels: BTreeMap::new(),
                ..Default::default()
            })
            .collect(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };
    assert!(matches!(
        keep_or_fail(Err(Fail::core("gone")), inv(0)),
        Err(Fail::Core(_))
    ));
    let kept = keep_or_fail(Err(Fail::refused("busy")), inv(2)).unwrap();
    assert_eq!(kept.terms.len(), 2);
    let fresh = keep_or_fail(Ok(inv(3)), inv(0)).unwrap();
    assert_eq!(fresh.terms.len(), 3);
}

/// A `terminal.run` that never answers is the client's `Timeout` —
/// `Fail::call` refuses it for that studio, the tick walks past and
/// finishes: were it `Core`, `tick` would have errored before
/// reaching `good`.
#[tokio::test(start_paused = true)]
async fn a_timed_out_call_does_not_end_the_tick() {
    let base = tmp();
    studio(&base, "deaf");
    studio(&base, "good");
    let mut stage = stage_on(serve_mute).await;
    stage.base = base.to_path_buf();
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };
    // `Stage` is !Sync, so the tick stays on this task while a
    // helper walks the paused clock past each call deadline.
    let advancer = tokio::spawn(async {
        loop {
            tokio::time::advance(std::time::Duration::from_secs(130)).await;
            tokio::task::yield_now().await;
        }
    });
    stage
        .tick(&live)
        .await
        .expect("a muted call ended the tick");
    advancer.abort();
}

/// `hello`, then the wire dies: the next call is `Closed`, the one
/// error that still ends the stage.
#[tokio::test]
async fn a_dead_wire_ends_the_tick() {
    let base = tmp();
    studio(&base, "dead");
    let mut stage = stage_on(serve_drop).await;
    stage.base = base.to_path_buf();
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };
    let err = stage.tick(&live).await.unwrap_err();
    assert!(matches!(err, Fail::Core(_)), "{err:?}");
}

/// A refused pass shows in the summary's `error` until a pass
/// succeeds — then the slot clears.
#[tokio::test]
async fn a_failing_pass_shows_then_clears() {
    let base = tmp();
    studio(&base, "acme");
    let live = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };
    let mut stage = stage_on(serve_no_run).await;
    stage.base = base.to_path_buf();
    stage.tick(&live).await.unwrap();
    let error = stage
        .summary_view(&BTreeMap::new())
        .studios
        .iter()
        .find(|st| st.id == "acme")
        .and_then(|st| st.error.clone());
    assert!(
        error.as_deref().unwrap_or("").contains("terminal.run"),
        "{error:?}"
    );

    // The wire heals: `terminal.run` gets a refusal answer now and
    // the pass succeeds — the stale error clears.
    stage.client = client_on(serve).await;
    stage.tick(&live).await.unwrap();
    let error = stage
        .summary_view(&BTreeMap::new())
        .studios
        .iter()
        .find(|st| st.id == "acme")
        .and_then(|st| st.error.clone());
    assert_eq!(error, None);
}

/// A completed check goes through `check`'s finish branch: the run
/// leaves `checking` and `task.checked` lands. The borrow pattern
/// there once removed the run while its `RefMut` was still held.
#[tokio::test]
async fn a_finished_check_is_recorded_through_the_pass() {
    use backlot_model::testkit as tk;

    /// A child that has already exited 0.
    struct Done;
    impl crate::checkrun::CheckChild for Done {
        fn poll(&mut self) -> Option<crate::checkrun::PollOut> {
            Some(crate::checkrun::PollOut {
                code: Some(0),
                output: b"clean".to_vec(),
            })
        }
        fn term(&mut self) {}
        fn kill(&mut self) {}
    }

    let base = tmp();
    let dir = store::studio_dir(&base, "acme");
    fs::create_dir_all(&dir).unwrap();
    // The cast declares `unit`; t1 is cast and delivered at seq 5.
    let mut created = tk::studio_kind();
    let EventKind::StudioCreated { checks, .. } = &mut created else {
        unreachable!()
    };
    *checks = vec![tk::check_decl("unit", "true", 60)];
    for (role, kind) in [
        ("user", created),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ("director", tk::task_created("t1", "feature", 1)),
        ("director", tk::cast("t1", "actor-a", "a")),
        ("actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ] {
        store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    let state = store::load_state(&dir).unwrap();
    let stage = stage().await;
    let run = crate::checkwork::Running::for_test(Box::new(Done), 60_000, dir.join("gone"));
    stage.checking.borrow_mut().insert("acme".into(), run);
    stage.check("acme", &dir, &state, 10_000).unwrap();
    assert!(stage.checking.borrow().is_empty(), "the run is spent");
    let state = store::load_state(&dir).unwrap();
    let r = &state.tasks["t1"].checked[0];
    assert_eq!((r.name.as_str(), r.passed()), ("unit", true));
}

/// A check still in flight keeps the studio's slot: the pass
/// polls it and leaves it alone — the same owed check is not
/// spawned again every tick with the live run orphaned.
#[tokio::test]
async fn a_running_check_is_polled_not_respawned() {
    use backlot_model::testkit as tk;
    use std::sync::{Arc, Mutex};

    /// A child that never exits.
    struct Hang;
    impl crate::checkrun::CheckChild for Hang {
        fn poll(&mut self) -> Option<crate::checkrun::PollOut> {
            None
        }
        fn term(&mut self) {}
        fn kill(&mut self) {}
    }

    let base = tmp();
    let dir = store::studio_dir(&base, "acme");
    fs::create_dir_all(&dir).unwrap();
    let mut created = tk::studio_kind();
    let EventKind::StudioCreated { checks, .. } = &mut created else {
        unreachable!()
    };
    *checks = vec![tk::check_decl("unit", "sleep 60", 60)];
    for (role, kind) in [
        ("user", created),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ("director", tk::task_created("t1", "feature", 1)),
        ("director", tk::cast("t1", "actor-a", "a")),
        ("actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ] {
        store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    let state = store::load_state(&dir).unwrap();
    let spawns = Arc::new(Mutex::new(0usize));
    let mut stage = stage().await;
    {
        let spawns = Arc::clone(&spawns);
        stage.spawn_check = Box::new(move |_| {
            *spawns.lock().unwrap() += 1;
            Ok(Box::new(Hang))
        });
    }
    // The slot is already taken by a live run — three ticks must
    // not spawn or replace it.
    let run = crate::checkwork::Running::for_test(Box::new(Hang), 60_000, dir.join("gone"));
    stage.checking.borrow_mut().insert("acme".into(), run);
    for now in [10_000, 11_000, 12_000] {
        stage.check("acme", &dir, &state, now).unwrap();
    }
    assert_eq!(*spawns.lock().unwrap(), 0, "a live run was respawned");
    let map = stage.checking.borrow();
    assert_eq!(map["acme"].name, "unit", "the live run was replaced");
}

/// The studio's first `check` pass sweeps the run trees a dead
/// stage left — process included — while the owed delivery's tree
/// stays for the run about to start.
#[tokio::test]
async fn the_first_check_pass_prunes_stale_run_trees() {
    use backlot_model::testkit as tk;

    let base = tmp();
    let dir = store::studio_dir(&base, "acme");
    fs::create_dir_all(&dir).unwrap();
    let mut created = tk::studio_kind();
    let EventKind::StudioCreated { checks, .. } = &mut created else {
        unreachable!()
    };
    *checks = vec![tk::check_decl("unit", "true", 60)];
    for (role, kind) in [
        ("user", created),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ("director", tk::task_created("t1", "feature", 1)),
        ("director", tk::cast("t1", "actor-a", "a")),
        ("actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ] {
        store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    // A dead stage's leftovers: a stale tree with a process still
    // parked in it, and the owed delivery's own tree. Only Linux
    // can watch a tree's processes (`/proc`), so the sleeper —
    // and asserting the prune kills it — exists only there.
    let stale = dir.join("checks/run-99");
    let owed_run = dir.join("checks/run-5");
    fs::create_dir_all(&stale).unwrap();
    fs::create_dir_all(&owed_run).unwrap();
    #[cfg(target_os = "linux")]
    let mut sleeper = {
        let s = std::process::Command::new("sleep")
            .arg("300")
            .current_dir(&stale)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..200 {
            if !crate::checkwork::cwd_pids(&stale).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!crate::checkwork::cwd_pids(&stale).is_empty());
        s
    };

    let state = store::load_state(&dir).unwrap();
    let mut stage = stage().await;
    // `worktree remove` declines: the fallback delete is real.
    *stage.git.borrow_mut() = Box::new(|argv, _cwd| crate::workareas::GitOut {
        code: if argv.contains(&"remove") { 1 } else { 0 },
        stdout: String::new(),
        stderr: "git declined".into(),
    });
    struct Hang;
    impl crate::checkrun::CheckChild for Hang {
        fn poll(&mut self) -> Option<crate::checkrun::PollOut> {
            None
        }
        fn term(&mut self) {}
        fn kill(&mut self) {}
    }
    stage.spawn_check = Box::new(|_| Ok(Box::new(Hang)));
    stage.check("acme", &dir, &state, 10_000).unwrap();

    assert!(!stale.exists(), "the stale run tree survived");
    #[cfg(target_os = "linux")]
    {
        for _ in 0..200 {
            if sleeper.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let status = sleeper.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{status}");
        assert!(!status.success(), "{status}");
    }
    assert!(
        stage.checking.borrow().contains_key("acme"),
        "the owed check never started"
    );
    // Pruning is once per studio: with the slot free again a new
    // stale tree survives the next pass untouched.
    stage.checking.borrow_mut().remove("acme");
    fs::create_dir_all(&stale).unwrap();
    stage.check("acme", &dir, &state, 11_000).unwrap();
    assert!(stale.exists(), "a later pass re-pruned");
    assert!(stage.checking.borrow().contains_key("acme"));
}

/// A check that cannot start — the delivery's end sha is gone, so
/// `worktree add` fails — is still recorded: `task.checked` with
/// `exit_code: null` counts as a failure, its log says why, and
/// the reviewer's notice is owed instead of the task waiting
/// forever on a retry that can never succeed.
#[tokio::test]
async fn a_check_that_cannot_start_is_recorded_as_failed() {
    use backlot_model::testkit as tk;

    let base = tmp();
    let dir = store::studio_dir(&base, "acme");
    fs::create_dir_all(&dir).unwrap();
    let mut created = tk::studio_kind();
    let EventKind::StudioCreated { checks, .. } = &mut created else {
        unreachable!()
    };
    *checks = vec![tk::check_decl("unit", "true", 60)];
    for (role, kind) in [
        ("user", created),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ("director", tk::task_created("t1", "feature", 1)),
        ("director", tk::cast("t1", "actor-a", "a")),
        ("actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ] {
        store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    let state = store::load_state(&dir).unwrap();
    let stage = stage().await;
    // `worktree add --detach` on the recorded end sha fails: `b`
    // is not a real revision in this scratch repo.
    *stage.git.borrow_mut() = Box::new(|argv, _cwd| crate::workareas::GitOut {
        code: if argv.contains(&"add") { 128 } else { 0 },
        stdout: String::new(),
        stderr: "fatal: invalid reference: b".into(),
    });
    stage.check("acme", &dir, &state, 10_000).unwrap();
    assert!(stage.checking.borrow().is_empty(), "nothing runs");

    let state = store::load_state(&dir).unwrap();
    let records = &state.tasks["t1"].checked;
    assert_eq!(records.len(), 1, "a second pass would double-record");
    let r = &records[0];
    assert_eq!(r.name, "unit");
    assert_eq!(r.exit_code, None);
    assert!(!r.timed_out);
    assert!(!r.passed(), "a never-started check cannot pass");
    let log = fs::read_to_string(dir.join(&r.output)).unwrap();
    assert!(log.contains("could not start"), "{log}");
    assert!(log.contains("invalid reference"), "{log}");
    // Owed is empty: nothing retries. The reviewer's notice is
    // finally owed, naming the failed check.
    assert!(crate::checks::owed(&state).is_none());
    let notices = crate::notices::owed(&state, &dir);
    let n = notices
        .iter()
        .find(|n| n.to == "director" && n.label == "delivered")
        .expect("the reviewer waits for nothing more");
    assert!(n.body.contains("- unit: fail"), "{}", n.body);
    // And a second pass does not write a second record.
    stage.check("acme", &dir, &state, 11_000).unwrap();
    let state = store::load_state(&dir).unwrap();
    assert_eq!(state.tasks["t1"].checked.len(), 1);
}

/// `Action::Resumed` records `role.resumed` with the live
/// terminal's address and the recorded session — a record only,
/// no `terminal.run`.
#[tokio::test]
async fn act_records_resumed_with_the_live_address() {
    let base = tmp();
    let dir = studio(&base, "acme");
    let stage = stage().await;
    let mut free = true;
    stage
        .act(
            "acme",
            &dir,
            &StudioState::default(),
            &Action::Resumed {
                role: "producer".into(),
                address: "t9".into(),
                session: "sess-1".into(),
            },
            &mut free,
            &std::collections::BTreeSet::new(),
        )
        .await
        .unwrap();
    let state = store::load_state(&dir).unwrap();
    let role = &state.roles["producer"];
    assert_eq!(role.lifecycle(), RoleLifecycle::Live);
    assert_eq!(role.terminal.as_deref(), Some("t9"));
    assert_eq!(role.session_id.as_deref(), Some("sess-1"));
    assert_eq!(role.recovered_seq, Some(2), "the recovered notice is owed");
}

#[tokio::test]
async fn deleted_studio_evicts_all_state_and_mid_tick_vanish_never_errors() {
    let base = tmp();
    let gone = studio(&base, "acme");
    let keep = studio(&base, "beta");
    let mut stage = stage().await;
    stage.base = base.to_path_buf();
    let inv = Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: BTreeMap::new(),
        machines: Vec::new(),
    };

    stage.tick(&inv).await.unwrap();
    assert!(stage.cached.contains_key("acme"));
    assert!(stage.cached.contains_key("beta"));
    // Seed per-(studio, role) state for `acme` to confirm full eviction.
    stage.work.borrow_mut().insert(
        ("acme".into(), "producer".into()),
        backlot_model::summary::Work::Working,
    );
    stage
        .work
        .borrow_mut()
        .insert(crate::hstage::hkey(), backlot_model::summary::Work::Waiting);
    stage.exchange_cache.borrow_mut().insert(
        ("acme".into(), 1),
        crate::exchange_read::ExchangePreview {
            line: "snippet".into(),
            body: None,
        },
    );
    stage
        .session_warned
        .borrow_mut()
        .insert(("acme".into(), "producer".into()));

    // Archive `acme` out from under the running stage.
    let archive = store::archive_dir(&base).join("acme-20261123T060000Z");
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    fs::rename(&gone, &archive).unwrap();

    stage.tick(&inv).await.unwrap();
    assert!(!stage.cached.contains_key("acme"));
    assert!(!stage.seen.contains_key("acme"));
    assert!(!stage.broken.contains_key("acme"));
    assert!(!stage.failed.contains_key("acme"));
    assert!(stage.work.borrow().keys().all(|(s, _)| s != "acme"));
    assert!(
        stage.work.borrow().contains_key(&crate::hstage::hkey()),
        "hollywood key must be preserved across studio eviction"
    );
    assert!(
        stage
            .exchange_cache
            .borrow()
            .keys()
            .all(|(s, _)| s != "acme")
    );
    assert!(
        stage
            .session_warned
            .borrow()
            .iter()
            .all(|(s, _)| s != "acme")
    );
    assert!(
        stage.logged.is_empty(),
        "must not log error: {:?}",
        stage.logged
    );
    assert!(!gone.exists(), "must not recreate deleted studio dir");
    assert!(keep.exists() && stage.cached.contains_key("beta"));

    // Mid-tick vanish: `studio_pass` returns Ok(()) cleanly if events.jsonl disappears.
    let mid = studio(&base, "mid");
    stage.tick(&inv).await.unwrap();
    assert!(stage.cached.contains_key("mid"));
    fs::remove_dir_all(&mid).unwrap();
    let mut slot = true;
    let res = stage
        .studio_pass(
            "mid",
            &inv,
            &mut slot,
            &std::collections::BTreeSet::new(),
            1_000,
        )
        .await;
    assert!(res.is_ok(), "{res:?}");
    assert!(!mid.exists());
}

/// A client installs the agent skill in its own process (the panel's
/// notice runs `skill::install` in-process): the files and `skills.json`
/// change and the stage is not told. The next scan sees the new copy
/// instead of the ten-minute cache, so the notice does not come back.
#[tokio::test]
async fn the_skill_state_rescans_when_skills_json_changes() {
    use backlot_model::skill_summary::{AgentSkillSummary, SkillState};

    let dir = TestDir::new("bl-skill-cache");
    let home = dir.join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();
    let mut vars = BTreeMap::new();
    vars.insert("HOME".to_string(), home.to_string_lossy().into_owned());
    vars.insert(
        "XDG_STATE_HOME".to_string(),
        dir.join("state").to_string_lossy().into_owned(),
    );
    vars.insert(
        "PATH".to_string(),
        dir.join("bin").to_string_lossy().into_owned(),
    );
    let env = crate::cli::Env { vars: vars.clone() };
    let file = home.join(".claude/skills/backlot/SKILL.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, crate::skill::generated("0.0.1")).unwrap();
    let manifest = crate::skill::manifest_path(&env);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(
        &manifest,
        json!({"version": "0.0.1", "paths": [&file]}).to_string(),
    )
    .unwrap();

    let mut stage = stage_on(serve_mute).await;
    stage.env_vars = vars;
    let claude = |r: &AgentSkillSummary| {
        r.rows
            .iter()
            .find(|row| row.agent == "claude-code")
            .map(|row| row.state)
    };
    let t0 = 1_000_000;
    assert_eq!(claude(&stage.skill_state_at(t0)), Some(SkillState::Stale));

    crate::skill::install(&["claude-code".to_string()], false, false, &env).unwrap();
    assert_eq!(
        claude(&stage.skill_state_at(t0 + 1_000)),
        Some(SkillState::Current),
        "an install outside the stage must not wait for the ten-minute rescan"
    );
}

fn isolated_resub_env(dir: &Path) -> crate::cli::Env {
    let mut vars = BTreeMap::new();
    vars.insert(
        "HOME".into(),
        dir.join("home").to_string_lossy().into_owned(),
    );
    vars.insert(
        "XDG_STATE_HOME".into(),
        dir.join("state").to_string_lossy().into_owned(),
    );
    vars.insert(
        "XDG_CONFIG_HOME".into(),
        dir.join("cfg").to_string_lossy().into_owned(),
    );
    vars.insert(
        "BACKLOT_STATE_DIR".into(),
        dir.to_string_lossy().into_owned(),
    );
    crate::cli::Env { vars }
}

fn subscribe_hello_reply() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 0,
        "result": {
            "generation": 1,
            "version": "fake-core 0.0",
            "framed": false,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": ["events.subscribe"],
            "features": [],
        }
    }))
    .unwrap()
}

struct ResubRpcHandle {
    client: Client,
    polls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    req_doc_gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    terminals: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    close: std::sync::Arc<tokio::sync::Notify>,
}

struct SlowBacklotSetHook {
    delay: std::time::Duration,
    started: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
}

async fn spawn_resub_rpc_server() -> ResubRpcHandle {
    spawn_resub_rpc_server_with(None, None).await
}

async fn spawn_resub_rpc_server_with(
    mut slow_backlot_set: Option<SlowBacklotSetHook>,
    on_req_doc_get_second: Option<std::sync::Arc<tokio::sync::Notify>>,
) -> ResubRpcHandle {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;

    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    let polls = Arc::new(AtomicUsize::new(0));
    let req_doc_gets = Arc::new(AtomicUsize::new(0));
    let terminals = Arc::new(Mutex::new(Vec::<Value>::new()));
    let close = Arc::new(Notify::new());

    let polls_srv = polls.clone();
    let req_gets_srv = req_doc_gets.clone();
    let terminals_srv = terminals.clone();
    let close_srv = close.clone();
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let request: Value = serde_json::from_slice(&hello).unwrap();
        assert_eq!(request["method"], "hello");
        let methods = [
            "terminal.list",
            "machine.list",
            "doc.get",
            "doc.set",
            "events.subscribe",
        ];
        write.write_all(&hello_reply(&methods)).await.unwrap();
        write.write_all(b"\n").await.unwrap();

        loop {
            let next = tokio::select! {
                _ = close_srv.notified() => break,
                res = reader.read_frame() => match res {
                    Ok(Some(f)) => f,
                    _ => break,
                }
            };
            if next.channel != 0 || next.kind != Kind::Data {
                continue;
            }
            let req: Value = serde_json::from_slice(&next.payload).unwrap();
            let result = match req["method"].as_str().unwrap_or("") {
                "terminal.list" => {
                    polls_srv.fetch_add(1, Ordering::SeqCst);
                    let terms = terminals_srv.lock().unwrap().clone();
                    json!({ "terminals": terms, "hidden_finished": 0, "machines": [] })
                }
                "machine.list" => json!({ "machines": [] }),
                "doc.get" => {
                    if req["params"]["name"].as_str() == Some("plugin.backlot.req") {
                        let count = req_gets_srv.fetch_add(1, Ordering::SeqCst) + 1;
                        if count == 2
                            && let Some(n) = &on_req_doc_get_second
                        {
                            n.notify_one();
                        }
                    }
                    json!({ "value": null, "version": 0 })
                }
                "doc.set" => {
                    if req["params"]["name"].as_str() == Some("backlot")
                        && let Some(hook) = slow_backlot_set.take()
                    {
                        hook.started.notify_one();
                        hook.release.notified().await;
                        tokio::time::sleep(hook.delay).await;
                    }
                    json!({ "version": 1 })
                }
                _ => json!(null),
            };
            let reply = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": result,
            }))
            .unwrap();
            if write
                .write_all(&Frame::data(0, reply).encode())
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    ResubRpcHandle {
        client,
        polls,
        req_doc_gets,
        terminals,
        close,
    }
}

async fn open_fake_subscription(
    drop_stream: std::sync::Arc<tokio::sync::Notify>,
    event_rx: Option<tokio::sync::oneshot::Receiver<Value>>,
) -> Result<hc_proto::subscribe::Subscription, hc_proto::subscribe::SubscribeError> {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let req: Value = serde_json::from_slice(&hello).unwrap();
        assert_eq!(req["method"], "hello");
        let mut line = subscribe_hello_reply();
        line.push(b'\n');
        write.write_all(&line).await.unwrap();

        let sub = reader.read_line().await.unwrap().unwrap();
        let sub_req: Value = serde_json::from_slice(&sub).unwrap();
        assert_eq!(sub_req["method"], "events.subscribe");
        let mut sub_reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": sub_req["id"],
            "result": { "seq": 1, "terminals": [] },
        }))
        .unwrap();
        sub_reply.push(b'\n');
        write.write_all(&sub_reply).await.unwrap();

        if let Some(rx) = event_rx {
            tokio::select! {
                _ = drop_stream.notified() => {}
                res = rx => {
                    if let Ok(notif) = res {
                        let mut ev = serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "method": "event",
                            "params": notif,
                        }))
                        .unwrap();
                        ev.push(b'\n');
                        let _ = write.write_all(&ev).await;
                    }
                    drop_stream.notified().await;
                }
            }
        } else {
            drop_stream.notified().await;
        }
    });

    let (read, write) = tokio::io::split(client_side);
    hc_proto::subscribe::Subscription::open(
        Box::pin(read),
        Box::pin(write),
        None,
        &hc_proto::events::SubscribeParams::default(),
    )
    .await
}

struct BurstFakeSub {
    stuck: std::time::Duration,
    step_started: std::sync::Arc<tokio::sync::Notify>,
    req_wake_seen: std::sync::Arc<tokio::sync::Notify>,
    close_rpc: std::sync::Arc<tokio::sync::Notify>,
    finish_sub: std::sync::Arc<tokio::sync::Notify>,
    stuck_timed_out: std::sync::Arc<std::sync::atomic::AtomicBool>,
    release: Option<std::sync::Arc<tokio::sync::Notify>>,
    join_out: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>,
}

async fn spawn_burst_fake_sub(
    cfg: BurstFakeSub,
) -> Result<hc_proto::subscribe::Subscription, hc_proto::subscribe::SubscribeError> {
    let BurstFakeSub {
        stuck,
        step_started,
        req_wake_seen,
        close_rpc,
        finish_sub,
        stuck_timed_out,
        release,
        join_out,
    } = cfg;
    // Small 1 KB duplex buffer forces backpressure if nobody drains `sub.recv()`.
    let (core_side, client_side) = tokio::io::duplex(1024);
    // Run the fake core half on its own OS thread (matching real `hc-core`) so a
    // synchronous `std::thread::sleep` on the main runtime never freezes the writer.
    let handle = std::thread::Builder::new()
        .name("fake-core-events".to_owned())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let (read, mut write) = tokio::io::split(core_side);
                let mut reader = Reader::new(read);
                let _hello = reader.read_line().await.unwrap().unwrap();
                let mut line = subscribe_hello_reply();
                line.push(b'\n');
                write.write_all(&line).await.unwrap();

                let sub = reader.read_line().await.unwrap().unwrap();
                let sub_req: Value = serde_json::from_slice(&sub).unwrap();
                let mut sub_reply = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": sub_req["id"],
                    "result": { "seq": 1, "terminals": [] },
                }))
                .unwrap();
                sub_reply.push(b'\n');
                write.write_all(&sub_reply).await.unwrap();

                step_started.notified().await;
                for seq in 2..=200 {
                    let params = if seq == 200 {
                        json!({
                            "seq": seq,
                            "type": "doc",
                            "data": { "name": "plugin.backlot.req", "version": 1 },
                        })
                    } else {
                        json!({
                            "seq": seq,
                            "type": "terminal",
                            "data": { "address": format!("t{seq}"), "pad": "xxxxxxxx" },
                        })
                    };
                    let mut ev = serde_json::to_vec(&json!({
                        "jsonrpc": "2.0",
                        "method": "event",
                        "params": params,
                    }))
                    .unwrap();
                    ev.push(b'\n');
                    match tokio::time::timeout(stuck, write.write_all(&ev)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => return,
                        Err(_) => {
                            stuck_timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                            return;
                        }
                    }
                }
                if let Some(rel) = release {
                    rel.notify_one();
                }

                req_wake_seen.notified().await;
                let mut ev = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "method": "event",
                    "params": { "seq": 201, "type": "terminal", "data": {} },
                }))
                .unwrap();
                ev.push(b'\n');
                let _ = tokio::time::timeout(stuck, write.write_all(&ev)).await;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                close_rpc.notify_one();
                // Keep the subscription stream open until the daemon exits on `Fail::Core`
                // and drops `SubHandle`, avoiding a shutdown race with `backlot-events`.
                finish_sub.notified().await;
            });
        })
        .unwrap();
    *join_out.lock().unwrap() = Some(handle);

    let (read, write) = tokio::io::split(client_side);
    hc_proto::subscribe::Subscription::open(
        Box::pin(read),
        Box::pin(write),
        None,
        &hc_proto::events::SubscribeParams::default(),
    )
    .await
}

#[test]
fn backoff_schedule_matches_1s_to_30s_production_bounds() {
    use std::time::Duration;
    assert_eq!(crate::sub_thread::TICK, Duration::from_secs(1));
    assert_eq!(
        crate::sub_thread::SUB_BACKOFF_INITIAL,
        Duration::from_secs(1)
    );
    assert_eq!(crate::sub_thread::SUB_BACKOFF_MAX, Duration::from_secs(30));
    assert_eq!(
        crate::sub_thread::SLOW_STEP_LOG_THRESHOLD,
        Duration::from_secs(10)
    );

    let mut delays = Vec::new();
    let mut cur = crate::sub_thread::SUB_BACKOFF_INITIAL;
    for _ in 0..7 {
        delays.push(cur);
        cur = crate::sub_thread::next_backoff_delay(cur, crate::sub_thread::SUB_BACKOFF_MAX);
    }
    assert_eq!(
        delays,
        vec![
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(8),
            Duration::from_secs(16),
            Duration::from_secs(30),
            Duration::from_secs(30),
        ]
    );
}

#[test]
fn sub_handle_drop_stops_thread_during_backoff_and_live() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::Notify;

    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_millis(50),
        backoff_initial: Duration::from_secs(30),
        backoff_max: Duration::from_secs(30),
        slow_step_threshold: Duration::from_secs(10),
    };
    let drop_sub = Arc::new(Notify::new());
    let drop_cb = drop_sub.clone();
    let attempt = Arc::new(AtomicBool::new(false));
    let seen_name = Arc::new(Mutex::new(None));
    let seen_name_cb = seen_name.clone();

    let mut handle = crate::sub_thread::spawn_sub_thread(timing, move || {
        *seen_name_cb.lock().unwrap() = std::thread::current().name().map(str::to_owned);
        let first = !attempt.swap(true, Ordering::SeqCst);
        let d = drop_cb.clone();
        async move {
            if first {
                open_fake_subscription(d, None).await
            } else {
                Err(hc_proto::subscribe::SubscribeError::Open(
                    hc_proto::client::Error::Closed,
                ))
            }
        }
    })
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let ev = handle.events_rx.recv().await;
        assert_eq!(ev, Some(crate::sub_thread::SubEvent::Live));
        assert!(!handle.is_polling_only());
        drop_sub.notify_one();
        let ev2 = tokio::time::timeout(Duration::from_secs(1), handle.events_rx.recv())
            .await
            .unwrap();
        assert!(matches!(ev2, Some(crate::sub_thread::SubEvent::Lost(_))));
        assert!(handle.is_polling_only());
    });

    assert_eq!(seen_name.lock().unwrap().as_deref(), Some("backlot-events"));
    let t0 = Instant::now();
    drop(handle);
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "dropping SubHandle mid-backoff must stop thread without waiting 30s: {:?}",
        t0.elapsed()
    );
}

/// Dropping `events.subscribe` keeps the daemon alive on its poll path, retries on
/// the `backlot-events` thread with bounded exponential backoff, logs once on
/// drop and once on resubscribe without spamming failed attempts, and exits with
/// `Fail::Core` only when the core connection itself dies.
#[tokio::test(flavor = "current_thread")]
async fn event_stream_drop_keeps_polling_backs_off_and_resubscribes() {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::{Notify, oneshot};

    let dir = tmp();
    let env = isolated_resub_env(dir.path());
    let rpc = spawn_resub_rpc_server().await;
    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_millis(15),
        backoff_initial: Duration::from_millis(40),
        backoff_max: Duration::from_millis(160),
        slow_step_threshold: Duration::from_secs(10),
    };

    let drop_sub0 = Arc::new(Notify::new());
    let drop_sub1 = Arc::new(Notify::new());
    let (ev_tx, ev_rx) = oneshot::channel();
    let ev_tx = Arc::new(Mutex::new(Some(ev_tx)));
    let ev_rx = Arc::new(Mutex::new(Some(ev_rx)));
    let attempts = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let poll_snapshots = Arc::new(Mutex::new(Vec::<usize>::new()));

    let drop_sub0_driver = drop_sub0.clone();
    let terminals_driver = rpc.terminals.clone();
    let rpc_close = rpc.close.clone();
    let polls_check = rpc.polls.clone();

    // Trigger stream 0 closure right after startup settles.
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        drop_sub0_driver.notify_one();
    });

    let attempts_cb = attempts.clone();
    let poll_snapshots_cb = poll_snapshots.clone();
    let polls_cb = rpc.polls.clone();
    let ev_rx_cb = ev_rx.clone();
    let drop_sub0_cb = drop_sub0.clone();
    let drop_sub1_cb = drop_sub1.clone();
    let ev_tx_cb = ev_tx.clone();
    let terminals_cb = terminals_driver.clone();

    let (res, logs) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with_timing(
            &mut stage,
            &rpc.client,
            "core-fake-1",
            &env,
            None,
            timing,
            || {},
            move || {
                assert_eq!(
                    std::thread::current().name(),
                    Some("backlot-events"),
                    "subscription connect must run on the backlot-events OS thread"
                );
                let mut list = attempts_cb.lock().unwrap();
                let attempt = list.len();
                list.push(Instant::now());
                drop(list);

                poll_snapshots_cb
                    .lock()
                    .unwrap()
                    .push(polls_cb.load(Ordering::SeqCst));

                if attempt == 3 {
                    *terminals_cb.lock().unwrap() = vec![json!({
                        "address": "t1",
                        "name": "p1",
                        "labels": {},
                        "argv": ["sh"],
                        "cwd": "/tmp",
                        "state": "live",
                        "created_ms": 1,
                        "screen": "exact",
                        "cols": 80,
                        "rows": 24,
                    })];
                }

                let drop0 = drop_sub0_cb.clone();
                let drop1 = drop_sub1_cb.clone();
                let ev_rx_opt = ev_rx_cb.clone();
                let ev_tx_opt = ev_tx_cb.clone();
                let close_rpc_done = rpc_close.clone();
                async move {
                    match attempt {
                        0 => open_fake_subscription(drop0, None).await,
                        // Retries: 40ms, 80ms, 160ms (capped), 160ms (capped), 160ms (capped).
                        1..=5 => Err(hc_proto::subscribe::SubscribeError::Open(
                            hc_proto::client::Error::Closed,
                        )),
                        6 => {
                            let rx = ev_rx_opt.lock().unwrap().take();
                            let sub = open_fake_subscription(drop1, rx).await;
                            if let Some(tx) = ev_tx_opt.lock().unwrap().take() {
                                let _ = tx.send(json!({
                                    "seq": 2,
                                    "type": "terminal",
                                    "data": {},
                                }));
                            }
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(40)).await;
                                close_rpc_done.notify_one();
                            });
                            sub
                        }
                        _ => unreachable!(),
                    }
                }
            },
        )
    })
    .await;

    assert!(
        matches!(res, Err(Fail::Core(_))),
        "expected Fail::Core when RPC closes at the end, got {res:?}"
    );

    let times = attempts.lock().unwrap().clone();
    assert_eq!(times.len(), 7, "initial + 5 failed + 1 resubscribe = 7");
    let deltas_ms: Vec<u128> = times
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_millis())
        .collect();
    // Exponential doubling capped at 160ms:
    // drop->1 >= 40ms (+40ms trigger), 1->2 >= 40ms, 2->3 >= 80ms, 3->4 >= 160ms, 4->5 >= 160ms, 5->6 >= 160ms.
    let min_expected = [65u128, 35, 70, 145, 145, 145];
    for (i, (got, min_ms)) in deltas_ms.iter().zip(min_expected.iter()).enumerate() {
        assert!(
            got >= min_ms,
            "attempt gap {i} expected >= {min_ms}ms, got {got}ms ({deltas_ms:?})"
        );
    }
    // The minimums above already show the doubling. A stalled runner
    // stretches single gaps (211ms where 40ms was due, on macOS), so
    // the cap reads the shorter of the last two gaps: uncapped, those
    // would be 320ms and 640ms.
    let capped = deltas_ms[4].min(deltas_ms[5]);
    assert!(
        capped < 320,
        "backoff must stay capped at 160ms: {deltas_ms:?}"
    );

    assert!(
        polls_check.load(Ordering::SeqCst) >= 20,
        "polling must keep running every TICK across backoff; got {}",
        polls_check.load(Ordering::SeqCst)
    );
    let live_view = crate::live::LiveView::read(dir.path(), crate::live::now_ms());
    assert!(
        live_view.running,
        "live.json must have been maintained across polling ticks"
    );

    let drop_logs = logs
        .iter()
        .filter(|l| l.contains("core event stream closed"))
        .count();
    let resub_logs = logs
        .iter()
        .filter(|l| l.contains("resubscribed to core event stream"))
        .count();
    assert_eq!(drop_logs, 1, "must log drop exactly once: {logs:?}");
    assert_eq!(
        resub_logs, 1,
        "must log resubscribe once without spam: {logs:?}"
    );
}

/// Core death (`Fail::Core` from `refresh_inventory` / `terminal.list`) must
/// still exit immediately both when `events.subscribe` drops alongside the
/// core and when the core dies mid-backoff.
#[tokio::test(flavor = "current_thread")]
async fn core_death_still_exits_when_event_stream_drops_or_during_backoff() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::Notify;

    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_millis(40),
        backoff_initial: Duration::from_secs(1),
        backoff_max: Duration::from_secs(30),
        slow_step_threshold: Duration::from_secs(10),
    };

    // Case 1: core dies at the exact moment the event stream drops.
    let dir = tmp();
    let env = isolated_resub_env(dir.path());
    let rpc = spawn_resub_rpc_server().await;
    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let drop_sub = Arc::new(Notify::new());
    let drop_sub_d = drop_sub.clone();
    let close_rpc_d = rpc.close.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        close_rpc_d.notify_one();
        drop_sub_d.notify_one();
    });

    let t0 = Instant::now();
    let attempts = Arc::new(Mutex::new(0usize));
    let attempts_cb = attempts.clone();
    let drop_sub_cb = drop_sub.clone();
    let (res, logs) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with_timing(
            &mut stage,
            &rpc.client,
            "core-fake-1",
            &env,
            None,
            timing,
            || {},
            move || {
                let mut n = attempts_cb.lock().unwrap();
                *n += 1;
                let idx = *n;
                let drop0 = drop_sub_cb.clone();
                async move {
                    assert_eq!(idx, 1, "must not retry subscribe after core death");
                    open_fake_subscription(drop0, None).await
                }
            },
        )
    })
    .await;
    assert!(matches!(res, Err(Fail::Core(_))), "{res:?}");
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "must exit immediately on simultaneous core death: {:?}",
        t0.elapsed()
    );
    assert!(
        !logs.iter().any(|l| l.contains("core event stream closed")),
        "simultaneous core death should not pretend to enter backoff: {logs:?}"
    );

    // Case 2: event stream drops while core lives, then core dies mid-backoff.
    let dir2 = tmp();
    let env2 = isolated_resub_env(dir2.path());
    let rpc2 = spawn_resub_rpc_server().await;
    let mut stage2 = Stage::for_test(rpc2.client.clone());
    stage2.base = dir2.path().to_path_buf();
    stage2.state_dir = dir2.path().to_string_lossy().into_owned();
    stage2.env_vars = env2.vars.clone();

    let drop_sub2 = Arc::new(Notify::new());
    let drop_sub2_d = drop_sub2.clone();
    let close_rpc2_d = rpc2.close.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        drop_sub2_d.notify_one();
        tokio::time::sleep(Duration::from_millis(120)).await;
        close_rpc2_d.notify_one();
    });

    let t1 = Instant::now();
    let (res2, logs2) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with_timing(
            &mut stage2,
            &rpc2.client,
            "core-fake-1",
            &env2,
            None,
            timing,
            || {},
            move || open_fake_subscription(drop_sub2.clone(), None),
        )
    })
    .await;
    assert!(matches!(res2, Err(Fail::Core(_))), "{res2:?}");
    assert!(
        t1.elapsed() >= Duration::from_millis(130) && t1.elapsed() < Duration::from_millis(600),
        "expected exit on core death mid-backoff (~150ms), took {:?}",
        t1.elapsed()
    );
    assert_eq!(
        logs2
            .iter()
            .filter(|l| l.contains("core event stream closed"))
            .count(),
        1,
        "{logs2:?}"
    );
}

/// Real local Unix-socket `Subscription::connect` path: connects directly on
/// the `backlot-events` thread, drops stream 1, fails reconnect 1 transiently,
/// and resubscribes on reconnect 2 using `Subscription::connect`.
#[tokio::test]
async fn subscription_connect_recovers_over_local_socket() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::Notify;

    let sock_dir = TestDir::new_in(Path::new("/tmp"), "bl-sub");
    let sock_path = sock_dir.join("hc.sock");
    let state_dir = tmp();
    let env = isolated_resub_env(state_dir.path());

    let mut ep_env: hc_proto::endpoint::Env = hc_proto::endpoint::Env::new();
    ep_env.insert("HC_SOCKET".into(), sock_path.as_os_str().to_os_string());
    let endpoint =
        hc_proto::endpoint::resolve(&ep_env, None, None, &hc_proto::endpoint::Sys).unwrap();

    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let sub_conn_count = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(Notify::new());
    let drop_sub1 = Arc::new(Notify::new());

    let sub_conn_srv = sub_conn_count.clone();
    let shutdown_srv = shutdown.clone();
    let drop_sub1_srv = drop_sub1.clone();
    tokio::spawn(async move {
        let mut conns = 0usize;
        loop {
            let stream = tokio::select! {
                _ = shutdown_srv.notified() => break,
                res = listener.accept() => match res {
                    Ok((s, _)) => s,
                    Err(_) => break,
                }
            };
            conns += 1;
            if conns == 1 {
                let shutdown_rpc = shutdown_srv.clone();
                tokio::spawn(async move {
                    let (read, mut write) = tokio::io::split(stream);
                    let mut reader = Reader::new(read);
                    let _hello = reader.read_line().await.unwrap().unwrap();
                    let methods = [
                        "terminal.list",
                        "machine.list",
                        "doc.get",
                        "doc.set",
                        "events.subscribe",
                    ];
                    write.write_all(&hello_reply(&methods)).await.unwrap();
                    write.write_all(b"\n").await.unwrap();
                    loop {
                        let frame = tokio::select! {
                            _ = shutdown_rpc.notified() => break,
                            res = reader.read_frame() => match res {
                                Ok(Some(f)) => f,
                                _ => break,
                            }
                        };
                        if frame.channel != 0 || frame.kind != Kind::Data {
                            continue;
                        }
                        let req: Value = serde_json::from_slice(&frame.payload).unwrap();
                        let res = match req["method"].as_str().unwrap_or("") {
                            "terminal.list" => {
                                json!({ "terminals": [], "hidden_finished": 0, "machines": [] })
                            }
                            "machine.list" => json!({ "machines": [] }),
                            "doc.get" => json!({ "value": null, "version": 0 }),
                            "doc.set" => json!({ "version": 1 }),
                            _ => json!(null),
                        };
                        let reply = serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": res,
                        }))
                        .unwrap();
                        let _ = write.write_all(&Frame::data(0, reply).encode()).await;
                    }
                });
            } else {
                let sub_idx = sub_conn_srv.fetch_add(1, Ordering::SeqCst);
                let drop1 = drop_sub1_srv.clone();
                let shut = shutdown_srv.clone();
                tokio::spawn(async move {
                    if sub_idx == 1 {
                        drop(stream);
                        return;
                    }
                    let (read, mut write) = tokio::io::split(stream);
                    let mut reader = Reader::new(read);
                    let _hello = reader.read_line().await.unwrap().unwrap();
                    let mut line = subscribe_hello_reply();
                    line.push(b'\n');
                    write.write_all(&line).await.unwrap();

                    let sub = reader.read_line().await.unwrap().unwrap();
                    let sub_req: Value = serde_json::from_slice(&sub).unwrap();
                    let mut sub_reply = serde_json::to_vec(&json!({
                        "jsonrpc": "2.0",
                        "id": sub_req["id"],
                        "result": { "seq": 1, "terminals": [] },
                    }))
                    .unwrap();
                    sub_reply.push(b'\n');
                    write.write_all(&sub_reply).await.unwrap();

                    if sub_idx == 0 {
                        drop1.notified().await;
                    } else {
                        let mut ev = serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "method": "event",
                            "params": { "seq": 2, "type": "terminal", "data": {} },
                        }))
                        .unwrap();
                        ev.push(b'\n');
                        let _ = write.write_all(&ev).await;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        shut.notify_waiters();
                    }
                });
            }
        }
    });

    let client = hc_proto::client::Client::connect(&endpoint, None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client.clone());
    stage.base = state_dir.path().to_path_buf();
    stage.state_dir = state_dir.path().to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let drop_driver = drop_sub1.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop_driver.notify_one();
    });

    let sub_params = hc_proto::events::SubscribeParams::default();
    let endpoint_cb = endpoint.clone();
    let (res, logs) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with(&mut stage, &client, "core-fake-1", &env, None, move || {
            assert_eq!(std::thread::current().name(), Some("backlot-events"));
            let ep = endpoint_cb.clone();
            let p = sub_params.clone();
            async move { hc_proto::subscribe::Subscription::connect(&ep, None, &p).await }
        })
    })
    .await;

    assert!(matches!(res, Err(Fail::Core(_))), "{res:?}");
    assert_eq!(sub_conn_count.load(Ordering::SeqCst), 3, "{logs:?}");
    assert_eq!(
        logs.iter()
            .filter(|l| l.contains("core event stream closed"))
            .count(),
        1,
        "{logs:?}"
    );
    assert_eq!(
        logs.iter()
            .filter(|l| l.contains("resubscribed to core event stream"))
            .count(),
        1,
        "{logs:?}"
    );
}

/// An async slow `step_daemon` exceeding the core's subscriber `stuck` write
/// timeout keeps the subscription alive, coalesces notifications into one wake,
/// and logs a single `slow step:` line.
#[tokio::test(flavor = "current_thread")]
async fn slow_step_drains_subscription_coalesces_wake_and_logs_duration() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::Notify;

    let dir = tmp();
    let env = isolated_resub_env(dir.path());
    let step_started = Arc::new(Notify::new());
    let burst_done = Arc::new(Notify::new());
    let req_wake_seen = Arc::new(Notify::new());
    let finish_sub = Arc::new(Notify::new());
    let stuck_timed_out = Arc::new(AtomicBool::new(false));
    let sub_thread_join = Arc::new(Mutex::new(None));

    let rpc = spawn_resub_rpc_server_with(
        Some(SlowBacklotSetHook {
            delay: Duration::from_millis(1200),
            started: step_started.clone(),
            release: burst_done.clone(),
        }),
        Some(req_wake_seen.clone()),
    )
    .await;

    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_millis(100),
        backoff_initial: Duration::from_millis(100),
        backoff_max: Duration::from_millis(500),
        slow_step_threshold: Duration::from_millis(500),
    };

    let connects = Arc::new(AtomicUsize::new(0));
    let connects_cb = connects.clone();
    let close_rpc = rpc.close.clone();
    let finish_cb = finish_sub.clone();
    let stuck_cb = stuck_timed_out.clone();
    let join_cb = sub_thread_join.clone();

    let (res, logs) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with_timing(
            &mut stage,
            &rpc.client,
            "core-fake-1",
            &env,
            None,
            timing,
            || {},
            move || {
                let idx = connects_cb.fetch_add(1, Ordering::SeqCst);
                assert_eq!(idx, 0, "slow step must never drop or reconnect the stream");
                spawn_burst_fake_sub(BurstFakeSub {
                    stuck: Duration::from_millis(700),
                    step_started: step_started.clone(),
                    req_wake_seen: req_wake_seen.clone(),
                    close_rpc: close_rpc.clone(),
                    finish_sub: finish_cb.clone(),
                    stuck_timed_out: stuck_cb.clone(),
                    release: Some(burst_done.clone()),
                    join_out: join_cb.clone(),
                })
            },
        )
    })
    .await;

    finish_sub.notify_one();
    if let Some(h) = sub_thread_join.lock().unwrap().take() {
        let _ = h.join();
    }
    assert!(matches!(res, Err(Fail::Core(_))), "{res:?}");
    assert!(!stuck_timed_out.load(Ordering::SeqCst));
    assert_eq!(connects.load(Ordering::SeqCst), 1, "{logs:?}");
    assert!(
        rpc.req_doc_gets.load(Ordering::SeqCst) >= 2,
        "coalesced `plugin.backlot.req` wake must trigger immediate req poll; got {}",
        rpc.req_doc_gets.load(Ordering::SeqCst)
    );
    let polls = rpc.polls.load(Ordering::SeqCst);
    assert!(
        polls <= 10,
        "burst notifications must coalesce, not trigger 200 refreshes; got {polls}"
    );
    let slow_logs: Vec<_> = logs
        .iter()
        .filter(|l| l.starts_with("slow step:"))
        .collect();
    assert_eq!(slow_logs.len(), 1, "{logs:?}");
    assert!(!logs.iter().any(|l| l.contains("core event stream closed")));
    assert!(
        !logs
            .iter()
            .any(|l| l.contains("resubscribed to core event stream"))
    );
}

/// Synchronous blocking (`std::thread::sleep`) inside `step_daemon` freezes the
/// daemon's single-threaded `current_thread` runtime longer than the fake
/// core's short subscriber `stuck` write timeout (700 ms < 1600 ms) while the
/// fake core streams ~24 KB into a 1 KB duplex buffer. Because `backlot-events`
/// runs on its own OS thread and runtime, the stream survives without hitting
/// `stuck`, logs one `slow step:` line, and delivers one coalesced wake once the
/// synchronous step returns.
#[tokio::test(flavor = "current_thread")]
async fn sync_slow_step_drains_subscription_on_os_thread_while_main_thread_blocks() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::Notify;

    let dir = tmp();
    let env = isolated_resub_env(dir.path());
    let step_started = Arc::new(Notify::new());
    let req_wake_seen = Arc::new(Notify::new());
    let finish_sub = Arc::new(Notify::new());
    let stuck_timed_out = Arc::new(AtomicBool::new(false));
    let sub_thread_join = Arc::new(Mutex::new(None));

    let rpc = spawn_resub_rpc_server_with(None, Some(req_wake_seen.clone())).await;
    let mut stage = Stage::for_test(rpc.client.clone());
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();

    let timing = crate::sub_thread::SubTiming {
        tick: Duration::from_secs(5),
        backoff_initial: Duration::from_millis(100),
        backoff_max: Duration::from_millis(500),
        slow_step_threshold: Duration::from_millis(500),
    };

    let blocked_once = Arc::new(AtomicBool::new(false));
    let blocked_cb = blocked_once.clone();
    let started_cb = step_started.clone();

    let connects = Arc::new(AtomicUsize::new(0));
    let connects_cb = connects.clone();
    let close_rpc = rpc.close.clone();
    let finish_cb = finish_sub.clone();
    let stuck_cb = stuck_timed_out.clone();
    let join_cb = sub_thread_join.clone();

    let (res, logs) = crate::stagelog::capture_async(|| {
        crate::daemon::run_loop_with_timing(
            &mut stage,
            &rpc.client,
            "core-fake-1",
            &env,
            None,
            timing,
            move || {
                if !blocked_cb.swap(true, Ordering::SeqCst) {
                    started_cb.notify_one();
                    // Freeze the current-thread Tokio runtime synchronously (> 2x the 700ms stuck limit).
                    std::thread::sleep(Duration::from_millis(1600));
                }
            },
            move || {
                assert_eq!(std::thread::current().name(), Some("backlot-events"));
                let idx = connects_cb.fetch_add(1, Ordering::SeqCst);
                assert_eq!(idx, 0, "sync step must never drop or reconnect the stream");
                spawn_burst_fake_sub(BurstFakeSub {
                    stuck: Duration::from_millis(700),
                    step_started: step_started.clone(),
                    req_wake_seen: req_wake_seen.clone(),
                    close_rpc: close_rpc.clone(),
                    finish_sub: finish_cb.clone(),
                    stuck_timed_out: stuck_cb.clone(),
                    release: None,
                    join_out: join_cb.clone(),
                })
            },
        )
    })
    .await;

    finish_sub.notify_one();
    if let Some(h) = sub_thread_join.lock().unwrap().take() {
        let _ = h.join();
    }
    assert!(matches!(res, Err(Fail::Core(_))), "{res:?}");
    assert!(
        !stuck_timed_out.load(Ordering::SeqCst),
        "fake core must not hit subscriber stuck timeout while main thread sleeps synchronously"
    );
    assert_eq!(connects.load(Ordering::SeqCst), 1, "{logs:?}");
    assert!(
        rpc.req_doc_gets.load(Ordering::SeqCst) >= 2,
        "coalesced `plugin.backlot.req` wake must run right after sync sleep (`tick` is 5s); got {}",
        rpc.req_doc_gets.load(Ordering::SeqCst)
    );
    let polls = rpc.polls.load(Ordering::SeqCst);
    assert!(
        polls <= 10,
        "200 notifications must coalesce into one wake cycle; got {polls}"
    );
    let slow_logs: Vec<_> = logs
        .iter()
        .filter(|l| l.starts_with("slow step:"))
        .collect();
    assert_eq!(slow_logs.len(), 1, "{logs:?}");
    assert!(
        slow_logs[0].contains("1."),
        "expected ~1.6s duration logged: {slow_logs:?}"
    );
    assert!(!logs.iter().any(|l| l.contains("core event stream closed")));
    assert!(
        !logs
            .iter()
            .any(|l| l.contains("resubscribed to core event stream"))
    );
}
