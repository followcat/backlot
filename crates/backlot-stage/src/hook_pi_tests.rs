//! Fail-first tests for `backlot hook pi` / `backlot hook --runner pi`:
//! studio/machine role mode, standalone `--worktree` mode, fail-closed payloads,
//! `commands.len() != 1`, `PermitAutoAllow` signal recording, and `hollywood` D17a.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::event::{EventKind, PermitKind, PermitScope, RefusalDisposition};
use backlot_model::{EventBy, NewEvent};
use serde_json::{Value, json};

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, fixture, ok, scratch};
use crate::hook::run_io_env;
use crate::store::{load_events, studio_dir};
use crate::test_support::TestDir;

fn invoke_pi(args: &[&str], env: &Env, cwd: &Path, payload: &[u8]) -> Value {
    let argv: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let mut inp = payload;
    let mut out = Vec::new();
    let code = run_io_env(
        &argv,
        env,
        cwd,
        Duration::from_millis(1500),
        &mut inp,
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let text = String::from_utf8(out).unwrap();
    serde_json::from_str(text.trim())
        .unwrap_or_else(|e| panic!("pi hook must emit valid JSON: {e}: `{text}`"))
}

fn bash_payload(cwd: &Path, cmd: &str) -> Vec<u8> {
    json!({
        "cwd": cwd,
        "tool_call": { "name": "run_commands", "input": { "commands": [cmd] } },
    })
    .to_string()
    .into_bytes()
}

fn setup_studio_role(role: &str) -> (crate::cli_testkit::Scratch, Env, PathBuf, PathBuf, PathBuf) {
    let (s, mut env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sdir = studio_dir(&s.dir, "acme-shop");
    let work = sdir.join("work/integration");
    fs::create_dir_all(work.join("config")).unwrap();
    fs::write(work.join("config/models.json"), "{}\n").unwrap();
    fs::write(work.join(".env"), "SECRET=1\n").unwrap();
    let home = s.files.join("decoy-home");
    fs::create_dir_all(&home).unwrap();
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), role.into());
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let sig = sdir.join("roles").join(role).join("signals.jsonl");
    (s, env, sdir, work, sig)
}

#[test]
fn studio_role_supports_positional_and_flag_runners_ignores_worktree_and_logs_auto_allow() {
    let (s, env, _sdir, work, sig) = setup_studio_role("director");
    let decoy = s.files.join("decoy-wt");
    fs::create_dir_all(&decoy).unwrap();
    fs::write(decoy.join("outside.txt"), "nope\n").unwrap();

    // Both `--runner pi` and positional `pi` work, and record PermitAutoAllow when `--file` is given.
    let sig_s = sig.to_string_lossy().into_owned();
    let decoy_s = decoy.to_string_lossy().into_owned();
    for args in [
        vec!["--runner", "pi", "--worktree", &decoy_s, "--file", &sig_s],
        vec!["pi", "--worktree", &decoy_s, "--file", &sig_s],
        vec!["pi"],
    ] {
        let out = invoke_pi(
            &args,
            &env,
            &work,
            &bash_payload(&work, "cat config/models.json"),
        );
        assert_eq!(out["cancel"], false, "{args:?}: {out}");
    }
    let log = fs::read_to_string(&sig).unwrap();
    assert!(log.contains("PermitAutoAllow"), "{log}");

    // `--worktree` MUST be ignored in role env: decoy path stays denied.
    let deny = invoke_pi(
        &["pi", "--worktree", &decoy_s, "--file", &sig_s],
        &env,
        &work,
        &bash_payload(&work, &format!("cat {decoy_s}/outside.txt")),
    );
    assert_eq!(deny["cancel"], true, "{deny}");

    // Secret `.env` inside worktree stays denied even in role env.
    let env_deny = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, "cat .env"));
    assert_eq!(env_deny["cancel"], true, "{env_deny}");

    // PreToolUse fallback accepted when `tool_call` is absent; denied if present with wrong shape.
    let pre =
        json!({"hook_event_name": "PreToolUse", "cwd": work, "tool_input": {"command": "ls"}})
            .to_string();
    assert_eq!(
        invoke_pi(&["pi"], &env, &work, pre.as_bytes())["cancel"],
        false
    );
    let dual = json!({
        "cwd": work,
        "tool_call": {"name": "other", "input": {"command": "ls"}},
        "tool_input": {"command": "ls"},
    })
    .to_string();
    assert_eq!(
        invoke_pi(&["pi"], &env, &work, dual.as_bytes())["cancel"],
        true
    );
}

#[test]
fn studio_role_honors_path_permit_remote_grant_and_hollywood_d17a() {
    let (s, env, sdir, work, sig) = setup_studio_role("director");
    let extra = s.files.join("extra-checkout");
    fs::create_dir_all(&extra).unwrap();
    fs::write(extra.join("ok.txt"), "ok\n").unwrap();
    let cmd = format!("cat {}/ok.txt", extra.display());

    assert_eq!(
        invoke_pi(&["pi"], &env, &work, &bash_payload(&work, &cmd))["cancel"],
        true
    );

    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-path-1".into(),
                    scope: PermitScope::Role,
                    role: Some("director".into()),
                    permit_kind: PermitKind::Path,
                    rule: extra.to_string_lossy().into_owned(),
                    outward: false,
                    from: 1,
                    runner: "stage".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(
        invoke_pi(&["pi"], &env, &work, &bash_payload(&work, &cmd))["cancel"],
        false
    );

    // Remote host refused with Card before grant, allowed after grant, hard option refused.
    let sig_s = sig.to_string_lossy().into_owned();
    let before = invoke_pi(
        &["pi", "--file", &sig_s],
        &env,
        &work,
        &bash_payload(&work, "ssh host-a uptime"),
    );
    assert_eq!(before["cancel"], true, "{before}");
    let (events, _) = load_events(&sdir).unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        EventKind::RoleRefused { disposition: RefusalDisposition::Card, hosts, .. }
            if hosts == &vec!["host-a".to_string()]
    )));

    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-rem-1".into(),
                    scope: PermitScope::Role,
                    role: Some("director".into()),
                    permit_kind: PermitKind::Remote,
                    rule: "host-a".into(),
                    outward: true,
                    from: 2,
                    runner: "stage".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(
        invoke_pi(
            &["pi"],
            &env,
            &work,
            &bash_payload(&work, "ssh host-a uptime")
        )["cancel"],
        false
    );
    assert_eq!(
        invoke_pi(
            &["pi"],
            &env,
            &work,
            &bash_payload(&work, "ssh -L 8080:localhost:80 host-a id")
        )["cancel"],
        true
    );

    // `hollywood` stays D17a-restricted: unruled `ls` fails closed.
    let mut hw_env = Env {
        vars: env.vars.clone(),
    };
    hw_env.vars.remove("BACKLOT_STUDIO");
    hw_env
        .vars
        .insert("BACKLOT_ROLE".into(), "hollywood".into());
    assert_eq!(
        invoke_pi(&["pi"], &hw_env, &work, &bash_payload(&work, "ls"))["cancel"],
        true
    );
}

#[test]
fn role_and_standalone_fail_closed_on_snapshot_error_bad_payload_and_worktree_bounds() {
    let dir = TestDir::new("bl-hook-pi-standalone");
    let wt = dir.join("work");
    let outside = dir.join("outside");
    let decoy_home = dir.join("decoy-home");
    fs::create_dir_all(wt.join("config")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&decoy_home).unwrap();
    fs::write(wt.join("config/models.json"), "{}\n").unwrap();
    fs::write(outside.join("secret.txt"), "TOP\n").unwrap();

    // Machine-role snapshot_error (missing snapshot in BACKLOT_MACHINE_BASE) fails closed.
    let mut mach_env = Env::default();
    mach_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    mach_env
        .vars
        .insert("BACKLOT_ROLE_TOKEN".into(), "tok".into());
    mach_env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        dir.join("missing-mach").to_string_lossy().into_owned(),
    );
    assert_eq!(
        invoke_pi(&["pi"], &mach_env, &wt, &bash_payload(&wt, "ls"))["cancel"],
        true
    );

    // Standalone mode: valid `--worktree` allows safe read, denies `ls ~` and outside paths.
    let mut std_env = Env::default();
    std_env
        .vars
        .insert("HOME".into(), decoy_home.to_string_lossy().into_owned());
    let wt_s = wt.to_string_lossy().into_owned();
    assert_eq!(
        invoke_pi(
            &["pi", "--worktree", &wt_s],
            &std_env,
            &wt,
            &bash_payload(&wt, "cat config/models.json")
        )["cancel"],
        false
    );
    for denied in ["ls ~", "cat ../outside/secret.txt", "git push origin main"] {
        assert_eq!(
            invoke_pi(
                &["pi", "--worktree", &wt_s],
                &std_env,
                &wt,
                &bash_payload(&wt, denied)
            )["cancel"],
            true,
            "{denied}"
        );
    }

    // Missing, empty, relative, or `/` `--worktree` fail closed.
    for args in [
        vec!["pi"],
        vec!["--runner", "pi"],
        vec!["pi", "--worktree", ""],
        vec!["pi", "--worktree", "work"],
        vec!["pi", "--worktree", "/"],
    ] {
        assert_eq!(
            invoke_pi(&args, &std_env, &wt, &bash_payload(&wt, "ls"))["cancel"],
            true,
            "{args:?}"
        );
    }

    // Malformed payloads, `commands.len() != 1`, and missing/relative `cwd` fail closed.
    for raw in [
        b"not json{".as_slice(),
        b"".as_slice(),
        br#"{"tool_call":{"name":"run_commands","input":{"commands":[]}}}"#.as_slice(),
    ] {
        assert_eq!(
            invoke_pi(&["pi", "--worktree", &wt_s], &std_env, &wt, raw)["cancel"],
            true
        );
    }
    for payload in [
        json!({"cwd": wt, "tool_call": {"name": "run_commands", "input": {"commands": ["ls", "pwd"]}}}),
        json!({"cwd": wt, "tool_call": {"name": "run_commands", "input": {"commands": [""]}}}),
        json!({"cwd": wt, "tool_call": {"name": "run_commands", "input": {"commands": [123]}}}),
        json!({"cwd": "", "tool_call": {"name": "run_commands", "input": {"commands": ["ls"]}}}),
        json!({"cwd": "sub", "tool_call": {"name": "run_commands", "input": {"commands": ["ls"]}}}),
        json!({"tool_call": {"name": "run_commands", "input": {"commands": ["ls"]}}}),
    ] {
        let bytes = payload.to_string().into_bytes();
        assert_eq!(
            invoke_pi(&["pi", "--worktree", &wt_s], &std_env, &wt, &bytes)["cancel"],
            true,
            "{payload}"
        );
    }
}
