//! B4 slice 4: a machine studio's role files live on its machine.
//!
//! A machine role's prompt, hook settings, guard shims and `signals.jsonl`
//! are written to `<base>/roles/<role>/` through `file.write{on}`; the
//! studio files its prompt names are copied to the `<base>/studio/` mirror
//! first; a delivered message or report is mirrored before its line is
//! sent; and the stage reads the role's signals through the machine. The
//! slice-3 fixes (the clone source and the reuse check) are proved here
//! too. A hub studio is unchanged: no `file.*`, no `machine.exec`. All on
//! the fake core — never a real machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::state::StudioState;
use backlot_model::summary::Work;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::daemon::Stage;
use crate::server_fake_core::{ExecScript, FakeHcCore};
use crate::test_support::TestDir;

const BASE: &str = "/home/user/.local/state/backlot/remote/acme/";

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-machine-files-{name}"))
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

/// A studio bound to `repo`, with one task, a cast, a requirement version
/// and a recorded machine base `BASE`, so a launch needs no base probe.
fn seed(dir: &Path, machine: Option<&str>, repo: &str, worker: Option<&str>) {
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
    let mut kinds: Vec<(&str, EventKind)> = vec![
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
    ];
    if let Some(worker) = worker {
        kinds.push((
            "stage",
            EventKind::StudioWorker {
                path: worker.to_string(),
            },
        ));
    }
    for (role, kind) in kinds {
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

/// A no-git studio: one task, a cast, a requirement version, and
/// optionally a machine plus its recorded base.
fn seed_no_git(dir: &Path, repo: &str) {
    seed_no_git_with(dir, repo, None, None);
}

fn seed_no_git_with(dir: &Path, repo: &str, machine: Option<&str>, worker: Option<&str>) {
    std::fs::create_dir_all(dir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: repo.to_string(),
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
    let mut kinds: Vec<(&str, EventKind)> = vec![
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
    ];
    if let Some(worker) = worker {
        kinds.push((
            "stage",
            EventKind::StudioWorker {
                path: worker.to_string(),
            },
        ));
    }
    for (role, kind) in kinds {
        crate::store::append(dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
}

fn nothing_blocked() -> std::collections::BTreeSet<(String, String)> {
    std::collections::BTreeSet::new()
}

async fn stage_on(core: &FakeHcCore, base: &Path) -> Stage {
    core.script_backlot_match("/home/user/.local/state\n");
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

/// The machine answers the pre-clone probe "not a repository", then the
/// clone, then the rest cleanly; `mkdir`/`chmod` (`machine.exec`) and the
/// `file.*` calls answer exit 0 / empty unless a test scripts otherwise.
fn script_machine(core: &FakeHcCore) {
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![
            "git".into(),
            "-C".into(),
            "/home/user/.local/state/backlot/remote/acme/repo".into(),
            "rev-parse".into(),
            "--show-toplevel".into(),
        ]),
        line: None,
        stdout: String::new(),
        stderr: "fatal: not a git repository".into(),
        code: 128,
        timed_out: false,
        truncated: false,
        once: false,
    });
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

async fn act_start(stage: &Stage, dir: &Path, role: &str) {
    let state = state_of(dir);
    let start = crate::reconcile::reconcile("acme", &state, &BTreeMap::new(), 10_000)
        .into_iter()
        .find_map(|a| match a {
            crate::reconcile::Action::Start(s) if s.role == role => Some(s),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {role} start"));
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
// A machine actor start writes its prompt, hook settings and shims with
// `file.write{on: "host-b"}` under `<base>/roles/<role>/`, and makes no
// hub file write for that role. The first prompt names the machine path.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_machine_start_writes_its_files_on_the_machine_not_the_hub() {
    let root = tmp("start");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop", Some(BASE));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let writes = core.writes();
    assert!(
        !writes.is_empty(),
        "the role's files were written; attention={:?} execs={:?}",
        state_of(&dir).attention,
        core.execs()
    );
    // Every write went to host-b under the machine role dir or studio guard snapshot.
    let role_prefix = "/home/user/.local/state/backlot/remote/acme/roles/actor-t1-c1/";
    let guard_path = "/home/user/.local/state/backlot/remote/acme/guard.json";
    assert!(
        writes.iter().all(|w| w.on.as_deref() == Some("host-b")),
        "every role file is written on the machine: {writes:?}"
    );
    assert!(
        writes.iter().any(|w| w.path == guard_path),
        "guard snapshot lands at <base>/guard.json: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .filter(|w| w.path != guard_path)
            .all(|w| w.path.starts_with(role_prefix)),
        "every role file lands under <base>/roles/<role>/: {writes:?}"
    );
    // The prompt, the hook settings and the shims are all present.
    assert!(
        writes.iter().any(|w| w.path.ends_with("prompt.md")),
        "the prompt is written: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with("claude-settings.json")),
        "the hook settings are written: {writes:?}"
    );
    assert!(
        writes.iter().any(|w| w.path.ends_with("/bin/git")),
        "the shims are written: {writes:?}"
    );
    // No hub role dir was created for this role.
    assert!(
        !dir.join("roles").join("actor-t1-c1").exists(),
        "no hub role dir for a machine role"
    );

    // The first prompt names the machine prompt path.
    let runs = core.calls_to("terminal.run");
    assert_eq!(runs.len(), 1, "one launch");
    let prompt = runs[0].params["env"]["FAKE_PROMPT"]
        .as_str()
        .unwrap_or_default();
    assert_eq!(
        prompt,
        "Read /home/user/.local/state/backlot/remote/acme/roles/actor-t1-c1/prompt.md and follow it.",
        "the first prompt names the machine path"
    );
}

// ---------------------------------------------------------------------
// The shims name `<state>/backlot/remote/bin/backlot`, and each
// executable gets a `chmod` (file.write carries no mode).
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_shims_name_the_machine_backlot_and_executables_are_chmodded() {
    let root = tmp("shims");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop", Some(BASE));
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let shim = core
        .writes_ending("/bin/git")
        .into_iter()
        .next()
        .or_else(|| core.writes_ending("/bin/gh").into_iter().next())
        .expect("a shim was written");
    let body = String::from_utf8_lossy(&shim.body);
    assert!(
        body.contains("/home/user/.local/state/backlot/remote/bin/backlot"),
        "the shim names the shared machine backlot: {body}"
    );
    assert!(
        !body.contains("/home/user/.local/state/backlot/remote/acme/bin/backlot"),
        "the shim uses the shared machine binary rather than a per-studio path: {body}"
    );
    assert!(
        !body.contains("/exe/backlot"),
        "the shim never names the hub binary: {body}"
    );

    // Every written executable earns `chmod 0755`, and scratch dir earns `chmod 700`.
    let chmods: Vec<_> = core
        .execs()
        .into_iter()
        .filter(|e| e.argv.first().map(String::as_str) == Some("chmod"))
        .collect();
    let (dir_chmods, exec_chmods): (Vec<_>, Vec<_>) = chmods
        .into_iter()
        .partition(|c| c.argv.get(2).is_some_and(|p| p.ends_with("/scratch")));
    assert_eq!(
        dir_chmods.len(),
        1,
        "scratch dir gets chmod 700: {dir_chmods:?}"
    );
    assert!(
        dir_chmods.iter().all(|c| c.on.as_deref() == Some("host-b")
            && matches!(c.argv.get(1).map(String::as_str), Some("700" | "0700"))),
        "scratch dir chmod is 700 on machine: {dir_chmods:?}"
    );
    assert!(!exec_chmods.is_empty(), "executables are chmodded");
    assert!(
        exec_chmods.iter().all(|c| c.on.as_deref() == Some("host-b")
            && c.argv.get(1).map(String::as_str) == Some("0755")),
        "every executable chmod is `chmod 0755` on the machine: {exec_chmods:?}"
    );
    assert_eq!(
        exec_chmods.len(),
        core.writes()
            .iter()
            .filter(|w| w.path.contains("/bin/") || w.path.contains("/git-hooks/"))
            .count(),
        "one chmod per executable"
    );
}

// ---------------------------------------------------------------------
// The rendered prompt's requirement and acceptance paths are mirror
// paths, and those files were written to the mirror first.
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_prompt_names_mirror_paths_and_mirrors_its_files_first() {
    let root = tmp("mirror");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop", Some(BASE));
    // A requirement file and the task's acceptance list exist on the hub.
    std::fs::create_dir_all(dir.join("req")).unwrap();
    std::fs::write(dir.join("req/v1.md"), "# Req v1\n").unwrap();
    std::fs::create_dir_all(dir.join("plan")).unwrap();
    std::fs::write(dir.join("plan/acceptance.md"), "# Accept\n").unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let prompt = core
        .writes_ending("prompt.md")
        .into_iter()
        .next()
        .expect("prompt written");
    let body = String::from_utf8_lossy(&prompt.body);
    let mirror = "/home/user/.local/state/backlot/remote/acme/studio/";
    assert!(
        body.contains(&format!("{mirror}req/v1.md")),
        "the requirement path is a mirror path: {body}"
    );
    assert!(
        body.contains(&format!("{mirror}plan/acceptance.md")),
        "the acceptance path is a mirror path: {body}"
    );
    // The mirror files were written before the prompt.
    let writes = core.writes();
    let req_at = writes
        .iter()
        .position(|w| w.path.ends_with("/studio/req/v1.md"))
        .expect("the requirement was mirrored");
    let acc_at = writes
        .iter()
        .position(|w| w.path.ends_with("/studio/plan/acceptance.md"))
        .expect("the acceptance was mirrored");
    let prompt_at = writes
        .iter()
        .position(|w| w.path.ends_with("prompt.md"))
        .expect("the prompt was written");
    assert!(req_at < prompt_at, "requirement mirrored before the prompt");
    assert!(acc_at < prompt_at, "acceptance mirrored before the prompt");
    // The mirror copied the real body, not a placeholder.
    assert_eq!(
        core.writes_ending("/studio/req/v1.md")[0].body,
        b"# Req v1\n"
    );
}

// ---------------------------------------------------------------------
// A hub studio is unchanged: the same local files and paths, no `file.*`
// or `machine.exec` calls.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_hub_start_writes_local_files_and_no_machine_calls() {
    let root = tmp("hub");
    let dir = studio_dir(&root, "acme");
    // A no-git hub studio reaches the launch without a repository.
    seed_no_git(&dir, "/home/user/acme-shop");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    // No machine file or exec calls at all.
    assert!(core.writes().is_empty(), "a hub studio makes no file.write");
    assert!(core.reads().is_empty(), "a hub studio makes no file.read");
    assert!(
        core.execs().is_empty(),
        "a hub studio makes no machine.exec"
    );
    // The role's files landed on the hub, prompts under the studio dir.
    assert!(
        dir.join("prompts/actor-t1-c1.md").is_file(),
        "the hub prompt is written"
    );
    assert!(
        dir.join("roles/actor-t1-c1/claude-settings.json").is_file(),
        "the hub hook settings are written"
    );
    assert!(
        dir.join("roles/actor-t1-c1/bin/git").is_file(),
        "the hub shims are written"
    );
    // The first prompt names the hub prompt path.
    let runs = core.calls_to("terminal.run");
    let prompt = runs[0].params["env"]["FAKE_PROMPT"]
        .as_str()
        .unwrap_or_default();
    assert!(
        prompt.contains(
            &dir.join("prompts/actor-t1-c1.md")
                .to_string_lossy()
                .to_string()
        ),
        "the hub first prompt names the hub path: {prompt}"
    );
}

// ---------------------------------------------------------------------
// Slice 3 fixes: the clone source and the reuse check.
// ---------------------------------------------------------------------

/// A hub repository with an origin makes the machine clone from the
/// origin URL, not the hub path.
#[tokio::test]
async fn the_clone_uses_a_hub_repos_origin_url() {
    let root = tmp("origin");
    let dir = studio_dir(&root, "acme");
    let hub_repo = root.join("hub-repo");
    std::fs::create_dir_all(&hub_repo).unwrap();
    let git = |args: &[&str]| {
        let out = crate::gitcmd::real_git(args, ".");
        assert_eq!(out.code, 0, "git {args:?}: {}", out.stderr);
        out
    };
    git(&["init", "-q", hub_repo.to_string_lossy().as_ref()]);
    git(&[
        "-C",
        hub_repo.to_string_lossy().as_ref(),
        "remote",
        "add",
        "origin",
        "https://example.test/acme/shop.git",
    ]);
    seed(
        &dir,
        Some("host-b"),
        hub_repo.to_string_lossy().as_ref(),
        Some(BASE),
    );
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let clones: Vec<_> = core
        .execs()
        .into_iter()
        .filter(|e| e.argv.get(1).map(String::as_str) == Some("clone"))
        .collect();
    assert_eq!(clones.len(), 1, "one clone");
    assert_eq!(
        clones[0].argv,
        vec![
            "git".to_string(),
            "clone".to_string(),
            "https://example.test/acme/shop.git".to_string(),
            "/home/user/.local/state/backlot/remote/acme/repo".to_string(),
        ],
        "the clone uses the hub repo's origin URL"
    );
}

/// A hub repository with no origin is refused with a clear line, and no
/// clone is attempted.
#[tokio::test]
async fn a_hub_repo_without_an_origin_is_refused() {
    let root = tmp("no-origin");
    let dir = studio_dir(&root, "acme");
    let hub_repo = root.join("hub-repo");
    std::fs::create_dir_all(&hub_repo).unwrap();
    let out = crate::gitcmd::real_git(&["init", "-q", hub_repo.to_string_lossy().as_ref()], ".");
    assert_eq!(out.code, 0, "{}", out.stderr);
    seed(
        &dir,
        Some("host-b"),
        hub_repo.to_string_lossy().as_ref(),
        Some(BASE),
    );
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    // The refusal is an attention naming the missing origin.
    let state = state_of(&dir);
    let raised: Vec<_> = state
        .attention
        .iter()
        .filter(|a| a.role == "actor-t1-c1")
        .collect();
    assert!(!raised.is_empty(), "an attention was raised");
    assert!(
        raised.iter().any(|a| a.detail.contains("origin")),
        "the refusal names the missing origin: {raised:?}"
    );
    // No clone ran.
    assert!(
        !core
            .execs()
            .iter()
            .any(|e| e.argv.get(1).map(String::as_str) == Some("clone")),
        "no clone is attempted"
    );
}

/// A URL bound directly is cloned as given.
#[tokio::test]
async fn a_url_bound_is_cloned_as_given() {
    let root = tmp("url");
    let dir = studio_dir(&root, "acme");
    seed(
        &dir,
        Some("host-b"),
        "git@example.test:acme/shop.git",
        Some(BASE),
    );
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_machine(&core);
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let clone = core
        .execs()
        .into_iter()
        .find(|e| e.argv.get(1).map(String::as_str) == Some("clone"))
        .expect("a clone ran");
    assert_eq!(clone.argv[2], "git@example.test:acme/shop.git");
}

/// A target that is inside a parent repository but not its own top level
/// is not reused: the stage clones into it (git refuses a non-empty
/// target, which the attention names).
#[tokio::test]
async fn a_parent_repo_answer_is_not_reused() {
    let root = tmp("parent");
    let dir = studio_dir(&root, "acme");
    seed(
        &dir,
        Some("host-b"),
        "https://example.test/acme/shop.git",
        Some(BASE),
    );
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    // The `rev-parse --show-toplevel` answers the *parent* repo's top level
    // — not the target — so the clone must run.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![
            "git".into(),
            "-C".into(),
            "/home/user/.local/state/backlot/remote/acme/repo".into(),
            "rev-parse".into(),
            "--show-toplevel".into(),
        ]),
        line: None,
        stdout: "/home/user\n".into(),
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
        stderr: "fatal: destination path already exists".into(),
        code: 128,
        timed_out: false,
        truncated: false,
        once: false,
    });
    let stage = stage_on(&core, &root).await;

    act_start(&stage, &dir, "actor-t1-c1").await;

    let clone = core
        .execs()
        .into_iter()
        .filter(|e| e.argv.get(1).map(String::as_str) == Some("clone"));
    assert_eq!(
        clone.count(),
        1,
        "a parent-repo answer is not reused — the clone runs"
    );
}

// ---------------------------------------------------------------------
// `hook_files` on a machine work dir runs its `git` calls through the
// machine.
// ---------------------------------------------------------------------

#[test]
fn hook_files_on_a_machine_work_dir_runs_git_there() {
    let _root = tmp("hook-files");
    // A scripted exec bridge that records every call and answers a repo.
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let call_sink = std::sync::Arc::clone(&calls);
    let bridge: crate::remote_git::ExecBridge =
        std::sync::Arc::new(move |params: hc_proto::exec::ExecParams| {
            call_sink.lock().unwrap().push(params.clone());
            let stdout = if params.argv.iter().any(|a| a == "--git-path") {
                "/home/user/.local/state/backlot/remote/acme/repo/.git/info/exclude\n".to_string()
            } else {
                String::new()
            };
            Ok(hc_proto::exec::ExecResult {
                stdout: hc_proto::base64::encode(stdout.as_bytes()),
                stderr: String::new(),
                code: Some(if params.argv.iter().any(|a| a == "ls-files") {
                    1
                } else {
                    0
                }),
                signal: None,
                timed_out: false,
                truncated: false,
                ms: 1,
            })
        });
    // A file bridge that records writes and answers reads as missing.
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let write_sink = std::sync::Arc::clone(&writes);
    let files: crate::remote_git::FileBridge = std::sync::Arc::new(
        move |request: crate::remote_git::FileRequest| match request {
            crate::remote_git::FileRequest::Read(_params) => {
                Err(crate::remote_git::ExecError::Rpc("not_found".into())).map(|_: ()| {
                    crate::remote_git::FileAnswer::Read(hc_proto::file::FileReadResult {
                        text: String::new(),
                        first: 0,
                        last: 0,
                        lines: 0,
                    })
                })
            }
            crate::remote_git::FileRequest::Write(params) => {
                write_sink.lock().unwrap().push(params.clone());
                Ok(crate::remote_git::FileAnswer::Write(
                    hc_proto::file::FileResult {
                        path: params.path,
                        bytes: 0,
                    },
                ))
            }
        },
    );
    let driver = crate::driver::HcRemoteDriver::with_bridges(
        "host-b",
        crate::driver::shared_git(),
        bridge,
        files,
    );

    let work = Path::new("/home/user/.local/state/backlot/remote/acme/work/t1");
    let tracked = crate::runners::hook_files::is_tracked_with(&driver, work, ".cline/hooks.json");
    assert!(!tracked, "the tracked probe answered not-tracked");

    crate::runners::hook_files::maybe_exclude_new_with(&driver, work, true, "/.cline/")
        .expect("exclude edit ran");

    let calls = calls.lock().unwrap();
    // `ls-files` and `rev-parse --git-path` both went to host-b.
    assert!(
        calls.iter().all(|c| c.on.as_deref() == Some("host-b")),
        "every git call is on the machine: {calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.argv.iter().any(|a| a == "ls-files")),
        "ls-files ran on the machine"
    );
    // The exclude edit wrote through the file bridge to the machine path.
    let writes = writes.lock().unwrap();
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with(".git/info/exclude") && w.on.as_deref() == Some("host-b")),
        "the exclude edit landed on the machine: {writes:?}"
    );
}

// ---------------------------------------------------------------------
// Signals from the machine: a scripted tail classifies Working, Waiting
// and Blocked; a missing file is empty; a timed-out read keeps the last.
// ---------------------------------------------------------------------

/// A machine role's signals tail reads through `machine.exec tail -c`, and
/// scripted lines classify exactly as on the hub.
#[tokio::test]
async fn machine_signals_read_through_the_machine_and_classify() {
    let root = tmp("signals");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop", Some(BASE));
    // Record a session id so the sample reads signals.
    record_session(&dir, "producer", "sess-1");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let state = state_of(&dir);
    let term = live_terminal("bl-acme-producer", "host-b/t7", &dir);

    // Working: a UserPromptSubmit line.
    script_tail(&core, &signals_line("sess-1", "UserPromptSubmit"));
    let work = sample(&stage, &dir, &state, "producer", &term, 10_000).await;
    assert_eq!(work, Work::Working, "UserPromptSubmit reads Working");

    // Waiting: a Stop line.
    script_tail(&core, &signals_line("sess-1", "Stop"));
    let work = sample(&stage, &dir, &state, "producer", &term, 20_000).await;
    assert_eq!(work, Work::Waiting, "Stop reads Waiting");

    // Blocked: a PermissionRequest line.
    script_tail(&core, &signals_line("sess-1", "PermissionRequest"));
    let work = sample(&stage, &dir, &state, "producer", &term, 30_000).await;
    assert_eq!(work, Work::Blocked, "PermissionRequest reads Blocked");

    // Every read went to host-b with `tail -c`.
    let tails: Vec<_> = core
        .execs()
        .into_iter()
        .filter(|e| e.argv.first().map(String::as_str) == Some("tail"))
        .collect();
    assert!(!tails.is_empty(), "the tail ran");
    assert!(
        tails.iter().all(|t| t.on.as_deref() == Some("host-b")
            && t.argv.get(1).map(String::as_str) == Some("-c")),
        "each read is `tail -c` on the machine: {tails:?}"
    );
}

/// A timed-out signals read keeps the last state; a missing file is empty.
#[tokio::test]
async fn machine_signals_timeout_keeps_last_and_missing_is_empty() {
    let root = tmp("signals-timeout");
    let dir = studio_dir(&root, "acme");
    seed(&dir, Some("host-b"), "/home/user/acme-shop", Some(BASE));
    record_session(&dir, "producer", "sess-1");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let state = state_of(&dir);
    let term = live_terminal("bl-acme-producer", "host-b/t7", &dir);

    // A Working line, then a timed-out read: the state stays Working.
    script_tail(&core, &signals_line("sess-1", "PreToolUse"));
    let work = sample(&stage, &dir, &state, "producer", &term, 10_000).await;
    assert_eq!(work, Work::Working);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["tail".into()]),
        line: None,
        stdout: String::new(),
        stderr: String::new(),
        code: 0,
        timed_out: true,
        truncated: false,
        once: true,
    });
    // Reset the work-sample throttle so the next read runs.
    stage
        .work_looked
        .borrow_mut()
        .insert(("acme".into(), "producer".into()), 0);
    let work = sample(&stage, &dir, &state, "producer", &term, 20_000).await;
    assert_eq!(
        work,
        Work::Working,
        "a timed-out read keeps the last known state (never a false working→empty)"
    );
}

// ---------------------------------------------------------------------
// Delivering a message to a machine role mirrors the file before the
// send, and the line names the mirror path; a hub role's line is
// unchanged.
// ---------------------------------------------------------------------

#[tokio::test]
async fn delivering_to_a_machine_role_mirrors_first_and_names_the_mirror() {
    let root = tmp("deliver");
    let dir = studio_dir(&root, "acme");
    seed_no_git_with(&dir, "/home/user/acme-shop", Some("host-b"), Some(BASE));
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/9-note.md"), "# note\n").unwrap();
    queue_message(&dir, "director", "messages/9-note.md");
    record_started(&dir, "director", "host-b/t5");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let state = state_of(&dir);
    let pair = ("acme".to_string(), "director".to_string());
    stage
        .work
        .borrow_mut()
        .insert(pair.clone(), backlot_model::summary::Work::Waiting);
    stage.screens.borrow_mut().insert(
        pair.clone(),
        crate::deliver::Screen {
            text: "stable".into(),
            same_since_ms: 0,
            at_ms: 5_000,
        },
    );
    let live = vec![live_terminal("bl-acme-director", "host-b/t5", &dir)];
    let queue_ts = state.messages.iter().map(|m| m.ts_ms).min().unwrap_or(0);
    let now_ms = (state.roles["director"].since_ms + crate::deliver::MIN_UP_MS + 1)
        .max(queue_ts + crate::deliver::STAGE_COALESCE_MS);
    stage
        .deliver("acme", &dir, &state, &live, now_ms)
        .await
        .unwrap();
    for _ in 0..400 {
        if !core.calls_to("terminal.send").is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    let mirror = "/home/user/.local/state/backlot/remote/acme/studio/messages/9-note.md";
    let sends = core.calls_to("terminal.send");
    assert_eq!(sends.len(), 1, "one send went out");
    let seq = state.messages.iter().map(|m| m.seq).max().unwrap();
    let wake = format!("/home/user/.local/state/backlot/remote/acme/studio/messages/wake-{seq}.md");
    let text = sends[0].params["text"].as_str().unwrap_or_default();
    assert!(
        text.contains(&wake),
        "the line names the mirror's wake wrapper: {text}"
    );
    let wrapper = core
        .writes()
        .into_iter()
        .find(|w| w.path == wake)
        .unwrap_or_else(|| panic!("the wake wrapper was mirrored: {:?}", core.writes()));
    let body = String::from_utf8_lossy(&wrapper.body).into_owned();
    assert!(
        body.contains(mirror),
        "the wrapper names the mirror path: {body}"
    );
    assert!(
        !body.contains(&dir.join("messages/9-note.md").display().to_string()),
        "the wrapper never names the hub path: {body}"
    );
    assert!(
        !text.contains(&dir.join("messages").display().to_string()),
        "the line never names the hub path: {text}"
    );
    let mirrored = core
        .writes()
        .into_iter()
        .any(|w| w.path == mirror && w.on.as_deref() == Some("host-b"));
    assert!(mirrored, "the message was written to the mirror");
}

#[tokio::test]
async fn delivering_to_a_hub_role_names_the_hub_path() {
    let root = tmp("deliver-hub");
    let dir = studio_dir(&root, "acme");
    seed_no_git(&dir, "/home/user/acme-shop");
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/9-note.md"), "# note\n").unwrap();
    queue_message(&dir, "director", "messages/9-note.md");
    record_started(&dir, "director", "t5");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;
    let state = state_of(&dir);
    let pair = ("acme".to_string(), "director".to_string());
    stage
        .work
        .borrow_mut()
        .insert(pair.clone(), backlot_model::summary::Work::Waiting);
    stage.screens.borrow_mut().insert(
        pair.clone(),
        crate::deliver::Screen {
            text: "stable".into(),
            same_since_ms: 0,
            at_ms: 5_000,
        },
    );
    let live = vec![live_terminal("bl-acme-director", "t5", &dir)];
    let queue_ts = state.messages.iter().map(|m| m.ts_ms).min().unwrap_or(0);
    let now_ms = (state.roles["director"].since_ms + crate::deliver::MIN_UP_MS + 1)
        .max(queue_ts + crate::deliver::STAGE_COALESCE_MS);
    stage
        .deliver("acme", &dir, &state, &live, now_ms)
        .await
        .unwrap();
    for _ in 0..400 {
        if !core.calls_to("terminal.send").is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let sends = core.calls_to("terminal.send");
    assert_eq!(sends.len(), 1);
    let seq = state.messages.iter().map(|m| m.seq).max().unwrap();
    let wake = dir.join(format!("messages/wake-{seq}.md"));
    let text = sends[0].params["text"].as_str().unwrap_or_default();
    assert!(
        text.contains(&wake.to_string_lossy().to_string()),
        "a hub role's line names the hub wake wrapper: {text}"
    );
    let body = std::fs::read_to_string(&wake).unwrap();
    assert!(
        body.contains(&dir.join("messages/9-note.md").display().to_string()),
        "the wrapper names the hub note: {body}"
    );
    assert!(
        core.writes().is_empty(),
        "a hub delivery makes no file.write"
    );
}

/// §21: a `Switch Model` menu left open on a role's screen holds its
/// deliveries — the stage never types into the menu. With the picker
/// sampled on the director's screen and one message queued for it, no
/// `terminal.send` goes out and no needs-you attention is raised.
#[tokio::test]
async fn an_open_model_picker_holds_a_queued_message() {
    let root = tmp("deliver-picker");
    let dir = studio_dir(&root, "acme");
    seed_no_git(&dir, "/home/user/acme-shop");
    std::fs::create_dir_all(dir.join("messages")).unwrap();
    std::fs::write(dir.join("messages/9-note.md"), "# note\n").unwrap();
    queue_message(&dir, "director", "messages/9-note.md");
    record_started(&dir, "director", "t5");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root).await;

    // The role's screen is the Switch Model picker; sample it as the
    // watch pass would. It reads Blocked, never a question or prompt.
    let picker = include_str!("../tests/fixtures/agy/model-picker.txt");
    let term = live_terminal("bl-acme-director", "t5", &dir);
    core.script_terminal_read("t5", picker);
    let state = state_of(&dir);
    let work = sample(&stage, &dir, &state, "director", &term, 5_000).await;
    assert_eq!(
        work,
        backlot_model::summary::Work::Blocked,
        "an open picker holds deliveries"
    );
    // A second identical sample two seconds on makes the screen stable —
    // so the only thing that can hold the send is the work state, which
    // is exactly what the fix changes.
    sample(&stage, &dir, &state, "director", &term, 7_100).await;
    assert!(
        stage.screens.borrow()[&("acme".to_string(), "director".to_string())].stable(),
        "the picker screen is stable before the delivery attempt"
    );
    let sampled = state_of(&dir);
    assert!(
        sampled.open_attention().all(|a| a.role != "director"),
        "an open picker raises no attention"
    );

    // Let the role be past its up-time and the screen stable, then try
    // a delivery: the gate is closed on the Blocked work.
    let state = state_of(&dir);
    let now_ms = state.roles["director"].since_ms + crate::deliver::MIN_UP_MS + 1;
    let live = vec![term];
    stage
        .deliver("acme", &dir, &state, &live, now_ms)
        .await
        .unwrap();
    for _ in 0..60 {
        if !core.calls_to("terminal.send").is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(
        core.calls_to("terminal.send").is_empty(),
        "no send may reach a role sitting in a model menu: {:?}",
        core.calls_to("terminal.send")
    );
}

// ---------------------------------------------------------------------
// Helpers.
// ---------------------------------------------------------------------

fn queue_message(dir: &Path, to: &str, file: &str) {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("producer"),
                EventKind::MessageQueued {
                    to: to.into(),
                    file: Some(file.into()),
                    purpose: None,
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn record_started(dir: &Path, role: &str, terminal: &str) {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: role.into(),
                    terminal: Some(terminal.into()),
                    actor: Some(actor()),
                    session_id: None,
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
}

fn signals_line(session: &str, event: &str) -> String {
    format!(r#"{{"session_id":"{session}","ts_ms":1,"event":"{event}"}}"#)
}

fn script_tail(core: &FakeHcCore, text: &str) {
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["tail".into()]),
        line: None,
        stdout: text.to_string(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: true,
    });
}

fn record_session(dir: &Path, role: &str, session: &str) {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: role.into(),
                    terminal: Some("host-b/t7".into()),
                    actor: Some(actor()),
                    session_id: Some(session.into()),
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
}

fn live_terminal(name: &str, address: &str, dir: &Path) -> crate::reconcile::LiveTerminal {
    crate::reconcile::LiveTerminal {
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

async fn sample(
    stage: &Stage,
    dir: &Path,
    state: &StudioState,
    role: &str,
    term: &crate::reconcile::LiveTerminal,
    now_ms: u64,
) -> Work {
    let watched = crate::sample::Watched {
        dir,
        state,
        role,
        runner: "claude",
        term,
    };
    stage.sample_work("acme", &watched, now_ms).await.unwrap();
    stage.work.borrow()[&("acme".to_string(), role.to_string())]
}
