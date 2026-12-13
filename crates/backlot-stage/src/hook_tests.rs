//! `backlot hook` (S9f): the written line's shape and caps, and
//! every failure path exiting 0 — bad JSON, a missing `--file`,
//! closed or failing stdin, an unwritable file.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::hook::{LINE_CAP, run_io};
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-hook-test")
}

fn args(file: &Path) -> Vec<String> {
    vec!["--file".into(), file.to_string_lossy().into_owned()]
}

fn run(argv: &[String], stdin: &[u8]) -> ExitCode {
    run_io(argv, &mut &*stdin)
}

fn lines(file: &Path) -> Vec<Value> {
    std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_permission_request_writes_one_line() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    let payload = json!({
        "session_id": "s-1",
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": "cargo test", "description": "run the tests"},
        "transcript_path": "/secret/transcript",
        "cwd": "/home/user/acme-shop",
    });
    assert_eq!(
        run(&args(&file), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    let got = lines(&file);
    let [line] = &got[..] else {
        panic!("want one line")
    };
    assert!(line["ts_ms"].as_u64().unwrap() > 0);
    assert_eq!(line["event"], "PermissionRequest");
    assert_eq!(line["session_id"], "s-1");
    assert_eq!(line["tool_name"], "Bash");
    assert_eq!(
        line["tool_input"],
        json!({"command": "cargo test", "description": "run the tests"})
    );
    assert_eq!(line["cwd"], "/home/user/acme-shop");
    // Nothing extra: no transcript_path or prompt.
    let keys: Vec<&String> = line.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 6, "{keys:?}");
}

#[test]
fn a_file_tool_keeps_its_path_and_other_tools_keep_none() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    for (name, input, want) in [
        (
            "Write",
            json!({"file_path": "/home/user/a.rs", "content": "long"}),
            json!({"file_path": "/home/user/a.rs"}),
        ),
        ("WebFetch", json!({"url": "http://x"}), Value::Null),
    ] {
        let payload = json!({
            "session_id": "s-1", "hook_event_name": "PermissionRequest",
            "tool_name": name, "tool_input": input,
        });
        assert_eq!(
            run(&args(&file), payload.to_string().as_bytes()),
            ExitCode::SUCCESS
        );
        let got = lines(&file);
        assert_eq!(got.last().unwrap()["tool_input"], want, "{name}");
    }
}

#[test]
fn notification_and_stop_failure_carry_their_kinds() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    for payload in [
        json!({"session_id": "s-1", "hook_event_name": "Notification",
               "notification_type": "permission_prompt"}),
        json!({"session_id": "s-1", "hook_event_name": "StopFailure",
               "error": "rate_limit"}),
        json!({"session_id": "s-1", "hook_event_name": "Stop"}),
    ] {
        assert_eq!(
            run(&args(&file), payload.to_string().as_bytes()),
            ExitCode::SUCCESS
        );
    }
    let lines = lines(&file);
    assert_eq!(lines[0]["notification_type"], "permission_prompt");
    assert_eq!(lines[1]["error"], "rate_limit");
    assert!(lines[2].get("notification_type").is_none());
    assert!(lines[2].get("error").is_none());
}

#[test]
fn strings_and_the_line_stay_under_their_caps() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    // A 3499-byte command whose byte 2000 splits an `é`: the
    // char-boundary cut gives the 1999 `x`s and the whole line fits
    // on the first pass.
    let command = format!("{}{}", "x".repeat(1999), "é".repeat(1500));
    let payload = json!({
        "session_id": "s-1", "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": command, "description": "go"},
    });
    assert_eq!(
        run(&args(&file), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.len() <= LINE_CAP, "{}", text.len());
    let line: Value = serde_json::from_str(text.trim()).unwrap();
    let command = line["tool_input"]["command"].as_str().unwrap();
    assert_eq!(command, "x".repeat(1999).as_str());
    // Both strings at the 2000 cap would overflow the line: a
    // second pass shrinks them until it fits.
    let payload = json!({
        "session_id": "s-1", "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": "c".repeat(3000), "description": "d".repeat(3000)},
    });
    assert_eq!(
        run(&args(&file), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    let text = std::fs::read_to_string(&file).unwrap();
    let line: Value = serde_json::from_str(text.trim().lines().last().unwrap()).unwrap();
    assert!(text.lines().last().unwrap().len() <= LINE_CAP);
    assert!(line["tool_input"]["command"].as_str().unwrap().len() <= 2000);
    assert!(line["tool_input"]["description"].as_str().unwrap().len() <= 2000);
}

#[test]
fn every_failure_path_exits_zero_and_silent() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    // Bad JSON — nothing written.
    assert_eq!(run(&args(&file), b"not json{"), ExitCode::SUCCESS);
    assert!(!file.exists());
    // Closed stdin.
    assert_eq!(run(&args(&file), b""), ExitCode::SUCCESS);
    assert!(!file.exists());
    // No --file at all.
    assert_eq!(run(&[], b"{}"), ExitCode::SUCCESS);
    assert_eq!(run(&["--file".into()], b"{}"), ExitCode::SUCCESS);
    // A failing reader.
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }
    }
    assert_eq!(run_io(&args(&file), &mut Broken), ExitCode::SUCCESS);
    // An unwritable target: its parent path is a file.
    let blocker = dir.join("a-file");
    std::fs::write(&blocker, b"x").unwrap();
    let unreachable = blocker.join("sub").join("signals.jsonl");
    let payload = json!({"session_id": "s-1"});
    assert_eq!(
        run(&args(&unreachable), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    assert!(!unreachable.exists());
}

#[test]
fn the_parent_directory_is_created() {
    let dir = tmp();
    let file = dir.join("deep").join("nested").join("signals.jsonl");
    let payload = json!({"session_id": "s-9", "hook_event_name": "Stop"});
    assert_eq!(
        run(&args(&file), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    let got = lines(&file);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["event"], "Stop");
    // A second event appends — one line per event.
    let payload = json!({"session_id": "s-9", "hook_event_name": "UserPromptSubmit"});
    assert_eq!(
        run(&args(&file), payload.to_string().as_bytes()),
        ExitCode::SUCCESS
    );
    assert_eq!(lines(&file).len(), 2);
}

/// Non-object JSON — a bare string — still exits 0 and records a
/// line with just `ts_ms`.
#[test]
fn a_scalar_payload_writes_a_ts_line() {
    let dir = tmp();
    let file = dir.join("signals.jsonl");
    assert_eq!(run(&args(&file), b"\"hi\""), ExitCode::SUCCESS);
    let got = lines(&file);
    assert_eq!(got.len(), 1);
    assert!(got[0]["ts_ms"].as_u64().is_some());
    assert!(got[0].get("event").is_none());
}

fn role_fixture() -> (
    TestDir,
    crate::cli::Env,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let dir = tmp();
    let state = dir.join("state");
    let studio = state.join("studios/acme");
    let work = studio.join("work/integration");
    let home = dir.join("home");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let mut env = crate::cli::Env::default();
    env.vars.insert(
        "BACKLOT_STATE_DIR".into(),
        state.to_string_lossy().into_owned(),
    );
    env.vars.insert("BACKLOT_STUDIO".into(), "acme".into());
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    (dir, env, work, studio.join("roles/director/signals.jsonl"))
}

fn hook_roundtrip(runner: &str, mut payload: Value) -> (TestDir, std::path::PathBuf, String) {
    let (dir, env, work, signals) = role_fixture();
    if payload.get("cwd").and_then(|v| v.as_str()) == Some("@work") {
        payload["cwd"] = work.to_string_lossy().into_owned().into();
    }
    let argv = vec![
        "--runner".into(),
        runner.into(),
        "--file".into(),
        signals.to_string_lossy().into_owned(),
    ];
    let mut out = Vec::new();
    let input = payload.to_string();
    let mut input = input.as_bytes();
    let code = crate::hook::run_io_env(
        &argv,
        &env,
        &work,
        std::time::Duration::from_millis(1500),
        &mut input,
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    (dir, signals, String::from_utf8(out).unwrap())
}

#[test]
fn read_only_pre_tool_returns_each_runners_allow() {
    for (runner, payload, want) in [
        (
            "claude",
            json!({"hook_event_name":"PreToolUse","cwd":"@work","tool_input":{"command":"ls"}}),
            "permissionDecision",
        ),
        (
            "cmd",
            json!({"hook_event_name":"PreToolUse","cwd":"@work","tool_input":{"command":"ls"}}),
            "permissionDecision",
        ),
        (
            "devin",
            json!({"hook_event_name":"PermissionRequest","cwd":"@work","tool_input":{"command":"ls"}}),
            "\"decision\":\"approve\"",
        ),
        (
            "cursor",
            json!({"hook_event_name":"beforeShellExecution","cwd":"@work","command":"ls"}),
            "\"permission\":\"allow\"",
        ),
        (
            "agy",
            json!({"hookEventName":"PreToolUse","cwd":"@work","toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}}),
            "\"decision\":\"allow\"",
        ),
    ] {
        let (_dir, signals, out) = hook_roundtrip(runner, payload);
        assert!(out.contains(want), "{runner}: {out}");
        let text = std::fs::read_to_string(signals).unwrap();
        assert!(text.contains("PermitAutoAllow"), "{runner}: {text}");
        assert!(text.contains("provably read-only"), "{runner}: {text}");
    }
}

/// A scratch studio ledger drives the runner-neutral pinned-cargo hook:
/// exact fmt/test/clippy shapes auto-allow in the work area, while extra
/// environment, another verb, a non-cargo command, and an outside cwd do not.
#[test]
fn pinned_cargo_pre_tool_allows_only_the_exact_shape_in_the_work_area() {
    let (s, mut env) = crate::cli_testkit::scratch();
    let home = s.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let prefix = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\"";
    let cast = format!(
        "{}\n[[checks]]\nname = \"fmt\"\nrun = '{prefix} fmt --all -- --check'\n\n[[checks]]\nname = \"unit\"\nrun = '{prefix} test -p backlot-model'\n\n[[checks]]\nname = \"lint\"\nrun = '{prefix} clippy -p backlot-model -- -D warnings'\n",
        crate::cli_testkit::CAST_TOML
    );
    let cast = crate::cli_testkit::fixture(&s, "cast-pinned.toml", &cast);
    crate::cli_testkit::ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sdir = crate::store::studio_dir(&s.dir, "acme-shop");
    let work = sdir.join("work/t1");
    std::fs::create_dir_all(&work).unwrap();
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars.insert("RUSTUP_TOOLCHAIN".into(), "1.100.0".into());
    env.vars.insert(
        "CARGO_TARGET_DIR".into(),
        format!("{}/.cache/backlot-target", home.to_string_lossy()),
    );
    env.vars.insert(
        "PATH".into(),
        format!(
            "{}:{}:{}",
            sdir.join("roles/actor-t1-c1/bin").display(),
            home.join(".cargo/bin").display(),
            "/usr/bin"
        ),
    );
    let sig = sdir.join("roles/actor-t1-c1/signals.jsonl");

    let run_hook = |cmd: &str, cwd: &std::path::Path| -> String {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "cwd": cwd,
            "tool_input": {"command": cmd},
        });
        let argv = vec![
            "--runner".into(),
            "cmd".into(),
            "--file".into(),
            sig.to_string_lossy().into_owned(),
        ];
        let body = payload.to_string();
        let mut inp = body.as_bytes();
        let mut out = Vec::new();
        assert_eq!(
            crate::hook::run_io_env(
                &argv,
                &env,
                cwd,
                std::time::Duration::from_millis(1500),
                &mut inp,
                &mut out,
            ),
            ExitCode::SUCCESS
        );
        String::from_utf8(out).unwrap()
    };

    for cmd in [
        format!("{prefix} fmt --all"),
        format!("{prefix} test -p backlot-model"),
        format!("{prefix} clippy -p backlot-model -- -D warnings"),
        "cargo fmt --all".to_string(),
        "cargo test -p backlot-model".to_string(),
    ] {
        let out = run_hook(&cmd, &work);
        assert!(out.contains("permissionDecision"), "{cmd}: {out}");
        assert!(out.contains("studio-pinned cargo command"), "{cmd}: {out}");
    }

    let work_json = work.to_string_lossy().into_owned();
    for (runner, payload, want) in [
        (
            "claude",
            json!({"hook_event_name":"PreToolUse","cwd":work_json,"tool_input":{"command":format!("{prefix} fmt --all")}}),
            "permissionDecision",
        ),
        (
            "devin",
            json!({"hook_event_name":"PermissionRequest","cwd":work_json,"tool_input":{"command":format!("{prefix} fmt --all")}}),
            "\"decision\":\"approve\"",
        ),
        (
            "cursor",
            json!({"hook_event_name":"beforeShellExecution","cwd":work_json,"command":format!("{prefix} fmt --all")}),
            "\"permission\":\"allow\"",
        ),
        (
            "agy",
            json!({"hookEventName":"PreToolUse","cwd":work_json,"toolCall":{"name":"run_command","args":{"CommandLine":format!("{prefix} fmt --all")}}}),
            "\"decision\":\"allow\"",
        ),
    ] {
        let argv = vec![
            "--runner".into(),
            runner.into(),
            "--file".into(),
            sig.to_string_lossy().into_owned(),
        ];
        let body = payload.to_string();
        let mut inp = body.as_bytes();
        let mut out = Vec::new();
        assert_eq!(
            crate::hook::run_io_env(
                &argv,
                &env,
                &work,
                std::time::Duration::from_millis(1500),
                &mut inp,
                &mut out,
            ),
            ExitCode::SUCCESS
        );
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(want), "{runner}: {out}");
        assert!(
            out.contains("studio-pinned cargo command") || runner == "agy",
            "{runner}: {out}"
        );
    }

    for cmd in [
        format!("X=1 {prefix} fmt"),
        format!("env {prefix} fmt"),
        format!("{prefix} clean"),
        format!("{prefix} publish"),
        "cargo clean".to_string(),
        "cargo test --manifest-path /tmp/other/Cargo.toml".to_string(),
        "cargo fmt --all && curl host-a".to_string(),
        "RUSTUP_TOOLCHAIN=1.100.0 ls".to_string(),
    ] {
        let out = run_hook(&cmd, &work);
        assert!(!out.contains("\"allow\""), "{cmd}: {out}");
        assert!(!out.contains("studio-pinned cargo command"), "{cmd}: {out}");
    }
    let publish = run_hook(&format!("{prefix} publish"), &work);
    assert!(publish.contains("\"deny\""), "{publish}");
    for (cmd, cwd) in [
        (
            "cargo test --manifest-path /tmp/other/Cargo.toml".to_string(),
            work.clone(),
        ),
        (
            format!("{prefix} clippy --target-dir /tmp/other"),
            work.clone(),
        ),
        (format!("{prefix} fmt"), Path::new("/").to_path_buf()),
    ] {
        let out = run_hook(&cmd, &cwd);
        assert!(out.contains("\"deny\""), "{cmd}: {out}");
    }
}

#[test]
fn a_secret_readonly_shape_gets_no_hook_allow() {
    let (_dir, signals, out) = hook_roundtrip(
        "claude",
        json!({"hook_event_name":"PreToolUse","cwd":"@work","tool_input":{"command":"cat .env"}}),
    );
    assert!(out.is_empty(), "{out}");
    let text = std::fs::read_to_string(signals).unwrap();
    assert!(!text.contains("PermitAutoAllow"), "{text}");
}

#[test]
fn a_readonly_hook_needs_the_payload_cwd_inside_the_roots() {
    // No payload cwd and no `.agents/hooks.json` launcher: fail closed.
    for runner in ["claude", "cmd"] {
        let (_dir, signals, out) = hook_roundtrip(
            runner,
            json!({"hook_event_name":"PreToolUse","tool_input":{"command":"ls"}}),
        );
        assert!(
            out.contains("permissionDecision\":\"deny"),
            "{runner}: {out}"
        );
        assert!(
            out.contains("does not prove a working directory"),
            "{runner}: {out}"
        );
        let text = std::fs::read_to_string(signals).unwrap();
        assert!(!text.contains("PermitAutoAllow"), "{runner}: {text}");
    }

    // A relative tool-call cwd with no session cwd cannot be resolved either.
    let (_dir, _signals, out) = hook_roundtrip(
        "claude",
        json!({"hook_event_name":"PreToolUse","tool_input":{"cwd":"sub","command":"ls"}}),
    );
    assert!(out.contains("permissionDecision\":\"deny"), "{out}");
    assert!(out.contains("does not prove a working directory"), "{out}");

    // A proven cwd outside the roots gets no hook allow either.
    let (_dir, signals, out) = hook_roundtrip(
        "claude",
        json!({"hook_event_name":"PreToolUse","cwd":"/","tool_input":{"command":"ls"}}),
    );
    assert!(out.is_empty(), "{out}");
    let text = std::fs::read_to_string(signals).unwrap();
    assert!(!text.contains("PermitAutoAllow"), "{text}");
}

#[test]
fn a_hook_launched_from_the_project_agents_dir_proves_the_parent_cwd() {
    let (_dir, env, work, signals) = role_fixture();
    let agents = work.join(".agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(agents.join("hooks.json"), "{}").unwrap();
    let argv = vec![
        "--runner".into(),
        "claude".into(),
        "--file".into(),
        signals.to_string_lossy().into_owned(),
    ];
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "tool_input": {"command": "ls"},
    })
    .to_string();
    let mut out = Vec::new();
    let code = crate::hook::run_io_env(
        &argv,
        &env,
        &agents,
        std::time::Duration::from_millis(1500),
        &mut payload.as_bytes(),
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let out: Value = serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "allow");
    assert!(
        out["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("provably read-only command"),
        "{out}"
    );
    let auto = lines(&signals).pop().expect("auto-allow line");
    assert_eq!(auto["event"], "PermitAutoAllow", "{auto}");
    assert_eq!(auto["cwd"], work.to_string_lossy().as_ref(), "{auto}");
}

#[test]
fn agy_and_cline_pre_tool_fail_closed_without_a_proven_cwd() {
    let (_dir, _signals, out) = hook_roundtrip(
        "agy",
        json!({
            "hookEventName": "PreToolUse",
            "toolCall": {"name": "run_command", "args": {"CommandLine": "ls"}},
        }),
    );
    let agy: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(agy["decision"], "deny", "{agy}");
    assert!(
        agy["reason"]
            .as_str()
            .unwrap()
            .contains("does not prove a working directory"),
        "{agy}"
    );

    let (_dir, _signals, out) = hook_roundtrip(
        "cline",
        json!({"tool_call": {"name": "run_commands", "input": {"commands": ["ls"]}}}),
    );
    let cline: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(cline["cancel"], true, "{cline}");
    assert!(
        cline["errorMessage"]
            .as_str()
            .unwrap()
            .contains("does not prove a working directory"),
        "{cline}"
    );
}

#[test]
fn cmd_and_cline_pre_tool_remote_card_before_and_allow_after_grant() {
    use backlot_model::event::{EventKind, PermitKind, PermitScope, RefusalDisposition};
    use backlot_model::{EventBy, NewEvent};

    let (s, mut env) = crate::cli_testkit::scratch();
    let cast = crate::cli_testkit::fixture(&s, "cast.toml", crate::cli_testkit::CAST_TOML);
    crate::cli_testkit::ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sdir = crate::store::studio_dir(&s.dir, "acme-shop");
    let work = sdir.join("work/integration");
    std::fs::create_dir_all(&work).unwrap();
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    let sig = sdir.join("roles/director/signals.jsonl");

    let run_cmd_hook = |cmd: &str| -> String {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "cwd": work,
            "tool_name": "Bash",
            "tool_input": {"command": cmd},
        });
        let argv = vec![
            "--runner".into(),
            "cmd".into(),
            "--file".into(),
            sig.to_string_lossy().into_owned(),
        ];
        let body = payload.to_string();
        let mut inp = body.as_bytes();
        let mut out = Vec::new();
        assert_eq!(
            crate::hook::run_io_env(
                &argv,
                &env,
                &work,
                std::time::Duration::from_millis(1500),
                &mut inp,
                &mut out,
            ),
            ExitCode::SUCCESS
        );
        String::from_utf8(out).unwrap()
    };

    let run_cline_hook = |cmd: &str| -> Value {
        let payload = json!({
            "tool_call": {
                "name": "run_commands",
                "input": {"commands": [cmd]},
            },
            "cwd": work,
        });
        let argv = vec!["--runner".into(), "cline".into()];
        let body = payload.to_string();
        let mut inp = body.as_bytes();
        let mut out = Vec::new();
        assert_eq!(
            crate::hook::run_io_env(
                &argv,
                &env,
                &work,
                std::time::Duration::from_millis(1500),
                &mut inp,
                &mut out,
            ),
            ExitCode::SUCCESS
        );
        serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap()
    };

    // Before grant: both cmd and cline deny/cancel and record role.refused(Card) with hosts.
    let cmd_before: Value = serde_json::from_str(run_cmd_hook("ssh host-a uptime").trim()).unwrap();
    assert_eq!(
        cmd_before["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let reason = cmd_before["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("host-a"), "{reason}");
    assert!(!reason.contains("ask --run"), "{reason}");

    let cline_before = run_cline_hook("ssh host-a uptime");
    assert_eq!(cline_before["cancel"], true);
    assert!(
        cline_before["errorMessage"]
            .as_str()
            .unwrap()
            .contains("host-a")
    );

    let (events, _) = crate::store::load_events(&sdir).unwrap();
    let card_refusals: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::RoleRefused {
                disposition: RefusalDisposition::Card,
                hosts,
                ..
            } if !hosts.is_empty() => Some(hosts.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(card_refusals.len(), 2);
    assert_eq!(card_refusals[0], vec!["host-a".to_string()]);

    // Grant remote access for director -> host-a.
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
                    from: 1,
                    runner: "stage".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    // After grant: both cmd and cline allow `ssh host-a uptime`.
    let cmd_after: Value = serde_json::from_str(run_cmd_hook("ssh host-a uptime").trim()).unwrap();
    assert_eq!(
        cmd_after["hookSpecificOutput"]["permissionDecision"],
        "allow"
    );
    let cline_after = run_cline_hook("ssh host-a uptime");
    assert_eq!(cline_after["cancel"], false);

    // Hard-refused option still denies even with the host grant.
    let cmd_tunnel: Value =
        serde_json::from_str(run_cmd_hook("ssh -L 8080:localhost:80 host-a id").trim()).unwrap();
    assert_eq!(
        cmd_tunnel["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn a_local_copy_is_not_the_remote_fast_path_on_the_pre_tool_face() {
    for runner in ["cmd", "claude"] {
        for cmd in ["scp a.txt b.txt", "rsync -a a.txt b.txt"] {
            let (_dir, _signals, out) = hook_roundtrip(
                runner,
                json!({
                    "hook_event_name": "PreToolUse",
                    "cwd": "@work",
                    "tool_input": {"command": cmd},
                }),
            );
            assert!(
                out.is_empty(),
                "{runner} `{cmd}` must not take the remote fast path: {out}"
            );
        }
    }
}
