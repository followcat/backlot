//! B4 slice 3: git and work areas on the machine. A machine studio finds
//! its base once, clones its repo there, and lays its worktrees on the
//! machine through `machine.exec{on}`; `deliver` resolves its range there,
//! `prune`/`delete` clean up there, and the WorkArea liveness source reads
//! the machine's `git status` hash (no `.git/index` mtime). A hub studio is
//! unchanged: the same local git, no `machine.exec`. All on the fake core —
//! never a real machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::state::StudioState;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::daemon::Stage;
use crate::server_fake_core::{ExecScript, FakeHcCore};
use crate::test_support::TestDir;

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-machine-git-{name}"))
}

fn studio_dir(base: &Path, name: &str) -> PathBuf {
    crate::store::studio_dir(base, name)
}

fn actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// A studio bound to `repo` (a path on the machine) with one task and a
/// cast; `machine` = `Some("host-b")` makes it a machine studio.
fn seed(dir: &Path, machine: Option<&str>, repo: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: repo.to_string(),
        members: Vec::new(),
        no_git: false,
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
            tier: None,
            long_job: false,
        }],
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
        machine: machine.map(String::from),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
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
        (
            "director",
            EventKind::TaskCast {
                task: "t1".into(),
                candidate: "actor-a".into(),
                actor: actor(),
                reason: "picked".into(),
                tier_override: false,
                priority: None,
            },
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

async fn stage_on(core: &FakeHcCore, base: &Path) -> Stage {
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

fn nothing_blocked() -> std::collections::BTreeSet<(String, String)> {
    std::collections::BTreeSet::new()
}

/// Script the machine: the state dir, the clone succeeding, the integration
/// and task worktree calls succeeding, and the various probes reporting a
/// git work tree.
fn script_machine(core: &FakeHcCore, state_dir: &str) {
    core.script_backlot_match(state_dir);
    // The clone target's pre-clone probe (`--no-optional-locks rev-parse
    // --is-inside-work-tree`) reports "no repository yet", so the clone
    // runs; it is scripted first and matched before the general answer.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![
            "git".into(),
            "-C".into(),
            "/home/user/.local/state/backlot/remote/acme/repo".into(),
            "--no-optional-locks".into(),
            "rev-parse".into(),
        ]),
        line: None,
        stdout: String::new(),
        stderr: "fatal: not a git repository".into(),
        code: 128,
        timed_out: false,
        truncated: false,
        once: false,
    });
    // Every other `git -C …` probe answers `true` (a work tree), and the
    // worktree/status/branch steps exit 0.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "-C".into()]),
        line: None,
        stdout: "true\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "clone".into()]),
        line: None,
        stdout: String::new(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
}

fn start_of(dir: &Path, role: &str) -> Option<crate::reconcile::Start> {
    let state = state_of(dir);
    crate::reconcile::reconcile("acme", &state, &BTreeMap::new(), 10_000)
        .into_iter()
        .find_map(|a| match a {
            crate::reconcile::Action::Start(s) if s.role == role => Some(s),
            _ => None,
        })
}

async fn act_start(stage: &Stage, dir: &Path, role: &str) {
    let state = state_of(dir);
    let start = start_of(dir, role).unwrap_or_else(|| panic!("no {role} start"));
    let mut slot = true;
    stage
        .act(
            "acme",
            dir,
            &state,
            &crate::reconcile::Action::Start(start),
            &mut slot,
            &nothing_blocked(),
        )
        .await
        .unwrap();
}

// ---------------------------------------------------------------------
// `ensure` on a machine studio: base once, recorded, cloned once, every
// git call on the machine, worktrees under the base, no hub git.
// ---------------------------------------------------------------------

#[tokio::test]
async fn ensure_on_a_machine_finds_the_base_records_it_clones_once_and_runs_git_there() {
    let root = tmp("ensure");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core, "/home/user/.local/state");
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "director").await;

    // The base was found once, with one `sh -c` line, and recorded.
    let execs = core.execs();
    let state_probe: Vec<_> = execs
        .iter()
        .filter(|e| e.line.as_deref() == Some(crate::workareas::state_dir_sh()))
        .collect();
    assert_eq!(state_probe.len(), 1, "the state dir is found once");
    assert_eq!(state_probe[0].on.as_deref(), Some("host-b"));
    assert!(
        state_probe[0].argv.is_empty(),
        "the probe is a shell line only"
    );

    let state = state_of(&dir);
    assert_eq!(
        state.studio.as_ref().unwrap().worker_dir.as_deref(),
        Some("/home/user/.local/state/backlot/remote/acme/"),
        "the base is recorded on the hub"
    );

    // The clone was issued once, on the machine, from the bound repo into
    // the base's `repo`.
    let clones: Vec<_> = execs
        .iter()
        .filter(|e| e.argv.get(1).map(String::as_str) == Some("clone"))
        .collect();
    assert_eq!(clones.len(), 1, "one clone");
    assert_eq!(clones[0].on.as_deref(), Some("host-b"));
    assert_eq!(
        clones[0].argv,
        vec![
            "git".to_string(),
            "clone".to_string(),
            "/home/user/acme-shop".to_string(),
            "/home/user/.local/state/backlot/remote/acme/repo".to_string(),
        ]
    );

    // Every git call carried `on: "host-b"`.
    let git_calls: Vec<_> = execs
        .iter()
        .filter(|e| e.argv.first().map(String::as_str) == Some("git"))
        .collect();
    assert!(!git_calls.is_empty(), "git ran");
    assert!(
        git_calls.iter().all(|e| e.on.as_deref() == Some("host-b")),
        "every git call is on the machine: {git_calls:?}"
    );

    // The worktrees were created under the machine base.
    let adds: Vec<_> = git_calls
        .iter()
        .filter(|e| e.argv.iter().any(|a| a == "add"))
        .collect();
    assert!(!adds.is_empty(), "a worktree was added");
    assert!(
        adds.iter().any(|e| e
            .argv
            .iter()
            .any(|a| a.starts_with("/home/user/.local/state/backlot/remote/acme/"))),
        "the worktree sits under the machine base: {adds:?}"
    );
}

#[tokio::test]
async fn a_recorded_base_is_not_asked_for_again() {
    let root = tmp("replay");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    // A prior `ensure` recorded the base on the hub ledger.
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::StudioWorker {
                    path: "/home/user/.local/state/backlot/remote/acme/".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core, "/home/user/other");
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "director").await;

    let probes: Vec<_> = core
        .execs()
        .into_iter()
        .filter(|e| e.line.as_deref() == Some(crate::workareas::state_dir_sh()))
        .collect();
    assert!(
        probes.is_empty(),
        "a replay reads the recorded base and never calls the machine for it"
    );
    let state = state_of(&dir);
    assert_eq!(
        state.studio.as_ref().unwrap().worker_dir.as_deref(),
        Some("/home/user/.local/state/backlot/remote/acme/"),
        "the same path as the record"
    );
}

#[tokio::test]
async fn a_hub_studio_runs_local_git_and_no_machine_exec() {
    let root = tmp("hub");
    let dir = studio_dir(&root, "acme");
    seed(&dir, None, "/home/user/acme-shop");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core, "/home/user/.local/state");
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "director").await;

    assert!(
        core.execs().is_empty(),
        "a hub studio makes no machine.exec"
    );
    let state = state_of(&dir);
    assert_eq!(
        state.studio.as_ref().unwrap().worker_dir,
        None,
        "a hub studio has no machine base"
    );
}

// ---------------------------------------------------------------------
// A launch of a machine studio's actor passes the machine work-area path
// as `terminal.run.cwd`.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_machine_actor_launch_passes_the_machine_work_area_cwd() {
    let root = tmp("launch-cwd");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core, "/home/user/.local/state");
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let runs = core.calls_to("terminal.run");
    assert_eq!(runs.len(), 1, "one launch");
    let cwd = runs[0].params["cwd"].as_str().unwrap();
    assert_eq!(
        cwd, "/home/user/.local/state/backlot/remote/acme/work/t1",
        "the actor launches in the machine work area"
    );
    assert_eq!(runs[0].params["on"], "host-b");
}

// ---------------------------------------------------------------------
// `deliver` resolves its range through the machine.
// ---------------------------------------------------------------------

#[tokio::test]
async fn deliver_resolves_its_range_through_the_machine() {
    let root = tmp("range");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    // Record the machine base so the range gate uses it without a base probe.
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::StudioWorker {
                    path: "/home/user/.local/state/backlot/remote/acme/".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    // `rev-parse` (both `-C` and the bare form `range::rev_parse` uses)
    // answers a sha with exit 0. `merge-base --is-ancestor` says "no" first
    // (a non-empty range) then "yes" (the branch check); two `once` scripts
    // deliver that order.
    for prefix in [
        vec!["git".to_string(), "-C".to_string()],
        vec!["git".to_string(), "rev-parse".to_string()],
    ] {
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(prefix),
            line: None,
            stdout: "sha-x\n".into(),
            stderr: String::new(),
            code: 0,
            timed_out: false,
            truncated: false,
            once: false,
        });
    }
    for code in [1, 0] {
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(vec!["git".into(), "merge-base".into()]),
            line: None,
            stdout: String::new(),
            stderr: String::new(),
            code,
            timed_out: false,
            truncated: false,
            once: true,
        });
    }

    // The deliver gate runs `rev-parse`/`merge-base` on `host-b`. The git
    // seam is blocking and the test runtime is current-thread, so the
    // check runs off-thread (exactly as the stage's tick does) — the
    // client's pump keeps running on the runtime meanwhile.
    let state = state_of(&dir);
    let client = client_of(&core).await;
    let wroot = crate::cli::work_root(&state, &dir);
    let resolved = tokio::task::spawn_blocking(move || {
        let driver = crate::remote_git::driver_for(
            state.studio.as_ref(),
            crate::driver::shared_git(),
            Some(&client),
        );
        crate::range::check_range_with(&*driver, &wroot, "acme", "t1", &state, "main..HEAD")
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resolved, "sha-x..sha-x");

    let execs = core.execs();
    assert!(
        execs.iter().all(|e| e.on.as_deref() == Some("host-b")),
        "the range resolved on the machine: {execs:?}"
    );
    assert!(
        execs
            .iter()
            .filter(|e| e.argv.first().map(String::as_str) == Some("git"))
            .all(
                |e| e.cwd.as_deref() == Some("/home/user/.local/state/backlot/remote/acme/work/t1")
            ),
        "git ran in the machine work area: {execs:?}"
    );
}

async fn client_of(core: &FakeHcCore) -> Client {
    let endpoint = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: core.socket.with_extension("state"),
        config: core.socket.with_extension("config.toml"),
    });
    Client::connect(&endpoint, None).await.expect("connect")
}

// ---------------------------------------------------------------------
// `timed_out` or `truncated` from `machine.exec` is an error, not success.
// ---------------------------------------------------------------------

#[test]
fn a_timed_out_machine_exec_is_a_failure_not_a_git_success() {
    let out = crate::remote_git::git_out(
        Ok(hc_proto::exec::ExecResult {
            stdout: hc_proto::base64::encode(b"partial"),
            stderr: String::new(),
            code: Some(0),
            signal: None,
            timed_out: true,
            truncated: false,
            ms: 60_000,
        }),
        &["status", "--porcelain"],
    );
    assert_ne!(out.code, 0, "a timed-out git call is not a success");
    assert!(out.stderr.contains("timed out"), "{}", out.stderr);
    assert!(
        out.stdout.is_empty(),
        "no partial output is read as a result"
    );
}

#[test]
fn a_truncated_machine_exec_is_a_failure_not_a_git_success() {
    let out = crate::remote_git::git_out(
        Ok(hc_proto::exec::ExecResult {
            stdout: hc_proto::base64::encode(b"long output"),
            stderr: String::new(),
            code: Some(0),
            signal: None,
            timed_out: false,
            truncated: true,
            ms: 12,
        }),
        &["status", "--porcelain"],
    );
    assert_ne!(out.code, 0, "a truncated git call is not a success");
    assert!(out.stderr.contains("truncated"), "{}", out.stderr);
    assert!(
        out.stdout.is_empty(),
        "no partial output is read as a result"
    );
}

// ---------------------------------------------------------------------
// Liveness: a changed `git status --porcelain` on the machine moves the
// WorkArea source; with no `.git/index` mtime available, the status hash
// alone clears a stall.
// ---------------------------------------------------------------------

#[test]
fn a_machine_status_hash_change_alone_clears_a_stall() {
    use crate::liveness::{Evidence, ObserveInput};
    use crate::liveness_diff::WorkAreaSnap;

    // A machine role's sample carries no mtime (a machine path cannot be
    // stat'd on the hub) — only HEAD and a status hash.
    let roots = vec![PathBuf::from(
        "/home/user/.local/state/backlot/remote/acme/work/t1",
    )];
    let snap = |hash: u64| WorkAreaSnap {
        head_sig: "head".into(),
        index_mtime_ns: None,
        status_hash: Some(hash),
    };
    let clean = snap(1);
    let dirty = snap(2);

    let input = |now_ms: u64| ObserveInput {
        now_ms,
        runner: "claude",
        eligible: true,
        raw_screen: "s",
        raw_same_since_ms: now_ms,
        signal: None,
        terminal_working: false,
        activity_revision: None,
        local_machine: false,
        work_area_remote: true,
        pid: None,
        work_roots: &roots,
        ledger: None,
    };
    let mut git = |_: &[&str], _: &str| crate::workareas::GitOut {
        code: -1,
        stdout: String::new(),
        stderr: "unused".into(),
    };

    // First observation: the clean sample.
    let first = input(1_000);
    let first_read = clean.clone();
    let mut ev = Evidence::new(
        &first,
        &|_| Vec::new(),
        &move |_, _, _| first_read.clone(),
        &mut git,
    );
    // Raise a stall at 1_000 (the caller marks it), then observe a changed
    // status hash at 2_000 with *no* mtime — the status hash is the only
    // source that can move.
    ev.mark_raised(1_000);
    let second = input(2_000);
    let second_read = dirty.clone();
    ev.observe(
        &second,
        &|_| Vec::new(),
        &move |_, _, _| second_read.clone(),
        &mut git,
    );
    assert_eq!(
        ev.clear_reason(1_000, 2_000),
        Some("work area changed"),
        "the status hash alone clears the stall, with no mtime signal"
    );
}

// ---------------------------------------------------------------------
// `prune` and `delete` remove a machine studio's worktrees through
// `machine.exec{on}`, under the machine base.
// ---------------------------------------------------------------------

/// A scripted `machine.exec` bridge: records every call and answers a
/// fixed table, so prune/delete can run without a live runtime.
fn recording_bridge(
    calls: std::sync::Arc<std::sync::Mutex<Vec<hc_proto::exec::ExecParams>>>,
) -> crate::remote_git::ExecBridge {
    std::sync::Arc::new(move |params: hc_proto::exec::ExecParams| {
        calls.lock().unwrap().push(params.clone());
        // `git -C … rev-parse --is-inside-work-tree` proves a work tree; a
        // `worktree list` names the studio's two worktrees; everything else
        // is a clean exit.
        let argv = params.argv.clone();
        let stdout = if argv.iter().any(|a| a == "--porcelain") && argv.iter().any(|a| a == "list")
        {
            "worktree /home/user/.local/state/backlot/remote/acme/repo\n\
             branch refs/heads/main\n\n\
             worktree /home/user/.local/state/backlot/remote/acme/work/integration\n\
             branch refs/heads/backlot/acme/integration\n\n\
             worktree /home/user/.local/state/backlot/remote/acme/work/t1\n\
             branch refs/heads/backlot/acme/t1\n"
                .to_string()
        } else if argv.iter().any(|a| a == "--is-inside-work-tree") {
            "true\n".into()
        } else if argv.iter().any(|a| a == "branch") {
            "backlot/acme/t1\n".into()
        } else {
            String::new()
        };
        Ok(hc_proto::exec::ExecResult {
            stdout: hc_proto::base64::encode(stdout.as_bytes()),
            stderr: String::new(),
            code: Some(0),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 1,
        })
    })
}

#[tokio::test]
async fn prune_removes_machine_worktrees_through_machine_exec() {
    let root = tmp("prune");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    // Record the machine base, then finish the studio and abandon the task
    // so prune may touch its trees.
    for kind in [
        EventKind::StudioWorker {
            path: "/home/user/.local/state/backlot/remote/acme/".into(),
        },
        backlot_model::testkit::task_state(
            "t1",
            backlot_model::event::TaskStateChange::Abandoned,
            "done",
        ),
        EventKind::StudioFinished {
            reason: "done".into(),
        },
    ] {
        crate::store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: NewEvent::new(EventBy::role("stage"), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }

    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let bridge = recording_bridge(std::sync::Arc::clone(&calls));
    let driver =
        crate::driver::HcRemoteDriver::with_exec("host-b", crate::driver::shared_git(), bridge);
    let report =
        crate::prune::report_with(&driver, &root, Some("acme".into()), false, false, false)
            .unwrap();
    assert_eq!(report.studios.len(), 1);

    let calls = calls.lock().unwrap();
    // Every call went to `host-b`.
    assert!(
        calls.iter().all(|c| c.on.as_deref() == Some("host-b")),
        "prune ran on the machine"
    );
    // A `worktree remove` named a machine worktree under the base.
    assert!(
        calls.iter().any(|c| c.argv.iter().any(|a| a == "remove")
            && c.argv
                .iter()
                .any(|a| a.starts_with("/home/user/.local/state/backlot/remote/acme/work/"))),
        "a machine worktree was removed: {calls:?}"
    );
}

#[tokio::test]
async fn delete_prunes_machine_worktrees_through_machine_exec() {
    let root = tmp("delete");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop");
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::StudioWorker {
                    path: "/home/user/.local/state/backlot/remote/acme/".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let bridge = recording_bridge(std::sync::Arc::clone(&calls));
    let state = state_of(&dir);
    let driver =
        crate::driver::HcRemoteDriver::with_exec("host-b", crate::driver::shared_git(), bridge);
    let dir_in = dir.clone();
    let by = EventBy::role("user");
    let steps = {
        let mut git = crate::driver::MachineDriver::git(&driver);
        let cfg = state.studio.as_ref().unwrap();
        let (plan, _steps) = crate::prune::plan(&mut **git, cfg);
        // On its own, `plan` only proves the work tree — enough to show the
        // probe went to the machine; `prune_studio_tree` then removes the
        // tree (remote: its existence is on the machine, not the hub).
        let repos = match plan {
            crate::prune::Plan::Repos(r) => r,
            crate::prune::Plan::NotWorkTree => Vec::new(),
        };
        let base = crate::remote_git::work_base(Some(cfg), &dir_in).unwrap();
        let mut steps = Vec::new();
        for repo in &repos {
            steps.extend(
                crate::prune::prune_studio_tree(
                    &mut **git, "acme", &base, repo, None, false, false, true,
                )
                .unwrap_or_default(),
            );
        }
        let _ = by;
        steps
    };
    let _ = steps;

    let calls = calls.lock().unwrap();
    assert!(
        calls.iter().all(|c| c.on.as_deref() == Some("host-b")),
        "delete's prune ran on the machine"
    );
    assert!(
        calls.iter().any(|c| c.argv.iter().any(|a| a == "remove")),
        "a machine worktree was removed: {calls:?}"
    );
}

#[tokio::test]
async fn machine_audit_task_branches_at_delivery_end_and_falls_back_on_missing_sha() {
    // Case A: delivery end commit resolves on the machine -> worktree branches at that commit.
    {
        let root = tmp("audit-end");
        let dir = studio_dir(&root, "acme");
        std::fs::create_dir_all(&dir).unwrap();
        let sup_actor = ActorIdentity {
            model: "model-s".into(),
            ..actor()
        };
        let created = EventKind::StudioCreated {
            studio_kind: None,
            title: "acme".into(),
            repo: "/home/user/acme-shop".into(),
            members: Vec::new(),
            no_git: false,
            mode: backlot_model::event::StudioMode::Standard,
            roles: Box::new(backlot_model::event::RoleConfigs {
                producer: actor(),
                director: actor(),
                writer: actor(),
                supervisor: Some(backlot_model::event::SupervisorConfig {
                    actor: sup_actor,
                    consult_cap: 2,
                    review: Default::default(),
                }),
            }),
            candidates: vec![backlot_model::event::Candidate {
                name: "actor-a".into(),
                runner: actor().runner,
                runner_version: None,
                model: actor().model,
                effort: actor().effort,
                permission_profile: actor().permission_profile,
                tier: None,
                long_job: false,
            }],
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
            machine: Some("host-b".into()),
            compaction: Default::default(),
            park_after_s: backlot_model::park::default_park_after_s(),
        };
        let plan_dir = dir.join("plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(plan_dir.join("t2-acc.md"), "# Audit\n").unwrap();
        let end_sha = "1111111111111111111111111111111111111111";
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
            (
                "director",
                EventKind::TaskCast {
                    task: "t1".into(),
                    candidate: "actor-a".into(),
                    actor: actor(),
                    reason: "picked".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            (
                "actor-t1-c1",
                EventKind::TaskDelivered {
                    task: "t1".into(),
                    delivery: 1,
                    actor: actor(),
                    commits: format!("0000000000000000000000000000000000000000..{end_sha}"),
                    report: "reports/t1-d1.md".into(),
                    requirement_version: 1,
                    checks: Vec::new(),
                    usage: None,
                },
            ),
            (
                "director",
                EventKind::TaskReviewed {
                    task: "t1".into(),
                    delivery: 1,
                    reviewer: "director".into(),
                    verdict: backlot_model::event::Verdict::Accepted,
                    conclusion: "ok".into(),
                    findings: Vec::new(),
                    upstream_changes: Vec::new(),
                    follow_ups: Vec::new(),
                    supervised: true,
                },
            ),
            (
                "stage",
                EventKind::TaskCreated {
                    task: "t2".into(),
                    title: "Supervise t1 d1".into(),
                    task_kind: "audit".into(),
                    requirement_version: 1,
                    acceptance: "plan/t2-acc.md".into(),
                    dependencies: Vec::new(),
                    follow_up_for: None,
                },
            ),
            (
                "stage",
                EventKind::TaskCast {
                    task: "t2".into(),
                    candidate: "supervisor".into(),
                    actor: ActorIdentity {
                        model: "model-s".into(),
                        permission_profile: "readonly".into(),
                        ..actor()
                    },
                    reason: "supervise t1 delivery 1".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 6,
                    audit_task: "t2".into(),
                },
            ),
        ] {
            crate::store::append(&dir, |_, _| {
                Ok::<_, std::convert::Infallible>(crate::store::Pending {
                    event: NewEvent::new(EventBy::role(role), kind),
                    files: Vec::new(),
                })
            })
            .unwrap();
        }

        let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
        // Branches do not exist yet (`rev-parse --verify --quiet refs/heads/...` returns 1).
        for br in ["integration", "t2"] {
            core.script_exec(ExecScript {
                on: Some("host-b".into()),
                argv_prefix: Some(vec![
                    "git".into(),
                    "-C".into(),
                    "/home/user/.local/state/backlot/remote/acme/repo".into(),
                    "rev-parse".into(),
                    "--verify".into(),
                    "--quiet".into(),
                    format!("refs/heads/backlot/acme/{br}"),
                ]),
                line: None,
                stdout: String::new(),
                stderr: String::new(),
                code: 1,
                timed_out: false,
                truncated: false,
                once: false,
            });
        }
        // `worktree list` reports none yet, and the commit verify succeeds.
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(vec![
                "git".into(),
                "-C".into(),
                "/home/user/.local/state/backlot/remote/acme/repo".into(),
                "worktree".into(),
                "list".into(),
            ]),
            line: None,
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
            timed_out: false,
            truncated: false,
            once: false,
        });
        script_machine(&core, "/home/user/.local/state");
        let stage = stage_on(&core, &root).await;

        act_start(&stage, &dir, "actor-t2-c1").await;

        let runs = core.calls_to("terminal.run");
        assert_eq!(runs.len(), 1);
        let execs = core.execs();
        assert!(
            execs.iter().any(|e| {
                e.on.as_deref() == Some("host-b")
                    && e.argv
                        == vec![
                            "git",
                            "-C",
                            "/home/user/.local/state/backlot/remote/acme/repo",
                            "worktree",
                            "add",
                            "-b",
                            "backlot/acme/t2",
                            "/home/user/.local/state/backlot/remote/acme/work/t2",
                            end_sha,
                        ]
            }),
            "expected machine audit worktree add at {end_sha}, got: {execs:?}"
        );
    }

    // Case B: missing delivery commit on the machine falls back to integration and notes it in mirrored acceptance.
    {
        let root = tmp("audit-fallback");
        let dir = studio_dir(&root, "acme");
        std::fs::create_dir_all(&dir).unwrap();
        let sup_actor = ActorIdentity {
            model: "model-s".into(),
            ..actor()
        };
        let created = EventKind::StudioCreated {
            studio_kind: None,
            title: "acme".into(),
            repo: "/home/user/acme-shop".into(),
            members: Vec::new(),
            no_git: false,
            mode: backlot_model::event::StudioMode::Standard,
            roles: Box::new(backlot_model::event::RoleConfigs {
                producer: actor(),
                director: actor(),
                writer: actor(),
                supervisor: Some(backlot_model::event::SupervisorConfig {
                    actor: sup_actor,
                    consult_cap: 2,
                    review: Default::default(),
                }),
            }),
            candidates: vec![backlot_model::event::Candidate {
                name: "actor-a".into(),
                runner: actor().runner,
                runner_version: None,
                model: actor().model,
                effort: actor().effort,
                permission_profile: actor().permission_profile,
                tier: None,
                long_job: false,
            }],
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
            machine: Some("host-b".into()),
            compaction: Default::default(),
            park_after_s: backlot_model::park::default_park_after_s(),
        };
        let plan_dir = dir.join("plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("t2-acc.md"),
            "# Audit\nWorktree checkout: delivery end commit\n",
        )
        .unwrap();
        let bad_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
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
            (
                "director",
                EventKind::TaskCast {
                    task: "t1".into(),
                    candidate: "actor-a".into(),
                    actor: actor(),
                    reason: "picked".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            (
                "actor-t1-c1",
                EventKind::TaskDelivered {
                    task: "t1".into(),
                    delivery: 1,
                    actor: actor(),
                    commits: format!("0000000000000000000000000000000000000000..{bad_sha}"),
                    report: "reports/t1-d1.md".into(),
                    requirement_version: 1,
                    checks: Vec::new(),
                    usage: None,
                },
            ),
            (
                "director",
                EventKind::TaskReviewed {
                    task: "t1".into(),
                    delivery: 1,
                    reviewer: "director".into(),
                    verdict: backlot_model::event::Verdict::Accepted,
                    conclusion: "ok".into(),
                    findings: Vec::new(),
                    upstream_changes: Vec::new(),
                    follow_ups: Vec::new(),
                    supervised: true,
                },
            ),
            (
                "stage",
                EventKind::TaskCreated {
                    task: "t2".into(),
                    title: "Supervise t1 d1".into(),
                    task_kind: "audit".into(),
                    requirement_version: 1,
                    acceptance: "plan/t2-acc.md".into(),
                    dependencies: Vec::new(),
                    follow_up_for: None,
                },
            ),
            (
                "stage",
                EventKind::TaskCast {
                    task: "t2".into(),
                    candidate: "supervisor".into(),
                    actor: ActorIdentity {
                        model: "model-s".into(),
                        permission_profile: "readonly".into(),
                        ..actor()
                    },
                    reason: "supervise t1 delivery 1".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 6,
                    audit_task: "t2".into(),
                },
            ),
        ] {
            crate::store::append(&dir, |_, _| {
                Ok::<_, std::convert::Infallible>(crate::store::Pending {
                    event: NewEvent::new(EventBy::role(role), kind),
                    files: Vec::new(),
                })
            })
            .unwrap();
        }

        let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
        for br in ["integration", "t2"] {
            core.script_exec(ExecScript {
                on: Some("host-b".into()),
                argv_prefix: Some(vec![
                    "git".into(),
                    "-C".into(),
                    "/home/user/.local/state/backlot/remote/acme/repo".into(),
                    "rev-parse".into(),
                    "--verify".into(),
                    "--quiet".into(),
                    format!("refs/heads/backlot/acme/{br}"),
                ]),
                line: None,
                stdout: String::new(),
                stderr: String::new(),
                code: 1,
                timed_out: false,
                truncated: false,
                once: false,
            });
        }
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(vec![
                "git".into(),
                "-C".into(),
                "/home/user/.local/state/backlot/remote/acme/repo".into(),
                "rev-parse".into(),
                "--verify".into(),
                "--quiet".into(),
                "--end-of-options".into(),
                format!("{bad_sha}^{{commit}}"),
            ]),
            line: None,
            stdout: String::new(),
            stderr: "fatal: Needed a single revision\n".into(),
            code: 128,
            timed_out: false,
            truncated: false,
            once: false,
        });
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(vec![
                "git".into(),
                "-C".into(),
                "/home/user/.local/state/backlot/remote/acme/repo".into(),
                "worktree".into(),
                "list".into(),
            ]),
            line: None,
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
            timed_out: false,
            truncated: false,
            once: false,
        });
        script_machine(&core, "/home/user/.local/state");
        let stage = stage_on(&core, &root).await;

        act_start(&stage, &dir, "actor-t2-c1").await;

        let runs = core.calls_to("terminal.run");
        assert_eq!(runs.len(), 1);
        let execs = core.execs();
        assert!(
            execs.iter().any(|e| {
                e.on.as_deref() == Some("host-b")
                    && e.argv
                        == vec![
                            "git",
                            "-C",
                            "/home/user/.local/state/backlot/remote/acme/repo",
                            "worktree",
                            "add",
                            "-b",
                            "backlot/acme/t2",
                            "/home/user/.local/state/backlot/remote/acme/work/t2",
                            "backlot/acme/integration",
                        ]
            }),
            "expected machine audit worktree fallback to integration, got: {execs:?}"
        );
        let mirrored_acc = core
            .writes()
            .into_iter()
            .find(|w| w.path.ends_with("/studio/plan/t2-acc.md"))
            .expect("mirrored audit acceptance");
        let text = String::from_utf8(mirrored_acc.body).unwrap();
        assert!(
            text.to_lowercase().contains("fell back to integration") && text.contains(bad_sha),
            "mirrored acceptance must note fallback:\n{text}"
        );
    }
}
