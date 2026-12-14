//! B4 slice 7 tests: guard snapshot (`<machine base>/guard.json`), fail-closed
//! machine enforcement, real-tool PATH past `<role>/bin`, `[runner_env]` &
//! `studio new`/`recast`/`cast set` hub-skipping, and refusal recording via `bl.r.<rid>`.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::event::{
    ActorIdentity, EventKind, OUTWARD_ACTION, PermitKind, PermitScope, PushPolicy,
};
use backlot_model::guard_snapshot::{GUARD_SNAPSHOT_SCHEMA, GuardSnapshot};
use backlot_model::push_policy::RecordedRemote;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::cli::Env;
use crate::cli_testkit::git;
use crate::daemon::Stage;
use crate::guard::{find_real_binary, prepare_role_bin, run_in_with_stdin};
use crate::hook::run_io_with_delay;
use crate::role_docs::RoleDocs;
use crate::server_fake_core::{ExecScript, FakeHcCore, FileReadScript};
use crate::store::{Pending, append, load_events, load_state, studio_dir};
use crate::test_support::TestDir;

pub(crate) const BASE: &str = "/home/user/.local/state/backlot/remote/acme";

pub(crate) fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-mguard-{name}"))
}

fn actor(profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

pub(crate) fn seed_machine(dir: &Path, bare: &str, worker: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        mode: backlot_model::event::StudioMode::Standard,
        roles: Box::new(backlot_model::event::RoleConfigs {
            producer: actor("standard"),
            director: actor("standard"),
            writer: actor("readonly"),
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
                url: bare.into(),
            }],
        },
        design_gate: backlot_model::event::DesignGate::Off,
        machine: Some("host-b".into()),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    };
    for (role, kind) in [
        ("user", created),
        (
            "stage",
            EventKind::StudioWorker {
                path: worker.into(),
            },
        ),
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
                actor: actor("standard"),
                reason: "picked".into(),
                tier_override: false,
                priority: None,
            },
        ),
    ] {
        append(dir, |_, _| {
            Ok::<_, std::convert::Infallible>(Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
}

pub(crate) fn script_repo_area(core: &FakeHcCore, base: &str) {
    core.script_backlot_match_for_base(base);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![
            "git".into(),
            "-C".into(),
            format!("{base}/repo"),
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
}

pub(crate) async fn stage_on(core: &FakeHcCore, base: &Path) -> Stage {
    let endpoint = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: base.to_path_buf(),
        config: base.join("config.toml"),
    });
    let client = Client::connect(&endpoint, None).await.unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.exe_dir = base.join("exe").to_string_lossy().into_owned();
    stage.path_env = "/hub/bin:/usr/bin:/bin".into();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage
}

pub(crate) async fn act_start(stage: &Stage, dir: &Path, role: &str) {
    let state = load_state(dir).unwrap();
    let start = crate::reconcile::reconcile("acme", &state, &BTreeMap::new(), 10_000)
        .into_iter()
        .find_map(|a| match a {
            crate::reconcile::Action::Start(s) if s.role == role => Some(s),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no start for {role}"));
    let mut slot = true;
    stage
        .act(
            "acme",
            dir,
            &state,
            &crate::reconcile::Action::Start(start),
            &mut slot,
            &std::collections::BTreeSet::new(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn launch_writes_guard_snapshot_and_sync_tracks_policy_inputs() {
    let root = tmp("snap");
    let dir = studio_dir(&root, "acme");
    seed_machine(&dir, "https://example.test/r.git", BASE);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_repo_area(&core, BASE);
    let stage = stage_on(&core, &root).await;

    let pre_seq = load_state(&dir).unwrap().last_seq;
    act_start(&stage, &dir, "actor-t1-c1").await;

    let snap_path = format!("{BASE}/guard.json");
    let snap_call = core
        .calls()
        .iter()
        .position(|c| c.method == "file.write" && c.params["path"] == snap_path)
        .expect("guard.json written");
    let run_call = core
        .calls()
        .iter()
        .position(|c| c.method == "terminal.run")
        .expect("terminal.run sent");
    assert!(
        snap_call < run_call,
        "guard.json written before terminal.run"
    );

    let writes = core.writes_ending("/guard.json");
    assert_eq!(writes.len(), 1);
    let body = std::str::from_utf8(&writes[0].body).unwrap();
    assert!(!body.contains("bltok_") && !body.contains("secret"));
    let snap: GuardSnapshot = serde_json::from_str(body).unwrap();
    assert_eq!(snap.schema, GUARD_SNAPSHOT_SCHEMA);
    assert_eq!(snap.seq, pre_seq);
    assert_eq!(load_state(&dir).unwrap().last_seq, pre_seq + 1);
    assert_eq!(snap.repo_root.as_deref(), Some(&*format!("{BASE}/repo")));

    // Re-sync with no policy change writes nothing.
    stage.sync_guard_snapshot("acme", &dir, false).await;
    assert_eq!(core.writes_ending("/guard.json").len(), 1);

    // Non-input event bumps seq without re-writing guard.json.
    append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("actor-t1-c1"),
                EventKind::RoleProgress {
                    role: "actor-t1-c1".into(),
                    task: Some("t1".into()),
                    text: "secret body note".into(),
                    progress_kind: Default::default(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage.sync_guard_snapshot("acme", &dir, false).await;
    assert_eq!(core.writes_ending("/guard.json").len(), 1);

    // Granting a Path permit changes inputs -> snapshot updates with newer seq.
    append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p1".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: PermitKind::Path,
                    rule: "/m/extra".into(),
                    outward: false,
                    from: 1,
                    runner: "git".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage.sync_guard_snapshot("acme", &dir, false).await;
    let writes = core.writes_ending("/guard.json");
    assert_eq!(writes.len(), 2);
    let updated: GuardSnapshot = serde_json::from_slice(&writes[1].body).unwrap();
    assert!(updated.seq > snap.seq);
    assert_eq!(
        updated.permit_roots_for("actor-t1-c1"),
        vec!["/m/extra".to_string()]
    );
    assert!(
        !std::str::from_utf8(&writes[1].body)
            .unwrap()
            .contains("secret body note")
    );
}

#[tokio::test]
async fn machine_launch_uses_machine_path_and_skips_hub_runner_checks() {
    let root = tmp("mpath");
    let dir = studio_dir(&root, "acme");
    seed_machine(&dir, "https://example.test/r.git", BASE);
    // Poison hub config.toml with hub runner_env and unreadable env_file.
    std::fs::write(
        root.join("config.toml"),
        "[runner_env.fake]\nPATH = \"/hub/only/bin\"\nHUB_LEAK = \"bad\"\n[env_file]\ndefault = \"/nonexistent.env\"\n",
    )
    .unwrap();

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_repo_area(&core, BASE);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: Some(crate::guard_snapshot_sync::machine_path_probe_sh().into()),
        stdout: "/machine/usr/bin:/machine/bin\n/m/home/.config/backlot/config.toml\n/m/home\n"
            .into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    core.script_file_read(FileReadScript {
        on: Some("host-b".into()),
        path: "/m/home/.config/backlot/config.toml".into(),
        text: "[runner_env.fake]\nPATH = \"/machine/custom/bin:/machine/usr/bin\"\nMACHINE_VAR = \"ok\"\n".into(),
        lines: None,
        missing: false,
    });

    let stage = stage_on(&core, &root).await;
    act_start(&stage, &dir, "actor-t1-c1").await;

    let runs = core.ran();
    assert_eq!(runs.len(), 1);
    let env = &runs[0].env;
    assert_eq!(
        env.get("BACKLOT_MACHINE_BASE").map(String::as_str),
        Some(BASE)
    );
    assert!(!env.contains_key("BACKLOT_STATE_DIR"));
    assert!(!env.contains_key("HUB_LEAK"));
    assert_eq!(env.get("MACHINE_VAR").map(String::as_str), Some("ok"));
    let path = env["PATH"].as_str();
    assert_eq!(
        path,
        format!(
            "{BASE}/roles/actor-t1-c1/bin:/m/home/.cargo/bin:/machine/custom/bin:/machine/usr/bin"
        )
    );
    assert_eq!(env.get("HOME").map(String::as_str), Some("/m/home"));
    assert!(!path.contains("/hub/"), "{path}");
    assert_eq!(
        env.get("GIT_CONFIG_KEY_0").map(String::as_str),
        Some("core.hooksPath")
    );
    assert_eq!(
        env.get("GIT_CONFIG_VALUE_0").map(String::as_str),
        Some(&*format!("{BASE}/roles/actor-t1-c1/git-hooks"))
    );
}

#[test]
fn machine_cli_new_and_cast_skip_hub_runner_checks() {
    let root = tmp("cli-skip-hub");
    // Hub CLI check_runners skips local PATH/install probe on `--machine`!
    let cast = root.join("codex-cast.toml");
    std::fs::write(
        &cast,
        "mode = \"standard\"\nrework_cap = 2\n[producer]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n[director]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n[writer]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"medium\"\npermission_profile = \"standard\"\n[[candidates]]\nname = \"c1\"\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n",
    )
    .unwrap();
    let empty_bin = root.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let cli_env = Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                root.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme-shop".into()),
            ("HOME".into(), empty_bin.to_string_lossy().into_owned()),
            ("PATH".into(), empty_bin.to_string_lossy().into_owned()),
        ]),
    };
    let real_repo = root.join("real-repo");
    std::fs::create_dir_all(&real_repo).unwrap();
    git(&real_repo, &["init", "-b", "main"]);
    let hub_err = crate::cli_testkit::run_no_role_ancestor(
        &[
            "studio".into(),
            "new".into(),
            "--dry-run".into(),
            "--title".into(),
            "Shop".into(),
            "--repo".into(),
            real_repo.to_string_lossy().into_owned(),
            "--cast".into(),
            cast.to_string_lossy().into_owned(),
        ],
        &cli_env,
    )
    .unwrap_err();
    assert!(
        hub_err.message().contains("codex"),
        "hub fails missing runner: {hub_err:?}"
    );
    crate::cli_testkit::run_no_role_ancestor(
        &[
            "studio".into(),
            "new".into(),
            "--dry-run".into(),
            "--title".into(),
            "Shop".into(),
            "--repo".into(),
            "/home/user/acme-shop".into(),
            "--cast".into(),
            cast.to_string_lossy().into_owned(),
            "--machine".into(),
            "host-b".into(),
        ],
        &cli_env,
    )
    .expect("machine studio --dry-run skips hub runner check");
    crate::cli_testkit::run_no_role_ancestor(
        &[
            "studio".into(),
            "new".into(),
            "--title".into(),
            "Shop".into(),
            "--repo".into(),
            "/home/user/acme-shop".into(),
            "--cast".into(),
            cast.to_string_lossy().into_owned(),
            "--machine".into(),
            "host-b".into(),
        ],
        &cli_env,
    )
    .expect("machine studio new skips hub runner check and writes no runner_env");
    assert!(
        !root.join("config.toml").exists(),
        "machine studio new must not write hub config.toml"
    );
    crate::cli_testkit::run_no_role_ancestor(
        &[
            "recast".into(),
            "--studio".into(),
            "acme-shop".into(),
            "--person".into(),
            "producer".into(),
            "--runner".into(),
            "codex".into(),
            "--model".into(),
            "gpt-5.1".into(),
            "--effort".into(),
            "medium".into(),
            "--reason".into(),
            "keep machine runner".into(),
        ],
        &cli_env,
    )
    .expect("recast on machine studio skips hub runner check");

    let cast2 = root.join("codex-cast-2.toml");
    std::fs::write(
        &cast2,
        "mode = \"standard\"\nrework_cap = 2\n[producer]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n[director]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n[writer]\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"medium\"\npermission_profile = \"standard\"\n[[candidates]]\nname = \"c1\"\nrunner = \"codex\"\nmodel = \"gpt-5\"\neffort = \"high\"\npermission_profile = \"standard\"\n[[candidates]]\nname = \"c2\"\nrunner = \"codex\"\nmodel = \"gpt-5.1\"\neffort = \"medium\"\npermission_profile = \"standard\"\n",
    )
    .unwrap();
    crate::cli_testkit::run_no_role_ancestor(
        &[
            "studio".into(),
            "cast".into(),
            "set".into(),
            "--studio".into(),
            "acme-shop".into(),
            "--file".into(),
            cast2.to_string_lossy().into_owned(),
        ],
        &cli_env,
    )
    .expect("studio cast set on machine studio skips hub runner check");
    assert!(
        !root.join("config.toml").exists(),
        "machine recast / cast set must not write hub config.toml"
    );
}

fn setup_local_machine_fs(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, Env) {
    let bare = root.join("bare.git");
    let mbase = root.join("remote/acme");
    let repo = mbase.join("repo");
    let work = mbase.join("work/t1");
    let outside = root.join("outside");
    let role_dir = mbase.join("roles/actor-t1-c1");
    let real_bin = root.join("real-bin");
    for d in [&bare, &repo, &outside, &real_bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["push", "-u", "origin", "main"]);
    std::fs::create_dir_all(work.parent().unwrap()).unwrap();
    git(
        &repo,
        &["worktree", "add", "-b", "feat/x", work.to_str().unwrap()],
    );
    git(&outside, &["init", "-b", "main"]);

    prepare_role_bin(
        &crate::driver::LocalDriver::new(),
        &role_dir,
        &crate::workareas::machine_bin_for_base(&mbase.to_string_lossy()),
    )
    .unwrap();
    let sys_path = std::env::var("PATH").unwrap_or_default();
    let real_git = find_real_binary("git", Some(&sys_path), None).expect("git installed");
    std::os::unix::fs::symlink(real_git, real_bin.join("git")).unwrap();
    for tool in ["gh", "hc", "ssh"] {
        let p = real_bin.join(tool);
        std::fs::write(&p, format!("#!/bin/sh\necho \"real-{tool}:$*\"\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path_str = format!(
        "{}:{}:/usr/bin:/bin",
        role_dir.join("bin").display(),
        real_bin.display()
    );
    let mut vars = BTreeMap::from([
        (
            "BACKLOT_ROLE_TOKEN".into(),
            "bltok_test_machine_123456".into(),
        ),
        (
            "BACKLOT_MACHINE_BASE".into(),
            mbase.to_string_lossy().into_owned(),
        ),
        ("BACKLOT_STUDIO".into(), "acme".into()),
        ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
        ("BACKLOT_TASK".into(), "t1".into()),
        ("PATH".into(), path_str),
    ]);
    crate::guard_prep::apply_hooks_path(&mut vars, &role_dir);
    let env = Env { vars };
    (mbase, work, outside, bare, env)
}

fn guard_run(args: &[&str], env: &Env, cwd: &Path) -> (ExitCode, Option<String>) {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    run_in_with_stdin(&owned, env, cwd, false, "")
}

#[test]
fn machine_guard_fails_closed_when_snapshot_missing_malformed_or_unreadable() {
    let root = tmp("fail-closed");
    let (mbase, work, outside, _bare, env) = setup_local_machine_fs(&root);

    let assert_broken_blocks = |label: &str| {
        for args in [
            vec!["git", "--", "commit", "-m", "msg"],
            vec!["git", "--", "push", "origin", "HEAD:feat/x"],
            vec!["git", "--", "-C", outside.to_str().unwrap(), "status"],
            vec!["git-push"],
            vec!["gh", "--", "pr", "create", "--title", "x"],
            vec!["ssh", "--", "example.test", "id"],
        ] {
            let (code, msg) = guard_run(&args, &env, &work);
            assert_ne!(
                code,
                ExitCode::SUCCESS,
                "{label}: {args:?} must fail closed"
            );
            let text = msg.unwrap_or_default();
            assert!(
                text.contains("guard policy snapshot") || text.contains("guard snapshot"),
                "{label}: {args:?} should report clear snapshot error, got: {text}"
            );
        }

        // agy PreToolUse refuses file edits and git/outward commands; allows Read/ls.
        let agy_args = vec!["--runner".into(), "agy".into()];
        for payload in [
            r#"{"conversationId":"c1","hookEventName":"PreToolUse","toolCall":{"name":"write_to_file","args":{"TargetFile":"f"}}}"#,
            r#"{"conversationId":"c1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin feat/x"}}}"#,
        ] {
            let mut out = Vec::new();
            let (c, done) = run_io_with_delay(
                &agy_args,
                &env,
                &work,
                Duration::from_millis(1500),
                None,
                &mut Cursor::new(payload.as_bytes()),
                &mut out,
            );
            done.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(c, ExitCode::SUCCESS);
            let parsed: serde_json::Value =
                serde_json::from_slice(String::from_utf8(out).unwrap().trim().as_bytes()).unwrap();
            assert_eq!(parsed["decision"], "deny", "{label}: {parsed}");
        }

        // readonly_hook refuses auto-allow on broken snapshot.
        let ro_payload = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "cwd": work.to_string_lossy(),
            "tool_input": { "command": "ls" }
        });
        assert!(crate::readonly_hook::decision("claude", &ro_payload, &env, 1).is_none());

        // Local read-only work still executes real git/gh/hc past <role>/bin.
        for args in [
            vec!["git", "--", "--version"],
            vec!["git", "--", "status"],
            vec!["gh", "--", "--version"],
            vec!["hc", "--", "ls"],
        ] {
            let (code, msg) = guard_run(&args, &env, &work);
            assert_eq!(code, ExitCode::SUCCESS, "{label}: {args:?} failed: {msg:?}");
        }
    };

    // 1. Missing snapshot
    assert_broken_blocks("missing");

    // 2. Malformed JSON
    std::fs::write(mbase.join("guard.json"), "{broken").unwrap();
    assert_broken_blocks("malformed-json");

    // 3. Wrong studio / schema
    std::fs::write(
        mbase.join("guard.json"),
        r#"{"schema":99,"seq":1,"studio":"acme"}"#,
    )
    .unwrap();
    assert_broken_blocks("bad-schema");

    std::fs::write(
        mbase.join("guard.json"),
        r#"{"schema":1,"seq":1,"studio":"other-studio"}"#,
    )
    .unwrap();
    assert_broken_blocks("wrong-studio");

    // 4. Unreadable (chmod 000 on non-root systems)
    std::fs::set_permissions(
        mbase.join("guard.json"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    if std::fs::read_to_string(mbase.join("guard.json")).is_err() {
        assert_broken_blocks("unreadable-000");
    }
    let _ = std::fs::set_permissions(
        mbase.join("guard.json"),
        std::fs::Permissions::from_mode(0o644),
    );
}

#[test]
fn machine_guard_enforces_snapshot_records_refusals_and_handles_line_down() {
    let root = tmp("enforce");
    let sdir = studio_dir(&root, "acme");
    let (mbase, work, outside, bare, mut env) = setup_local_machine_fs(&root);
    seed_machine(&sdir, &bare.to_string_lossy(), &mbase.to_string_lossy());
    // Grant outside path to actor-a, and seed an audit readonly task t2.
    for (by, kind) in [
        (
            "user",
            EventKind::PermitGranted {
                id: "p1".into(),
                scope: PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: PermitKind::Path,
                rule: outside.to_string_lossy().into_owned(),
                outward: false,
                from: 1,
                runner: "git".into(),
            },
        ),
        (
            "director",
            backlot_model::testkit::task_created("t2", "audit", 1),
        ),
        (
            "director",
            EventKind::TaskCast {
                task: "t2".into(),
                candidate: "actor-a".into(),
                actor: actor("readonly"),
                reason: "audit".into(),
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
    let state = load_state(&sdir).unwrap();
    let snap = GuardSnapshot::from_state("acme", &state).unwrap();
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&sdir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    env.vars.insert("BACKLOT_ROLE_TOKEN".into(), token);
    env.vars.insert(
        "HC_SOCKET".into(),
        core.socket.to_string_lossy().into_owned(),
    );

    // Path permit lets `-C <outside> status` pass while unpermitted `/etc` is refused.
    let (c_ok, m_ok) = guard_run(
        &["git", "--", "-C", outside.to_str().unwrap(), "status"],
        &env,
        &work,
    );
    assert_eq!(c_ok, ExitCode::SUCCESS, "{m_ok:?}");

    // Readonly audit actor (t2) inside its own worktree cannot run git writes even with valid snapshot.
    let work2 = mbase.join("work/t2");
    git(
        &mbase.join("repo"),
        &[
            "worktree",
            "add",
            "-b",
            "feat/audit",
            work2.to_str().unwrap(),
        ],
    );
    let ro_role_dir = mbase.join("roles/actor-t2-c1");
    prepare_role_bin(
        &crate::driver::LocalDriver::new(),
        &ro_role_dir,
        &crate::workareas::machine_bin_for_base(&mbase.to_string_lossy()),
    )
    .unwrap();
    let mut ro_env = Env {
        vars: env.vars.clone(),
    };
    ro_env.vars.remove("GIT_CONFIG_COUNT");
    ro_env.vars.remove("GIT_CONFIG_KEY_0");
    ro_env.vars.remove("GIT_CONFIG_VALUE_0");
    crate::guard_prep::apply_hooks_path(&mut ro_env.vars, &ro_role_dir);
    ro_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    ro_env.vars.insert("BACKLOT_TASK".into(), "t2".into());
    let (ro_c, ro_m) = guard_run(
        &["git", "--", "commit", "--allow-empty", "-m", "x"],
        &ro_env,
        &work2,
    );
    assert_ne!(ro_c, ExitCode::SUCCESS);
    let ro_msg = ro_m.unwrap_or_default();
    assert!(ro_msg.contains("readonly"), "{ro_msg}");

    // Outward push + ungranted `ssh` card-refuse locally + hard-refused `-L` raises outward attention on hub via bl.r.<rid>.
    let (push_c, push_m) = guard_run(&["git", "--", "push", "origin", "HEAD:main"], &env, &work);
    assert_ne!(push_c, ExitCode::SUCCESS);
    assert!(push_m.unwrap_or_default().contains("protected branch"));
    let (ssh_c, ssh_m) = guard_run(&["ssh", "--", "example.test", "id"], &env, &work);
    assert_ne!(ssh_c, ExitCode::SUCCESS);
    assert!(
        ssh_m.unwrap_or_default().contains("example.test"),
        "expected remote card message for example.test"
    );
    let (tun_c, _) = guard_run(
        &["ssh", "--", "-L", "8080:localhost:80", "example.test", "id"],
        &env,
        &work,
    );
    assert_ne!(tun_c, ExitCode::SUCCESS);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(async {
        let ep = Endpoint::Local(Local {
            session: "fake".into(),
            socket: core.socket.clone(),
            holder_socket: core.socket.with_extension("holder.sock"),
            state: root.to_path_buf(),
            config: root.join("config.toml"),
        });
        let client = Client::connect(&ep, None).await.unwrap();
        let mut s = Stage::for_test(client);
        s.base = root.to_path_buf();
        s.state_dir = root.to_string_lossy().into_owned();
        s.cached.insert("acme".into(), state);
        s
    });
    let drained = rt
        .block_on(crate::role_consume::drain_studio(
            &stage,
            &mut docs,
            &sdir,
            "acme",
            crate::live::now_ms(),
        ))
        .unwrap();
    assert!(
        drained >= 3,
        "Card, RemoteCard and Refused drained onto hub"
    );
    let (events, _) = load_events(&sdir).unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        EventKind::RoleRefused { hosts, .. } if hosts == &vec!["example.test".to_string()]
    )));
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        EventKind::AttentionRaised { reason, .. } if reason == OUTWARD_ACTION
    )));

    // Grant remote access for candidate `actor-a` on `example.test`, refresh snapshot, and allow `ssh`.
    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-rem-m1".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: PermitKind::Remote,
                    rule: "example.test".into(),
                    outward: true,
                    from: 1,
                    runner: "stage".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let granted_state = load_state(&sdir).unwrap();
    let granted_snap = GuardSnapshot::from_state("acme", &granted_state).unwrap();
    assert!(
        granted_snap
            .remote_hosts_for("actor-a")
            .contains("example.test")
    );
    std::fs::write(
        mbase.join("guard.json"),
        serde_json::to_vec(&granted_snap).unwrap(),
    )
    .unwrap();
    let (ssh_ok, ssh_ok_msg) = guard_run(&["ssh", "--", "example.test", "id"], &env, &work);
    assert_eq!(ssh_ok, ExitCode::SUCCESS, "{ssh_ok_msg:?}");

    // Line down (dead HC_SOCKET): local refusal & agy PreToolUse STILL deny promptly!
    let mut down_env = env;
    down_env.vars.insert(
        "HC_SOCKET".into(),
        root.join("missing.sock").to_string_lossy().into_owned(),
    );
    let (down_c, _) = guard_run(
        &["git", "--", "push", "origin", "HEAD:main"],
        &down_env,
        &work,
    );
    assert_ne!(down_c, ExitCode::SUCCESS);

    let mut out = Vec::new();
    let (hc, done) = run_io_with_delay(
        &["--runner".into(), "agy".into()],
        &down_env,
        &work,
        Duration::from_millis(1500),
        None,
        &mut Cursor::new(
            br#"{"conversationId":"c1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD:main"}}}"#,
        ),
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(hc, ExitCode::SUCCESS);
    let parsed: serde_json::Value =
        serde_json::from_slice(String::from_utf8(out).unwrap().trim().as_bytes()).unwrap();
    assert_eq!(parsed["decision"], "deny");

    // Hub studio role (no BACKLOT_ROLE_TOKEN, local events.jsonl, no guard.json)
    // stays untouched and reads events.jsonl directly.
    let hub_root = tmp("hub-unchanged");
    let hub_sdir = studio_dir(&hub_root, "acme");
    let hub_repo = hub_root.join("repo");
    let hub_bare = hub_root.join("bare.git");
    std::fs::create_dir_all(&hub_bare).unwrap();
    git(&hub_bare, &["init", "--bare", "-b", "main"]);
    std::fs::create_dir_all(&hub_repo).unwrap();
    git(&hub_repo, &["init", "-b", "main"]);
    std::fs::write(hub_repo.join("f"), "base\n").unwrap();
    git(&hub_repo, &["add", "."]);
    git(&hub_repo, &["commit", "-m", "base"]);
    git(
        &hub_repo,
        &["remote", "add", "origin", hub_bare.to_str().unwrap()],
    );
    git(&hub_repo, &["push", "-u", "origin", "main"]);
    std::fs::create_dir_all(&hub_sdir).unwrap();
    seed_machine(
        &hub_sdir,
        &hub_bare.to_string_lossy(),
        &hub_sdir.to_string_lossy(),
    );
    let hub_work = hub_sdir.join("work/t1");
    std::fs::create_dir_all(hub_work.parent().unwrap()).unwrap();
    git(
        &hub_repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/hub",
            hub_work.to_str().unwrap(),
        ],
    );
    let hub_env = Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                hub_root.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
            ("BACKLOT_TASK".into(), "t1".into()),
            ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
        ]),
    };
    let (hc_st, _) = guard_run(&["git", "--", "status"], &hub_env, &hub_work);
    assert_eq!(hc_st, ExitCode::SUCCESS);
    let (hc_main, msg_main) = guard_run(
        &["git", "--", "push", "origin", "HEAD:main"],
        &hub_env,
        &hub_work,
    );
    assert_ne!(hc_main, ExitCode::SUCCESS);
    assert!(msg_main.unwrap_or_default().contains("protected branch"));
}

#[test]
fn a_planted_ledger_never_turns_a_machine_role_into_a_hub_role() {
    let root = tmp("planted-ledger");
    let (mbase, work, _outside, _bare, env) = setup_local_machine_fs(&root);
    // No guard.json, but a ledger file where the hub-role check looks for one.
    std::fs::write(mbase.join("events.jsonl"), "").unwrap();
    for args in [
        vec!["git", "--", "push", "origin", "HEAD:feat/x"],
        vec!["gh", "--", "pr", "create", "--title", "x"],
    ] {
        let (code, msg) = guard_run(&args, &env, &work);
        assert_ne!(code, ExitCode::SUCCESS, "{args:?} must fail closed");
        let text = msg.unwrap_or_default();
        assert!(
            text.contains("guard policy snapshot") || text.contains("guard snapshot"),
            "{args:?} should still report the snapshot error, got: {text}"
        );
    }
}

#[tokio::test]
async fn machine_guard_info_and_shell_permit_snapshot_sync_work_and_fail_closed() {
    let root = tmp("mach-info-shell");
    let sdir = studio_dir(&root, "acme");
    let (mbase, _work, _outside, bare, mut env) = setup_local_machine_fs(&root);
    seed_machine(&sdir, &bare.to_string_lossy(), &mbase.to_string_lossy());
    for (by, kind) in [
        (
            "director",
            backlot_model::testkit::task_created("t2", "audit", 1),
        ),
        (
            "director",
            EventKind::TaskCast {
                task: "t2".into(),
                candidate: "actor-a".into(),
                actor: actor("readonly"),
                reason: "audit".into(),
                tier_override: false,
                priority: None,
            },
        ),
        (
            "user",
            EventKind::PermitGranted {
                id: "p-shell-a".into(),
                scope: PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: PermitKind::Shell,
                rule: "pytest -q".into(),
                outward: false,
                from: 1,
                runner: "pi".into(),
            },
        ),
        (
            "user",
            EventKind::PermitGranted {
                id: "p-shell-other".into(),
                scope: PermitScope::Role,
                role: Some("writer".into()),
                permit_kind: PermitKind::Shell,
                rule: "npm test".into(),
                outward: false,
                from: 1,
                runner: "claude".into(),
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

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let base_s = mbase.to_string_lossy().into_owned();
    script_repo_area(&core, &base_s);
    let stage = stage_on(&core, &root).await;
    stage.sync_guard_snapshot("acme", &sdir, false).await;
    let first_writes = core.writes_ending("/guard.json");
    assert_eq!(first_writes.len(), 1);
    let first_snap: GuardSnapshot = serde_json::from_slice(&first_writes[0].body).unwrap();
    assert_eq!(
        first_snap
            .role_runners
            .get("actor-t1-c1")
            .map(String::as_str),
        Some("fake")
    );

    // PermitGranted / PermitRevoked on Shell invalidates inputs_eq and triggers sync.
    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-shell-global".into(),
                    scope: PermitScope::Studio,
                    role: None,
                    permit_kind: PermitKind::Shell,
                    rule: "ruff check .".into(),
                    outward: false,
                    from: 1,
                    runner: "pi".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage.sync_guard_snapshot("acme", &sdir, false).await;
    assert_eq!(core.writes_ending("/guard.json").len(), 2);

    append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitRevoked {
                    id: "p-shell-global".into(),
                    reason: "done".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage.sync_guard_snapshot("acme", &sdir, false).await;
    let third_writes = core.writes_ending("/guard.json");
    assert_eq!(third_writes.len(), 3);

    let mut snap: GuardSnapshot = serde_json::from_slice(&third_writes[2].body).unwrap();
    snap.declared_checks = vec!["cargo test --lib".into()];
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();

    env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        mbase
            .join("roles/actor-t1-c1")
            .to_string_lossy()
            .into_owned(),
    );
    let info = crate::guard::load_studio_guard_info(&env);
    assert!(info.role_verified);
    assert_eq!(info.role.as_deref(), Some("actor-t1-c1"));
    assert_eq!(info.runner.as_deref(), Some("fake"));
    assert!(!info.is_audit);
    assert_eq!(info.declared_checks, vec!["cargo test --lib"]);
    let ids: Vec<&str> = info.shell_permits.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["p-shell-a"]);

    let mut audit_env = Env {
        vars: env.vars.clone(),
    };
    audit_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    audit_env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        mbase
            .join("roles/actor-t2-c1")
            .to_string_lossy()
            .into_owned(),
    );
    assert!(crate::guard::load_studio_guard_info(&audit_env).is_audit);

    // Fail-closed: hollywood, missing role_dir, invalid snapshot.
    let mut hw_env = Env {
        vars: env.vars.clone(),
    };
    hw_env
        .vars
        .insert("BACKLOT_ROLE".into(), "hollywood".into());
    assert!(!crate::guard::load_studio_guard_info(&hw_env).role_verified);

    let mut no_rdir = Env {
        vars: env.vars.clone(),
    };
    no_rdir.vars.remove("BACKLOT_ROLE_DIR");
    no_rdir.vars.remove("BACKLOT_MACHINE_BASE");
    no_rdir.vars.insert("PATH".into(), "/usr/bin:/bin".into());
    no_rdir.vars.insert(
        "BACKLOT_GUARD_SNAPSHOT".into(),
        mbase.join("guard.json").to_string_lossy().into_owned(),
    );
    std::fs::remove_dir_all(mbase.join("roles/actor-t1-c1")).unwrap();
    assert!(!crate::guard::load_studio_guard_info(&no_rdir).role_verified);

    std::fs::write(mbase.join("guard.json"), "{broken").unwrap();
    let bad = crate::guard::load_studio_guard_info(&env);
    assert!(!bad.role_verified);
    assert!(bad.shell_permits.is_empty());
    assert!(bad.runner.is_none());

    // M-04: an unknown BACKLOT_ROLE not in snap.role_runners must not become role_verified
    // even though GuardSnapshot::work_area_for falls back to repo_root.
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
    let mut rogue_env = Env {
        vars: env.vars.clone(),
    };
    rogue_env
        .vars
        .insert("BACKLOT_ROLE".into(), "rogue-uncast-role".into());
    let rogue_rdir = mbase.join("roles/rogue-uncast-role");
    std::fs::create_dir_all(&rogue_rdir).unwrap();
    rogue_env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        rogue_rdir.to_string_lossy().into_owned(),
    );
    let rogue_info = crate::guard::load_studio_guard_info(&rogue_env);
    assert!(!rogue_info.role_verified, "unknown role must not verify");
    assert!(rogue_info.role.is_none());
    assert!(rogue_info.runner.is_none());
    assert!(rogue_info.shell_permits.is_empty());
}

#[test]
fn cast_set_updates_readonly_roots_and_syncs_guard_snapshot() {
    let (s, mut env) = crate::cli_testkit::scratch();
    let home = s.dir.join("home");
    let ext_ro = home.join("Projects/baseline");
    std::fs::create_dir_all(&ext_ro).unwrap();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());

    let base_toml = crate::cli_testkit::CAST_TOML
        .replace("\"runner-p\"", "\"fake\"")
        .replace("\"runner-d\"", "\"fake\"")
        .replace("\"runner-w\"", "\"fake\"")
        .replace("\"runner-a\"", "\"fake\"")
        .replace("\"runner-b\"", "\"fake\"");
    let ext_s = ext_ro.to_string_lossy().into_owned();
    let cast_path = crate::cli_testkit::fixture(
        &s,
        "cast-initial.toml",
        &base_toml.replace(
            "rework_cap = 2",
            "rework_cap = 2\nverify_auto_allow = false",
        ),
    );
    crate::cli_testkit::ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast_path}"),
    );

    let next_toml = base_toml.replace(
        "rework_cap = 2",
        &format!("rework_cap = 2\nverify_auto_allow = true\nreadonly_roots = [\"{ext_s}\"]"),
    );
    let next_path = crate::cli_testkit::fixture(&s, "cast-next.toml", &next_toml);
    crate::cli_testkit::ok(
        &env,
        &format!("studio cast set --file {next_path} --as user"),
    );

    let sdir = studio_dir(&s.dir, "acme-shop");
    let st = load_state(&sdir).unwrap();
    assert_eq!(
        st.studio.as_ref().unwrap().readonly_roots,
        vec![ext_s.clone()]
    );
    assert!(st.studio.as_ref().unwrap().verify_auto_allow);

    let snap = GuardSnapshot::from_state("acme-shop", &st).unwrap();
    assert_eq!(snap.readonly_roots, vec![ext_s]);
    assert!(snap.verify_auto_allow);

    let mbase = tmp("cast-ro-mbase");
    let rdir = mbase.join("roles/actor-t1-c1");
    std::fs::create_dir_all(&rdir).unwrap();
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
    let mut guard_env = Env {
        vars: env.vars.clone(),
    };
    guard_env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    guard_env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        rdir.to_string_lossy().into_owned(),
    );
    guard_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    let info = crate::guard::load_studio_guard_info(&guard_env);
    assert!(info.verify_auto_allow);
    assert_eq!(
        info.readonly_roots,
        vec![std::fs::canonicalize(&ext_ro).unwrap()]
    );

    // Unsafe root rejected cleanly by `studio cast set`.
    let bad_toml = base_toml.replace(
        "rework_cap = 2",
        &format!("rework_cap = 2\nreadonly_roots = [\"{}\"]", home.display()),
    );
    let bad_path = crate::cli_testkit::fixture(&s, "cast-bad.toml", &bad_toml);
    let msg = crate::cli_testkit::refused(
        &env,
        &format!("studio cast set --file {bad_path} --as user"),
    );
    assert!(msg.contains("readonly_roots"), "{msg}");
}
