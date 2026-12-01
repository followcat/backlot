//! B4 slice 2: a studio can name a machine, and its role terminals launch
//! there. A machine studio records `machine` on `studio.created`, launches
//! with `terminal.run{on: "host-b"}`, records the qualified `host-b/t7`
//! address, and addresses every later call with it; a studio with no
//! machine is unchanged. Old ledgers replay with no machine. All on the
//! fake core — never a real one (the guard denies `hc`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::event::EventKind;
use backlot_model::state::StudioState;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::cli_testkit::{CAST_TOML, fixture, ok, scratch};
use crate::daemon::Stage;
use crate::reconcile::LiveTerminal;
use crate::server_fake_core::FakeHcCore;
use crate::test_support::TestDir;

// ---------------------------------------------------------------------
// Scratch studios: one with a machine, one without.
// ---------------------------------------------------------------------

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-machine-{name}"))
}

fn studio_dir(base: &Path, name: &str) -> PathBuf {
    crate::store::studio_dir(base, name)
}

fn actor() -> backlot_model::event::ActorIdentity {
    backlot_model::event::ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// A studio with one task, a cast and (optionally) a machine. `no_git`
/// keeps the test off a real repository.
fn seed(dir: &Path, machine: Option<&str>) {
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    let repo = dir.join("repo").to_string_lossy().into_owned();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: repo.clone(),
        members: Vec::new(),
        no_git: true,
        mode: backlot_model::event::StudioMode::Standard,
        roles: Box::new(backlot_model::event::RoleConfigs {
            producer: actor(),
            director: actor(),
            writer: actor(),
            supervisor: None,
        }),
        candidates: vec![backlot_model::event::Candidate {
            name: "actor-a".into(),
            runner: actor().runner,
            runner_version: None,
            model: actor().model,
            effort: actor().effort,
            permission_profile: actor().permission_profile,
            long_job: false,
        }],
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: backlot_model::event::DesignGate::Off,
        machine: machine.map(String::from),
    };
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
        (
            "director",
            backlot_model::testkit::task_created("t1", "feature", 1),
        ),
    ] {
        crate::store::append(dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
}

fn state_of(dir: &Path) -> StudioState {
    crate::store::load_state(dir).unwrap()
}

fn nothing_blocked() -> std::collections::BTreeSet<(String, String)> {
    std::collections::BTreeSet::new()
}

fn live_terminal(name: &str, address: &str, dir: &Path) -> LiveTerminal {
    LiveTerminal {
        name: name.into(),
        address: address.into(),
        created_ms: 0,
        argv: Vec::new(),
        cwd: dir.join("repo").to_string_lossy().into_owned(),
        labels: BTreeMap::new(),
        status: None,
        waiting_for_person: false,
        activity_revision: None,
        pid: None,
    }
}

/// A stage whose `client` talks to `core`'s Unix socket.
async fn stage_on(core: &FakeHcCore, base: &Path) -> Stage {
    core.script_state_dir("/home/user/.local/state\n");
    let endpoint = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: base.to_path_buf(),
        config: base.join("config.toml"),
    });
    let client = Client::connect(&endpoint, None)
        .await
        .expect("connect the fake core");
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.exe_dir = base.join("exe").to_string_lossy().into_owned();
    stage.path_env = "/usr/bin:/bin".into();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage
}

/// Launch the studio's producer and answer the address the ledger
/// records — the whole point of a machine launch.
async fn launch_producer(stage: &Stage, dir: &Path) -> String {
    let state = state_of(dir);
    let start = match crate::reconcile::reconcile("acme", &state, &BTreeMap::new(), 10_000)
        .into_iter()
        .find(|a| matches!(a, crate::reconcile::Action::Start(s) if s.role == "producer"))
    {
        Some(crate::reconcile::Action::Start(start)) => start,
        other => panic!("no producer start: {other:?}"),
    };
    stage
        .act(
            "acme",
            dir,
            &state,
            &crate::reconcile::Action::Start(start),
            &mut true,
            &nothing_blocked(),
        )
        .await
        .unwrap();
    state_of(dir).roles["producer"].terminal.clone().unwrap()
}

// ---------------------------------------------------------------------
// `studio new --machine` records the machine.
// ---------------------------------------------------------------------

#[test]
fn studio_new_machine_records_the_machine() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo /home/user/acme-shop --cast {cast} --machine host-b"
        ),
    );
    let dir = studio_dir(&scratch.dir, "acme-shop");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    match &events[0].kind {
        EventKind::StudioCreated { machine, .. } => {
            assert_eq!(machine.as_deref(), Some("host-b"), "machine is recorded");
        }
        other => panic!("wrong event: {other:?}"),
    }
    let state = state_of(&dir);
    assert_eq!(
        state.studio.as_ref().unwrap().machine.as_deref(),
        Some("host-b"),
        "the reduced config carries the machine"
    );
    // `status` shows it.
    let status = ok(&env, "status");
    assert!(
        status.contains("machine host-b"),
        "status shows it: {status}"
    );
}

/// A `--machine` without a name is a usage error.
#[test]
fn studio_new_machine_needs_a_name() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    let err = crate::cli::run(
        &[
            "studio".into(),
            "new".into(),
            "--title".into(),
            "Shop".into(),
            "--repo".into(),
            "/home/user/acme-shop".into(),
            "--cast".into(),
            cast,
            "--machine".into(),
        ],
        &env,
    );
    assert!(matches!(err, Err(crate::cli::Fail::Usage(_))), "{err:?}");
}

/// The summary row carries the machine, and none for a hub studio.
#[test]
fn the_summary_shows_the_machine() {
    let root = tmp("summary");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"));
    let state = state_of(&dir);
    let s = backlot_model::summary::summary(
        &[("acme".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    assert_eq!(s.studios[0].machine.as_deref(), Some("host-b"));

    let root2 = tmp("summary-hub");
    let dir2 = studio_dir(&root2, "acme");
    seed(&dir2, None);
    let s2 = backlot_model::summary::summary(
        &[("acme".into(), state_of(&dir2))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    assert_eq!(s2.studios[0].machine, None, "a hub studio has none");
}

// ---------------------------------------------------------------------
// A launch on a machine studio: `terminal.run{on}` and `host-b/t7`.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_machine_launch_sends_on_and_records_the_qualified_address() {
    let root = tmp("launch");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;

    let terminal = launch_producer(&stage, &dir).await;

    // `terminal.run` carried `on: "host-b"`.
    let runs = core.calls_to("terminal.run");
    assert_eq!(runs.len(), 1, "one terminal.run");
    assert_eq!(runs[0].params["on"], "host-b", "run is on the machine");

    // The ledger records the qualified address the core answered.
    assert!(
        terminal.starts_with("host-b/"),
        "the recorded address is machine-qualified: {terminal}"
    );
}

#[tokio::test]
async fn a_hub_launch_sends_no_on_and_records_a_bare_address() {
    let root = tmp("launch-hub");
    let dir = studio_dir(&root, "acme");
    seed(&dir, None);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;

    let terminal = launch_producer(&stage, &dir).await;

    let runs = core.calls_to("terminal.run");
    assert_eq!(runs.len(), 1);
    assert!(runs[0].params["on"].is_null(), "a hub launch has no `on`");
    assert!(
        !terminal.contains('/'),
        "a hub terminal address is bare: {terminal}"
    );
}

// ---------------------------------------------------------------------
// Every later call addresses `host-b/t7`.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_machine_screen_sample_reads_the_qualified_terminal() {
    let root = tmp("sample");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let terminal = launch_producer(&stage, &dir).await;
    let state = state_of(&dir);
    let term = live_terminal("bl-acme-producer", &terminal, &dir);
    let watched = crate::sample::Watched {
        dir: &dir,
        state: &state,
        role: "producer",
        runner: "fake",
        term: &term,
    };
    stage.sample_work("acme", &watched, 10_000).await.unwrap();

    let reads = core.calls_to("terminal.read");
    assert_eq!(reads.len(), 1, "one read");
    assert_eq!(
        reads[0].params["terminal"], terminal,
        "the read addresses the launched machine terminal"
    );
    assert!(terminal.starts_with("host-b/"), "{terminal}");
}

#[tokio::test]
async fn a_machine_send_uses_the_qualified_address() {
    let root = tmp("send");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let terminal = launch_producer(&stage, &dir).await;
    stage
        .driver
        .send(&stage.client, &terminal, "hello")
        .await
        .unwrap();
    let sends = core.calls_to("terminal.send");
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].params["terminal"], terminal);
    assert_eq!(sends[0].params["text"], "hello");
    assert!(terminal.starts_with("host-b/"), "{terminal}");
}

#[tokio::test]
async fn a_machine_kill_and_rm_use_the_qualified_address() {
    let root = tmp("kill");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let terminal = launch_producer(&stage, &dir).await;
    assert!(terminal.starts_with("host-b/"), "{terminal}");
    stage.remove(&terminal).await.unwrap();
    assert_eq!(core.killed(), vec![terminal.clone()]);
    assert_eq!(core.rms(), vec![terminal]);
}

// ---------------------------------------------------------------------
// Old ledger replay is unchanged: a `studio.created` with no `machine`.
// ---------------------------------------------------------------------

#[test]
fn an_old_ledger_replays_with_no_machine() {
    // An event with no machine serializes with no `machine` key — the
    // exact shape a ledger wrote before B4 — and parses back to `None`,
    // so old ledgers replay unchanged.
    let event = backlot_model::testkit::ev(
        1,
        "user",
        EventKind::StudioCreated {
            studio_kind: None,
            title: "acme".into(),
            repo: "/home/user/acme".into(),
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
            limits: Default::default(),
            max_actors: backlot_model::event::default_max_actors(),
            push: Default::default(),
            design_gate: backlot_model::event::DesignGate::Off,
            machine: None,
        },
    );
    let line = serde_json::to_string(&event).unwrap();
    assert!(
        !line.contains("\"machine\""),
        "a hub studio writes no machine key: {line}"
    );
    let parsed: backlot_model::Event = serde_json::from_str(&line).expect("reparse");
    let mut state = StudioState::default();
    backlot_model::state::apply(&mut state, &parsed);
    assert_eq!(
        state.studio.as_ref().unwrap().machine,
        None,
        "an old ledger has no machine"
    );
}

/// A machine name becomes `on` and the address prefix, so an empty name
/// or one with `/` is refused before anything is recorded.
#[test]
fn studio_new_refuses_a_bad_machine_name() {
    for good in ["host-b", "host-b.lan", "B4_box", "7"] {
        assert!(crate::cli::valid_machine_name(good), "{good}");
    }
    for bad in [
        "",
        "host-b/t7",
        "/t7",
        "-x",
        ".x",
        "a b",
        "a\nb",
        &"m".repeat(65),
    ] {
        assert!(!crate::cli::valid_machine_name(bad), "{bad:?}");
    }
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    for arg in ["--machine=", "--machine=host-b/t7"] {
        let err = crate::cli::run(
            &[
                "studio".into(),
                "new".into(),
                "--title".into(),
                "Shop".into(),
                "--repo".into(),
                "/home/user/acme-shop".into(),
                "--cast".into(),
                cast.clone(),
                arg.into(),
            ],
            &env,
        );
        assert!(
            matches!(err, Err(crate::cli::Fail::Usage(_))),
            "{arg}: {err:?}"
        );
    }
}

/// `bin` is a valid hub studio name, but is reserved when `--machine` is set
/// because `<state>/backlot/remote/bin/backlot` holds the machine's binary.
#[test]
fn studio_new_refuses_bin_for_machine_studio() {
    let (scratch, mut env) = scratch();
    env.vars.remove("BACKLOT_STUDIO");
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    for dry in [false, true] {
        let mut args = vec![
            "studio".into(),
            "new".into(),
            "--studio".into(),
            "bin".into(),
            "--title".into(),
            "Bin".into(),
            "--repo".into(),
            "/home/user/acme-shop".into(),
            "--cast".into(),
            cast.clone(),
            "--machine".into(),
            "host-b".into(),
        ];
        if dry {
            args.push("--dry-run".into());
        }
        let err = crate::cli::run(&args, &env).unwrap_err();
        assert!(
            matches!(err, crate::cli::Fail::Refused(ref m) if m.contains("reserved")),
            "dry={dry}: {err:?}"
        );
    }
}
