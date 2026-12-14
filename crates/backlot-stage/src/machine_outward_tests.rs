//! B4 slice 7 tests: `ask --run` from a machine role -> hub validation ->
//! outward card proposal -> remote execution (`machine.exec{on}`) -> log & completion,
//! plus `gh pr create` precondition, timeout, drift, and tampered config rejection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use backlot_model::event::{ActorIdentity, EventKind, OutwardOutcome, PushPolicy};
use backlot_model::guard_snapshot::GuardSnapshot;
use backlot_model::hollywood::CardState;
use backlot_model::push_policy::RecordedRemote;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::cli::Env;
use crate::cli_testkit::{git, ok};
use crate::daemon::Stage;
use crate::notices;
use crate::role_dispatch::maybe_role;
use crate::role_docs::RoleDocs;
use crate::role_docs_tests::role_env;
use crate::server_fake_core::{ExecScript, FakeHcCore};
use crate::store::{Pending, append, hollywood_dir, load_hstate, load_state, studio_dir};
use crate::test_support::TestDir;

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-mout-{name}"))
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

fn setup_machine_repo(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, String, Env) {
    let sdir = studio_dir(root, "acme");
    let bare = root.join("bare.git");
    let mbase = root.join("mbase");
    let repo = mbase.join("repo");
    let work = mbase.join("work/t1");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["push", "-u", "origin", "main"]);
    std::fs::create_dir_all(work.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/login",
            work.to_str().unwrap(),
        ],
    );
    std::fs::write(work.join("g"), "feat\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "feat work"]);
    let head = git(&work, &["rev-parse", "HEAD"]);

    std::fs::create_dir_all(&sdir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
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
        candidates: vec![backlot_model::event::Candidate {
            name: "actor-a".into(),
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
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
        push: PushPolicy {
            protected_branches: vec!["main".into()],
            protect_tags: true,
            protect_default_branch: true,
            remotes: vec![RecordedRemote {
                repo: None,
                name: "origin".into(),
                url: bare.to_string_lossy().into_owned(),
            }],
        },
        design_gate: backlot_model::event::DesignGate::Off,
        machine: Some("host-b".into()),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    };
    for (by, kind) in [
        ("user", created),
        (
            "stage",
            EventKind::StudioWorker {
                path: mbase.to_string_lossy().into_owned(),
            },
        ),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "v1".into(),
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
                reason: "fit".into(),
                tier_override: false,
                priority: None,
            },
        ),
    ] {
        append(&sdir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(by), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }

    let snap = GuardSnapshot::from_state("acme", &load_state(&sdir).unwrap()).unwrap();
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
    let user_env = Env {
        vars: BTreeMap::from([(
            "BACKLOT_STATE_DIR".into(),
            root.to_string_lossy().into_owned(),
        )]),
    };
    (sdir, mbase, work, bare, head, user_env)
}

fn script_git_probes(core: &FakeHcCore, repo: &Path, work: &Path, bare: &Path, head: &str) {
    for (prefix, stdout, code) in [
        (vec!["git", "config", "--show-scope"], "", 1),
        (vec!["git", "config", "--local"], "", 1),
        (vec!["git", "config", "--bool"], "", 1),
        (vec!["git", "config", "--get-all"], "", 1),
        (vec!["git", "config", "--get-regexp"], "", 1),
        (vec!["git", "config", "--get"], "", 1),
        (vec!["git", "show-ref"], "", 1),
        (
            vec!["git", "rev-parse", "--is-inside-work-tree"],
            "true\n",
            0,
        ),
        (
            vec!["git", "rev-parse", "--show-toplevel"],
            &format!("{}\n", work.display()),
            0,
        ),
        (
            vec!["git", "rev-parse", "--git-common-dir"],
            &format!("{}/.git\n", repo.display()),
            0,
        ),
        (vec!["git", "rev-parse", "HEAD"], &format!("{head}\n"), 0),
        (
            vec!["git", "rev-parse", "--verify", "refs/remotes/"],
            &format!("{head}\n"),
            0,
        ),
        (vec!["git", "rev-parse", "--verify"], "", 1),
        (
            vec!["git", "symbolic-ref", "--quiet", "--short", "HEAD"],
            "feat/login\n",
            0,
        ),
        (vec!["git", "symbolic-ref"], "refs/remotes/origin/main\n", 0),
        (
            vec!["git", "remote", "get-url"],
            &format!("{}\n", bare.display()),
            0,
        ),
        (vec!["git", "remote"], "origin\n", 0),
        (vec!["git", "rev-list", "--count"], "1\n", 0),
        (
            vec!["git", "log", "--oneline"],
            &format!("{} feat work\n", &head[..7]),
            0,
        ),
    ] {
        core.script_exec(ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(prefix.into_iter().map(String::from).collect()),
            line: None,
            stdout: stdout.to_string(),
            stderr: String::new(),
            code,
            timed_out: false,
            truncated: false,
            once: false,
        });
    }
}

async fn stage_on(core: &FakeHcCore, base: &Path, sdir: &Path) -> Stage {
    let ep = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: base.to_path_buf(),
        config: base.join("config.toml"),
    });
    let client = Client::connect(&ep, None).await.unwrap();
    let mut s = Stage::for_test(client);
    s.base = base.to_path_buf();
    s.state_dir = base.to_string_lossy().into_owned();
    s.cached.insert("acme".into(), load_state(sdir).unwrap());
    s
}

#[test]
fn machine_ask_run_end_to_end_proposes_applies_and_executes_remotely() {
    let root = tmp("e2e");
    let (sdir, mbase, work, bare, head, user_env) = setup_machine_repo(&root);
    let hdir = hollywood_dir(&root);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_git_probes(&core, &mbase.join("repo"), &work, &bare, &head);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "push".into()]),
        line: None,
        stdout: "To bare.git\n * [new branch] HEAD -> main\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut stage = rt.block_on(stage_on(&core, &root, &sdir));
    let mut docs = RoleDocs::load(&sdir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let mut menv = role_env(&token, &core.socket);
    menv.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    menv.vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    menv.vars.insert("BACKLOT_TASK".into(), "t1".into());

    let argv: Vec<String> = [
        "ask",
        "--run",
        "--why",
        "release_main",
        "--",
        "git",
        "push",
        "origin",
        "HEAD:main",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    let exit = std::thread::scope(|s| {
        let handle = s.spawn(|| maybe_role(&argv, &menv).expect("handled"));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(15));
            let _ = rt.block_on(crate::role_consume::drain_studio(
                &stage,
                &mut docs,
                &sdir,
                "acme",
                crate::live::now_ms(),
            ));
            if handle.is_finished() && load_state(&sdir).unwrap().outward_requests.len() == 1 {
                break;
            }
        }
        handle.join().unwrap()
    });
    assert_eq!(format!("{exit:?}"), "ExitCode(unix_exit_status(0))");
    assert_eq!(load_state(&sdir).unwrap().outward_requests.len(), 1);
    stage
        .cached
        .insert("acme".into(), load_state(&sdir).unwrap());
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    assert_eq!(load_hstate(&hdir).unwrap().cards.len(), 1);

    ok(&user_env, "card apply c1");

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        rt.block_on(stage.hcards_async(&hdir)).unwrap();
        if load_hstate(&hdir).unwrap().cards[&1].state != CardState::Applied {
            break;
        }
        rt.block_on(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
        });
    }

    let hstate = load_hstate(&hdir).unwrap();
    assert_eq!(
        hstate.cards[&1].state,
        CardState::Done,
        "{:?}",
        hstate.cards[&1]
    );
    assert!(sdir.join("outward/c1.log").is_file());
    let log_text = std::fs::read_to_string(sdir.join("outward/c1.log")).unwrap();
    assert!(log_text.contains("HEAD -> main"), "{log_text}");

    let push_exec = core
        .execs()
        .into_iter()
        .find(|e| e.argv.starts_with(&["git".into(), "push".into()]))
        .expect("push executed via machine.exec");
    assert_eq!(push_exec.on.as_deref(), Some("host-b"));
    assert_eq!(
        push_exec.cwd.as_deref(),
        Some(work.to_string_lossy().as_ref())
    );
    assert_eq!(
        push_exec.env.get("GIT_TERMINAL_PROMPT").map(String::as_str),
        Some("0")
    );
    assert!(!push_exec.env.contains_key("BACKLOT_ROLE_TOKEN"));

    let sstate = load_state(&sdir).unwrap();
    assert!(sstate.outward_completions.iter().any(|c| {
        c.card == 1
            && c.outcome == OutwardOutcome::Succeeded
            && c.exit_code == Some(0)
            && c.log_file.as_deref() == Some("outward/c1.log")
    }));
    let owed = notices::owed(&sstate, &sdir);
    assert!(
        owed.iter().any(|n| {
            n.to == "actor-t1-c1"
                && n.label == "outward"
                && n.body.contains("git push origin HEAD:main")
        }),
        "{owed:?}"
    );
}

#[test]
fn machine_ask_run_refuses_drift_planted_config_and_broken_snapshot() {
    let root = tmp("neg");
    let (sdir, mbase, work, bare, head, user_env) = setup_machine_repo(&root);
    let hdir = hollywood_dir(&root);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");

    // 1. Validate locally refuses planted git `-c` override & broken snapshot.
    let menv = Env {
        vars: BTreeMap::from([
            ("BACKLOT_ROLE_TOKEN".into(), "bltok_neg_123456".into()),
            (
                "BACKLOT_MACHINE_BASE".into(),
                mbase.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
            ("BACKLOT_TASK".into(), "t1".into()),
        ]),
    };
    let planted: Vec<String> = [
        "git",
        "-c",
        "core.sshCommand=evil",
        "push",
        "origin",
        "HEAD:main",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(crate::hcard_outward::validate_ask_run_machine(&menv, None, &planted).is_err());

    let saved = std::fs::read(mbase.join("guard.json")).unwrap();
    std::fs::remove_file(mbase.join("guard.json")).unwrap();
    let ok_argv: Vec<String> = ["git", "push", "origin", "HEAD:main"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let err = crate::hcard_outward::validate_ask_run_machine(&menv, None, &ok_argv).unwrap_err();
    assert!(err.message().contains("guard policy snapshot"), "{err:?}");
    std::fs::write(mbase.join("guard.json"), saved).unwrap();

    // 2. Propose with current HEAD, then advance HEAD on machine before card starts -> Card::Stale!
    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("actor-t1-c1"),
                EventKind::OutwardRequested {
                    role: "actor-t1-c1".into(),
                    task: Some("t1".into()),
                    command: "git push origin HEAD:main".into(),
                    cwd: work.to_string_lossy().into_owned(),
                    argv: ok_argv,
                    why: Some("release".into()),
                    hosts: Vec::new(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(stage_on(&core, &root, &sdir));
    // Proposal sees `head`.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "rev-parse".into(), "HEAD".into()]),
        line: None,
        stdout: format!("{head}\n"),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: true,
    });
    script_git_probes(
        &core,
        &mbase.join("repo"),
        &work,
        &bare,
        "deadbeef00000000000000000000000000000000",
    );

    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    ok(&user_env, "card apply c1");
    rt.block_on(stage.hcards_async(&hdir)).unwrap();
    let hstate = load_hstate(&hdir).unwrap();
    assert_eq!(
        hstate.cards[&1].state,
        CardState::Stale,
        "{:?}",
        hstate.cards[&1]
    );
    assert!(
        core.execs()
            .into_iter()
            .all(|e| !e.argv.starts_with(&["git".into(), "push".into()])),
        "stale card must never execute git push"
    );
}

#[test]
fn machine_outward_timeout_and_gh_pr_unpushed_precondition() {
    let root = tmp("timeout-gh");
    let (sdir, mbase, work, bare, head, user_env) = setup_machine_repo(&root);
    let hdir = hollywood_dir(&root);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");

    // Empty ls-remote means `feat/login` is not pushed -> gh pr create proposal fails cleanly.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "ls-remote".into()]),
        line: None,
        stdout: String::new(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    script_git_probes(&core, &mbase.join("repo"), &work, &bare, &head);

    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("actor-t1-c1"),
                EventKind::OutwardRequested {
                    role: "actor-t1-c1".into(),
                    task: Some("t1".into()),
                    command: "gh pr create --title feat".into(),
                    cwd: work.to_string_lossy().into_owned(),
                    argv: vec![
                        "gh".into(),
                        "pr".into(),
                        "create".into(),
                        "--title".into(),
                        "feat".into(),
                    ],
                    why: Some("open pr".into()),
                    hosts: Vec::new(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut stage = rt.block_on(stage_on(&core, &root, &sdir));
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    // Proposal refused -> card fails / no outward card stays pending for gh pr create.
    assert!(
        load_hstate(&hdir).unwrap().cards.is_empty(),
        "unpushed branch must not open gh pr create outward card"
    );

    // Timed-out remote `git push` execution records TimedOut + CardFailed + log.
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["git".into(), "push".into()]),
        line: None,
        stdout: "partial\n".into(),
        stderr: String::new(),
        code: -1,
        timed_out: true,
        truncated: false,
        once: false,
    });
    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("actor-t1-c1"),
                EventKind::OutwardRequested {
                    role: "actor-t1-c1".into(),
                    task: Some("t1".into()),
                    command: "git push origin HEAD:main".into(),
                    cwd: work.to_string_lossy().into_owned(),
                    argv: vec![
                        "git".into(),
                        "push".into(),
                        "origin".into(),
                        "HEAD:main".into(),
                    ],
                    why: Some("ship".into()),
                    hosts: Vec::new(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage
        .cached
        .insert("acme".into(), load_state(&sdir).unwrap());
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    ok(&user_env, "card apply c1");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        rt.block_on(stage.hcards_async(&hdir)).unwrap();
        if load_hstate(&hdir).unwrap().cards[&1].state != CardState::Applied {
            break;
        }
        rt.block_on(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
        });
    }
    let hstate = load_hstate(&hdir).unwrap();
    assert_eq!(
        hstate.cards[&1].state,
        CardState::Failed,
        "{:?}",
        hstate.cards[&1]
    );
    let sstate = load_state(&sdir).unwrap();
    assert!(
        sstate
            .outward_completions
            .iter()
            .any(|c| c.card == 1 && c.outcome == OutwardOutcome::TimedOut),
        "{:?}",
        sstate.outward_completions
    );
}

#[test]
fn machine_ask_remote_grants_and_refreshes_snapshot() {
    use backlot_model::hollywood::CardAction;
    use backlot_model::permit::PermitKind;
    use std::process::ExitCode;

    let root = tmp("remote-card");
    let (sdir, mbase, work, _bare, _head, user_env) = setup_machine_repo(&root);
    let hdir = hollywood_dir(&root);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut stage = rt.block_on(stage_on(&core, &root, &sdir));
    let mut docs = RoleDocs::load(&sdir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let mut menv = role_env(&token, &core.socket);
    menv.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    menv.vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    menv.vars.insert("BACKLOT_TASK".into(), "t1".into());
    let snap_path = mbase.join("guard.json").to_string_lossy().into_owned();
    let sig_path = root.join("signals.jsonl").to_string_lossy().into_owned();
    let hook_args = vec![
        "--file".into(),
        sig_path,
        "--runner".into(),
        "claude".into(),
    ];
    let hook_payload = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "ssh ops@deploy.example.com uptime"},
        "cwd": work,
    })
    .to_string();

    // Before approval, hook denies ssh ops@deploy.example.com with a remote-card hint.
    let mut before_out = Vec::new();
    let mut before_in: &[u8] = hook_payload.as_bytes();
    let before_code = crate::hook::run_io_env(
        &hook_args,
        &menv,
        &work,
        Duration::from_secs(2),
        &mut before_in,
        &mut before_out,
    );
    assert_eq!(before_code, ExitCode::SUCCESS);
    let before_text = String::from_utf8_lossy(&before_out);
    assert!(
        before_text.contains("\"deny\"") && before_text.contains("deploy.example.com"),
        "{before_text}"
    );

    let argv: Vec<String> = [
        "ask",
        "--remote",
        "ops@deploy.example.com",
        "--why",
        "inspect staging logs",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let exit = std::thread::scope(|s| {
        let handle = s.spawn(|| maybe_role(&argv, &menv).expect("handled"));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(15));
            let _ = rt.block_on(crate::role_consume::drain_studio(
                &stage,
                &mut docs,
                &sdir,
                "acme",
                crate::live::now_ms(),
            ));
            if handle.is_finished() && load_state(&sdir).unwrap().outward_requests.len() == 1 {
                break;
            }
        }
        handle.join().unwrap()
    });
    assert_eq!(exit, ExitCode::SUCCESS);
    stage
        .cached
        .insert("acme".into(), load_state(&sdir).unwrap());
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    let hstate = load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 1);
    assert!(matches!(
        &hstate.cards[&1].action,
        CardAction::RemoteAccess { hosts, .. } if hosts == &vec!["deploy.example.com".to_string()]
    ));

    ok(&user_env, "card apply c1");
    rt.block_on(stage.hcards_async(&hdir)).unwrap();
    assert_eq!(load_hstate(&hdir).unwrap().cards[&1].state, CardState::Done);

    let sstate = load_state(&sdir).unwrap();
    assert!(sstate.permits.values().any(|p| {
        p.kind == PermitKind::Remote
            && p.role.as_deref() == Some("actor-a")
            && p.rule == "deploy.example.com"
            && p.outward
            && p.runner == "stage"
    }));
    let (events, _) = crate::store::load_events(&sdir).unwrap();
    assert!(events.iter().any(|e| {
        matches!(&e.kind, EventKind::PermitGranted { rule, .. } if rule == "deploy.example.com")
            && e.by.role == "user"
    }));
    let write = core
        .writes()
        .into_iter()
        .rev()
        .find(|w| w.on.as_deref() == Some("host-b") && w.path == snap_path)
        .expect("RemoteAccess approval must sync updated guard.json to machine");
    let updated: GuardSnapshot = serde_json::from_slice(&write.body).unwrap();
    assert_eq!(
        updated.remote_role_key("actor-t1-c1").as_deref(),
        Some("actor-a")
    );
    assert!(
        updated
            .remote_hosts_for("actor-a")
            .contains("deploy.example.com"),
        "{updated:?}"
    );

    std::fs::write(mbase.join("guard.json"), &write.body).unwrap();
    let mut after_out = Vec::new();
    let mut after_in: &[u8] = hook_payload.as_bytes();
    let after_code = crate::hook::run_io_env(
        &hook_args,
        &menv,
        &work,
        Duration::from_secs(2),
        &mut after_in,
        &mut after_out,
    );
    assert_eq!(
        after_code,
        ExitCode::SUCCESS,
        "{}",
        String::from_utf8_lossy(&after_out)
    );
    let after_text = String::from_utf8_lossy(&after_out);
    assert!(
        after_text.contains("\"allow\"") && after_text.contains("remote connection granted"),
        "{after_text}"
    );
}

/// A machine actor's `deliver` resolves its range on the machine without
/// stalling the hub. Role requests run on the server's `current_thread`
/// runtime; the range gate's blocking `machine.exec` used to hold that
/// thread, so the exec could not leave before the client's 120 s timeout
/// and the delivery was refused with `has no work area` for a work area
/// that existed. The fake machine runs real git on the test's repos.
#[tokio::test]
async fn a_machine_actor_delivers_through_the_role_wire_without_stalling() {
    use backlot_model::role_wire::{RoleAction, RoleBody};

    let root = tmp("deliver");
    let (sdir, _mbase, work, _bare, head, _) = setup_machine_repo(&root);
    git(&work, &["branch", "backlot/acme/t1", head.trim()]);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_exec_handler(std::sync::Arc::new(|p: &hc_proto::exec::ExecParams| {
        if p.on.as_deref() != Some("host-b") || p.argv.first().map(String::as_str) != Some("git") {
            return None;
        }
        let out = std::process::Command::new("git")
            .args(&p.argv[1..])
            .current_dir(p.cwd.as_deref()?)
            .output()
            .ok()?;
        Some(Ok(hc_proto::exec::ExecResult {
            stdout: hc_proto::base64::encode(&out.stdout),
            stderr: hc_proto::base64::encode(&out.stderr),
            code: out.status.code(),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 1,
        }))
    }));
    let stage = crate::role_docs_tests::stage_for(&core, &root, &sdir, "actor-t1-c1").await;
    let mut docs = RoleDocs::load(&sdir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let started = Instant::now();
    let answer = crate::role_docs_tests::post_drain_answer(
        &core,
        &stage,
        &sdir,
        &mut docs,
        &token,
        RoleAction::Deliver {
            task: Some("t1".into()),
            commits: Some("main..HEAD".into()),
            report: RoleBody::named("# delivery\n", "t1-report.md"),
            checks: Vec::new(),
            usage: None,
        },
    )
    .await
    .expect("deliver answered ok");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the gate held the runtime for {:?}",
        started.elapsed()
    );
    assert!(answer.contains("task.delivered"), "{answer}");
    assert!(
        core.execs()
            .iter()
            .any(|p| p.on.as_deref() == Some("host-b")
                && p.argv.iter().any(|a| a == "--is-inside-work-tree")),
        "the work-area probe ran on the machine"
    );
}

/// The machine's real git runs on the test's repos: a push card whose
/// remote URL moved after proposal stales at apply and never pushes.
#[test]
fn machine_push_card_stales_when_the_remote_url_moves() {
    let root = tmp("remote-drift");
    let (sdir, mbase, work, bare, _head, user_env) = setup_machine_repo(&root);
    let hdir = hollywood_dir(&root);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_exec_handler(std::sync::Arc::new(|p: &hc_proto::exec::ExecParams| {
        if p.on.as_deref() != Some("host-b") || p.argv.first().map(String::as_str) != Some("git") {
            return None;
        }
        let out = std::process::Command::new("git")
            .args(&p.argv[1..])
            .current_dir(p.cwd.as_deref()?)
            .output()
            .ok()?;
        Some(Ok(hc_proto::exec::ExecResult {
            stdout: hc_proto::base64::encode(&out.stdout),
            stderr: hc_proto::base64::encode(&out.stderr),
            code: out.status.code(),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 1,
        }))
    }));

    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("actor-t1-c1"),
                EventKind::OutwardRequested {
                    role: "actor-t1-c1".into(),
                    task: Some("t1".into()),
                    command: "git push origin HEAD:main".into(),
                    cwd: work.to_string_lossy().into_owned(),
                    argv: vec![
                        "git".into(),
                        "push".into(),
                        "origin".into(),
                        "HEAD:main".into(),
                    ],
                    why: Some("release".into()),
                    hosts: Vec::new(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(stage_on(&core, &root, &sdir));
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    let hstate = load_hstate(&hdir).unwrap();
    let card = hstate.cards.get(&1).expect("a push card");
    let backlot_model::hollywood::CardAction::Outward { remote_url, .. } = &card.action else {
        panic!("expected an outward card: {:?}", card.action);
    };
    assert_eq!(remote_url, &bare.to_string_lossy().into_owned());

    let other = root.join("other.git");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "--bare", "-b", "main"]);
    git(
        &mbase.join("repo"),
        &["remote", "set-url", "origin", other.to_str().unwrap()],
    );

    ok(&user_env, "card apply c1");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        rt.block_on(stage.hcards_async(&hdir)).unwrap();
        if load_hstate(&hdir).unwrap().cards[&1].state != CardState::Applied {
            break;
        }
        rt.block_on(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
        });
    }
    assert_eq!(
        load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Stale,
        "the moved remote stales the machine card"
    );
    assert!(
        core.execs()
            .into_iter()
            .all(|e| !e.argv.starts_with(&["git".into(), "push".into()])),
        "a stale card never executes git push"
    );
}

fn setup_ask_run_machine_snap(
    root: &Path,
    runner: &str,
    profile: &str,
    task: (&str, &str),
    checks: Vec<backlot_model::event::CheckDecl>,
    permits: Vec<(&str, backlot_model::event::PermitKind, &str)>,
    keep_runner: bool,
) -> (PathBuf, Env) {
    let (task, task_kind) = task;
    let mbase = root.join(format!("m-{runner}-{profile}-{task}-{keep_runner}"));
    let repo = mbase.join("repo");
    let work = mbase.join("work").join(task);
    let role = format!("actor-{task}-c1");
    let role_dir = mbase.join("roles").join(&role);
    for d in [&repo, &work, &role_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut created = backlot_model::testkit::studio_on_machine("host-b");
    if let EventKind::StudioCreated {
        repo: r, checks: c, ..
    } = &mut created
    {
        *r = repo.to_string_lossy().into_owned();
        *c = checks;
    }
    let mut state = backlot_model::state::StudioState::default();
    let mut seq = 0u64;
    for kind in [
        created,
        EventKind::StudioWorker {
            path: mbase.to_string_lossy().into_owned(),
        },
        backlot_model::testkit::task_created(task, task_kind, 1),
        EventKind::TaskCast {
            task: task.into(),
            candidate: "actor-a".into(),
            actor: backlot_model::event::ActorIdentity {
                runner: runner.into(),
                runner_version: None,
                model: "m".into(),
                effort: Some("high".into()),
                permission_profile: profile.into(),
            },
            reason: "test".into(),
            tier_override: false,
            priority: None,
        },
    ] {
        seq += 1;
        backlot_model::state::apply(
            &mut state,
            &backlot_model::testkit::ev(seq, "director", kind),
        );
    }
    for (id, pk, rule) in permits {
        seq += 1;
        backlot_model::state::apply(
            &mut state,
            &backlot_model::testkit::ev(
                seq,
                "user",
                EventKind::PermitGranted {
                    id: id.into(),
                    scope: backlot_model::event::PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: pk,
                    rule: rule.into(),
                    outward: false,
                    from: 1,
                    runner: "test".into(),
                },
            ),
        );
    }
    let mut snap = GuardSnapshot::from_state("acme", &state).unwrap();
    if !keep_runner {
        snap.role_runners.clear();
    }
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
    let menv = Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_ROLE_TOKEN".into(),
                "bltok_test_machine_123456".into(),
            ),
            (
                "BACKLOT_MACHINE_BASE".into(),
                mbase.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), role),
            ("BACKLOT_TASK".into(), task.into()),
        ]),
    };
    (work, menv)
}

#[test]
fn machine_ask_run_diagnoses_runner_capability_and_permits() {
    let root = tmp("machine-ask-diag");
    let checks = vec![
        backlot_model::event::CheckDecl::new("py", "sh -c 'pytest -q'", 600),
        backlot_model::event::CheckDecl::new("locked", "cargo test --locked", 600),
    ];

    for (runner, want) in [
        ("pi", "backlot approve"),
        ("omp", "backlot approve"),
        ("claude", "backlot approve"),
        ("agy", "terminal"),
        ("opencode", "terminal"),
        ("cline", "backlot check-run"),
    ] {
        let (work, menv) = setup_ask_run_machine_snap(
            &root,
            runner,
            "standard",
            ("t1", "feature"),
            checks.clone(),
            vec![("g1", backlot_model::event::PermitKind::Shell, "npm test")],
            true,
        );
        let unruled = crate::hcard_outward::validate_ask_run_machine(
            &menv,
            Some(&work),
            &["pytest".into(), "-q".into()],
        )
        .unwrap_err()
        .message()
        .to_string();
        assert!(
            unruled.contains(want) && !unruled.contains("already allowed"),
            "{runner}: {unruled}"
        );

        let quoted_check = crate::hcard_outward::validate_ask_run_machine(
            &menv,
            Some(&work),
            &["sh".into(), "-c".into(), "pytest -q".into()],
        )
        .unwrap_err()
        .message()
        .to_string();
        assert_eq!(
            quoted_check.contains("already allowed without a card"),
            matches!(runner, "pi" | "omp" | "claude"),
            "{runner} quoted check: {quoted_check}"
        );
        if matches!(runner, "pi" | "omp" | "claude") {
            let extra = crate::hcard_outward::validate_ask_run_machine(
                &menv,
                Some(&work),
                &["sh".into(), "-c".into(), "pytest -q".into(), "extra".into()],
            )
            .unwrap_err()
            .message()
            .to_string();
            assert!(
                extra.contains("backlot approve") && !extra.contains("already allowed"),
                "{runner} extra: {extra}"
            );
        }

        let shell_permit = crate::hcard_outward::validate_ask_run_machine(
            &menv,
            Some(&work),
            &["npm".into(), "test".into()],
        )
        .unwrap_err()
        .message()
        .to_string();
        assert_eq!(
            shell_permit.contains("already allowed without a card"),
            matches!(runner, "pi" | "omp" | "claude"),
            "{runner} shell permit: {shell_permit}"
        );
    }

    let pinned_check = vec![backlot_model::event::CheckDecl::new(
        "pinned",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\" test --locked",
        600,
    )];
    let (work, menv) = setup_ask_run_machine_snap(
        &root,
        "claude",
        "standard",
        ("t1", "feature"),
        pinned_check,
        Vec::new(),
        true,
    );
    for cmd in [
        vec!["cargo".into(), "test".into(), "-p".into(), "other".into()],
        vec![
            "cargo".into(),
            "test".into(),
            "--manifest-path".into(),
            "../other/Cargo.toml".into(),
        ],
        vec![
            "python3".into(),
            "tools/with space.py".into(),
            "a && git push origin HEAD:main".into(),
        ],
    ] {
        let msg = crate::hcard_outward::validate_ask_run_machine(&menv, Some(&work), &cmd)
            .unwrap_err()
            .message()
            .to_string();
        assert!(
            msg.contains("backlot approve")
                && !msg.contains("cannot run via a card")
                && !msg.contains("already allowed"),
            "{cmd:?}: {msg}"
        );
    }
}

#[test]
fn machine_ask_run_enforces_readonly_audit_hard_deny_and_legacy_snapshot() {
    let root = tmp("machine-ask-ro");
    for (profile, task, kind) in [("readonly", "t1", "feature"), ("standard", "t2", "audit")] {
        let (work, menv) = setup_ask_run_machine_snap(
            &root,
            "pi",
            profile,
            (task, kind),
            Vec::new(),
            vec![("g1", backlot_model::event::PermitKind::Shell, "touch *")],
            true,
        );
        let denied = crate::hcard_outward::validate_ask_run_machine(
            &menv,
            Some(&work),
            &["touch".into(), "x.tmp".into()],
        )
        .unwrap_err()
        .message()
        .to_string();
        assert!(
            !denied.contains("already allowed"),
            "{profile}/{kind}: {denied}"
        );
        assert!(
            denied.contains("read-only") || denied.contains("audit"),
            "{profile}/{kind}: {denied}"
        );
        let ro_ls =
            crate::hcard_outward::validate_ask_run_machine(&menv, Some(&work), &["ls".into()])
                .unwrap_err()
                .message()
                .to_string();
        assert!(ro_ls.contains("already allowed without a card"), "{ro_ls}");
    }

    let (work, menv) = setup_ask_run_machine_snap(
        &root,
        "pi",
        "standard",
        ("t1", "feature"),
        Vec::new(),
        Vec::new(),
        true,
    );
    for cmd in [
        vec!["env".into()],
        vec!["cat".into(), ".env".into()],
        vec!["sh".into(), "-c".into(), "git status && cat .env".into()],
    ] {
        let err = crate::hcard_outward::validate_ask_run_machine(&menv, Some(&work), &cmd)
            .unwrap_err()
            .message()
            .to_string();
        assert!(
            err.contains("refused by backlot")
                && err.contains("cannot run via a card")
                && !err.contains("already allowed"),
            "{cmd:?}: {err}"
        );
    }

    let (unver_work, mut unver_env) = setup_ask_run_machine_snap(
        &root,
        "claude",
        "standard",
        ("t1", "feature"),
        vec![backlot_model::event::CheckDecl::new(
            "locked",
            "cargo test --locked",
            600,
        )],
        vec![("g1", backlot_model::event::PermitKind::Shell, "pytest -q")],
        true,
    );
    unver_env.vars.insert(
        "BACKLOT_ROLE".into(),
        backlot_model::hollywood::HOLLYWOOD.into(),
    );
    let unver_info = crate::guard::load_studio_guard_info(&unver_env);
    assert!(!unver_info.role_verified);
    assert!(unver_info.runner.is_none());
    assert!(!unver_info.declared_checks.is_empty());
    let unver_msg = crate::hcard_outward::validate_ask_run_machine(
        &unver_env,
        Some(&unver_work),
        &["cargo".into(), "test".into(), "--locked".into()],
    )
    .unwrap_err()
    .message()
    .to_string();
    assert_eq!(unver_msg, "outward cwd must stay inside the role work area");

    let (legacy_work, legacy_menv) = setup_ask_run_machine_snap(
        &root,
        "pi",
        "standard",
        ("t1", "feature"),
        Vec::new(),
        Vec::new(),
        false,
    );
    let legacy = crate::hcard_outward::validate_ask_run_machine(
        &legacy_menv,
        Some(&legacy_work),
        &["pytest".into(), "-q".into()],
    )
    .unwrap_err()
    .message()
    .to_string();
    assert_eq!(legacy, "'pytest -q' is already allowed without a card");
}
