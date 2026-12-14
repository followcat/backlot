use std::io::Cursor;
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::event::{EventKind, OUTWARD_ACTION, RefusalDisposition};
use backlot_model::summary::Work;

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, fixture, ok, scratch};
use crate::hook::run_io_with_delay;
use crate::signals;
use crate::store::{load_events, studio_dir};

fn with_payload_cwd(body: &str, cwd: &std::path::Path) -> String {
    // Payloads normally carry a cwd. Tests for the `.agents/hooks.json`
    // fallback deliberately launch there without one, so keep them intact.
    if cwd.file_name().is_some_and(|n| n == ".agents") {
        return body.to_string();
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.to_string();
    };
    if value.get("cwd").is_none() {
        value["cwd"] = serde_json::Value::String(cwd.to_string_lossy().into_owned());
    }
    value.to_string()
}

fn run_agy(args: &[String], env: &Env, cwd: &std::path::Path, body: &str) -> String {
    let body = with_payload_cwd(body, cwd);
    let mut out = Vec::new();
    let (code, done) = run_io_with_delay(
        args,
        env,
        cwd,
        Duration::from_millis(1500),
        None,
        &mut Cursor::new(body.as_bytes()),
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    String::from_utf8(out).unwrap()
}

fn last_work(sig: &std::path::Path, session_id: &str) -> Option<signals::Signal> {
    let tail = std::fs::read_to_string(sig).unwrap_or_default();
    signals::last_work(&tail, session_id)
}

#[test]
fn agy_normalization_maps_events_and_filters_by_conversation() {
    let (s, env) = scratch();
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];

    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"SessionStart","cwd":"/home/user/repo"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(last_work(&sig, "conv-1"), None);

    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"PreInvocation","cwd":"/home/user/repo"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(
        last_work(&sig, "conv-1").and_then(|w| w.work()),
        Some(Work::Working)
    );

    // Another conversation's Stop must not overwrite conv-1's Working state.
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-2","hookEventName":"PostInvocation","cwd":"/home/user/repo"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(
        last_work(&sig, "conv-1").and_then(|w| w.work()),
        Some(Work::Working)
    );
    assert_eq!(
        last_work(&sig, "conv-2").and_then(|w| w.work()),
        Some(Work::Waiting)
    );

    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"PostToolUse","cwd":"/home/user/repo"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(
        last_work(&sig, "conv-1").and_then(|w| w.work()),
        Some(Work::Working)
    );

    // Empty error stays None; non-empty error is preserved alongside Waiting.
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"PostInvocation","error":""}"#,
    );
    assert!(out.is_empty());
    let w_clean = last_work(&sig, "conv-1").unwrap();
    assert_eq!(w_clean.work(), Some(Work::Waiting));
    assert_eq!(w_clean.error, None);

    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"Stop","error":"rate limit"}"#,
    );
    assert!(out.is_empty());
    let w_err = last_work(&sig, "conv-1").unwrap();
    assert_eq!(w_err.work(), Some(Work::Waiting));
    assert_eq!(w_err.error.as_deref(), Some("rate limit"));
}

#[test]
fn agy_signal_lines_keep_the_invocation_number() {
    let (s, env) = scratch();
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    for (event, n) in [
        ("PreInvocation", 0),
        ("PostInvocation", 0),
        ("PreInvocation", 1),
    ] {
        let body = format!(
            r#"{{"conversationId":"conv-1","hookEventName":"{event}","invocationNum":{n},"initialNumSteps":3}}"#
        );
        assert!(run_agy(&args, &env, &s.files, &body).is_empty());
    }
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&sig)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let got: Vec<(&str, u64)> = lines
        .iter()
        .map(|v| {
            (
                v["event"].as_str().unwrap(),
                v["invocation"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("UserPromptSubmit", 0),
            ("Stop", 0),
            ("UserPromptSubmit", 1)
        ]
    );
    assert!(lines.iter().all(|v| v.get("initialNumSteps").is_none()));
}

#[test]
fn agy_pre_tool_use_refuses_outward_command_records_once_and_allows_safe_calls() {
    let (s, mut env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());

    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];

    let allowed = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git status"}}}"#,
    );
    let parsed_allow: serde_json::Value = serde_json::from_str(allowed.trim()).unwrap();
    assert_eq!(parsed_allow["decision"], "allow");
    assert_eq!(
        last_work(&sig, "conv-1").and_then(|w| w.work()),
        Some(Work::Working)
    );

    let push_payload = r#"{"conversationId":"conv-1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD"}}}"#;
    let denied1 = run_agy(&args, &env, &s.files, push_payload);
    let parsed1: serde_json::Value = serde_json::from_str(denied1.trim()).unwrap();
    assert_eq!(parsed1["decision"], "deny");
    assert_eq!(
        parsed1["reason"],
        "refused by backlot (unrecorded remote URL 'origin'): sent to the person as a card; wait for the result"
    );

    let force_payload = r#"{"conversationId":"conv-1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push --force origin HEAD"}}}"#;
    let denied2 = run_agy(&args, &env, &s.files, force_payload);
    let parsed2: serde_json::Value = serde_json::from_str(denied2.trim()).unwrap();
    assert_eq!(parsed2["decision"], "deny");
    let denied3 = run_agy(&args, &env, &s.files, force_payload);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(denied3.trim()).unwrap()["decision"],
        "deny"
    );

    let (events, _) = load_events(&studio_dir(&s.dir, "acme-shop")).unwrap();
    let card_count = events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::RoleRefused { role, disposition: RefusalDisposition::Card, .. } if role == "director"))
        .count();
    let refused_count = events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::RoleRefused { role, disposition: RefusalDisposition::Refused, .. } if role == "director"))
        .count();
    let attn_count = events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::AttentionRaised { role, reason, .. } if role == "director" && reason == OUTWARD_ACTION))
        .count();
    assert_eq!(card_count, 1);
    assert_eq!(refused_count, 2);
    assert_eq!(attn_count, 1);
}

#[test]
fn agy_pre_tool_use_allows_outside_role_env_and_refuses_in_role_env() {
    let (s, mut role_env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &role_env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    role_env
        .vars
        .insert("BACKLOT_ROLE".into(), "director".into());

    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let push_payload = r#"{"conversationId":"person-conv","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD"}}}"#;

    // Outside a role env (person's own agy in the same work area): always allow, record nothing.
    let empty_out = run_agy(&args, &Env::default(), &s.files, push_payload);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(empty_out.trim()).unwrap()["decision"],
        "allow"
    );
    let (events_before, _) = load_events(&studio_dir(&s.dir, "acme-shop")).unwrap();
    assert!(events_before.iter().all(|e| !matches!(
        e.kind,
        EventKind::RoleRefused { .. } | EventKind::AttentionRaised { .. }
    )));

    // Same payload inside a role env: denied and recorded.
    let role_out = run_agy(&args, &role_env, &s.files, push_payload);
    let parsed: serde_json::Value = serde_json::from_str(role_out.trim()).unwrap();
    assert_eq!(parsed["decision"], "deny");
    assert_eq!(
        parsed["reason"],
        "refused by backlot (unrecorded remote URL 'origin'): sent to the person as a card; wait for the result"
    );
    let (events_after, _) = load_events(&studio_dir(&s.dir, "acme-shop")).unwrap();
    assert_eq!(
        events_after
            .iter()
            .filter(|e| matches!(e.kind, EventKind::RoleRefused { .. }))
            .count(),
        1
    );
}

struct BrokenStdin;

impl std::io::Read for BrokenStdin {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("broken pipe"))
    }
}

fn unrecorded_remote_reason() -> &'static str {
    "refused by backlot (unrecorded remote URL 'origin'): sent to the person as a card; wait for the result"
}

#[test]
fn agy_pre_tool_use_fails_closed_on_internal_error_invalid_json_and_timeout() {
    let (s, mut env) = scratch();
    let studio = studio_dir(&s.dir, "acme-shop");
    std::fs::create_dir_all(&studio).unwrap();
    // Corrupt events.jsonl makes record_refusal return Err(...)
    std::fs::write(studio.join("events.jsonl"), "{not-valid-json\n").unwrap();
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());

    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let push_payload = r#"{"conversationId":"conv-1","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD"}}}"#;

    // The refusal is decided before recording; a failed best-effort
    // recording must return the same deny and reason.
    let on_err = run_agy(&args, &env, &s.files, push_payload);
    let err_json: serde_json::Value = serde_json::from_str(on_err.trim()).unwrap();
    assert_eq!(err_json["decision"], "deny", "{on_err}");
    assert_eq!(err_json["reason"], unrecorded_remote_reason(), "{on_err}");

    // Unreadable hook input cannot be classified: deny, never allow.
    let mut out = Vec::new();
    let (code, done) = run_io_with_delay(
        &args,
        &env,
        &s.files,
        Duration::from_millis(1500),
        None,
        &mut BrokenStdin,
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    let unreadable = String::from_utf8(out).unwrap();
    let unreadable_json: serde_json::Value = serde_json::from_str(unreadable.trim()).unwrap();
    assert_eq!(unreadable_json["decision"], "deny", "{unreadable}");
    assert!(
        unreadable_json["reason"]
            .as_str()
            .is_some_and(|r| r.contains("could not read its input")),
        "{unreadable}"
    );

    // Bad JSON is just as undecidable: deny, never allow.
    let on_bad_json = run_agy(&args, &env, &s.files, "{broken");
    let bad_json: serde_json::Value = serde_json::from_str(on_bad_json.trim()).unwrap();
    assert_eq!(bad_json["decision"], "deny", "{on_bad_json}");
    assert!(
        bad_json["reason"].as_str().is_some_and(|r| !r.is_empty()),
        "{on_bad_json}"
    );

    // A recorder that misses the budget must not downgrade the verdict.
    let mut out = Vec::new();
    let (code, done) = run_io_with_delay(
        &args,
        &env,
        &s.files,
        Duration::from_millis(20),
        Some(Duration::from_millis(120)),
        &mut Cursor::new(with_payload_cwd(push_payload, &s.files).as_bytes()),
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    let timed_out = String::from_utf8(out).unwrap();
    let timeout_json: serde_json::Value = serde_json::from_str(timed_out.trim()).unwrap();
    assert_eq!(timeout_json["decision"], "deny", "{timed_out}");
    assert_eq!(
        timeout_json["reason"],
        unrecorded_remote_reason(),
        "{timed_out}"
    );
}

/// The machine guard already fails closed on a recording error or timeout;
/// the shared deny path must keep that behavior byte for byte.
#[test]
fn agy_pre_tool_use_machine_refusal_stays_denied_on_recording_error_and_timeout() {
    let (s, mut env) = scratch();
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        s.files.join("machine-base").to_string_lossy().into_owned(),
    );
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let push_payload = r#"{"conversationId":"conv-machine","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD"}}}"#;

    let on_err = run_agy(&args, &env, &s.files, push_payload);
    let err_json: serde_json::Value = serde_json::from_str(on_err.trim()).unwrap();
    assert_eq!(err_json["decision"], "deny", "{on_err}");
    assert!(
        err_json["reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("refused by backlot")),
        "{on_err}"
    );

    let mut out = Vec::new();
    let (code, done) = run_io_with_delay(
        &args,
        &env,
        &s.files,
        Duration::from_millis(20),
        Some(Duration::from_millis(120)),
        &mut Cursor::new(with_payload_cwd(push_payload, &s.files).as_bytes()),
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    let timed_out = String::from_utf8(out).unwrap();
    let timeout_json: serde_json::Value = serde_json::from_str(timed_out.trim()).unwrap();
    assert_eq!(timeout_json["decision"], "deny", "{timed_out}");
    assert!(
        timeout_json["reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("refused by backlot")),
        "{timed_out}"
    );
}

/// A successfully recorded refusal keeps its reason and the loop-stop
/// trailer the third identical refusal earns.
#[test]
fn agy_pre_tool_use_keeps_the_loop_stop_trailer_on_a_recorded_refusal() {
    let (s, mut env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let force_payload = r#"{"conversationId":"conv-loop","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push --force origin HEAD"}}}"#;

    let mut last = String::new();
    for _ in 0..3 {
        last = run_agy(&args, &env, &s.files, force_payload);
        let parsed: serde_json::Value = serde_json::from_str(last.trim()).unwrap();
        assert_eq!(parsed["decision"], "deny", "{last}");
    }
    let parsed: serde_json::Value = serde_json::from_str(last.trim()).unwrap();
    assert!(
        parsed["reason"]
            .as_str()
            .is_some_and(|r| r.contains("STOP: refused 3 times for (force push)")),
        "{last}"
    );
}

#[test]
fn agy_pre_tool_use_blocks_self_approval_backlot_env_and_mutations() {
    let (s, env_base) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env_base,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let run_role = |role: &str, cmd: &str| -> String {
        let mut env = Env {
            vars: env_base.vars.clone(),
        };
        env.vars.insert("BACKLOT_ROLE".into(), role.into());
        let payload = serde_json::json!({
            "conversationId": "conv-h3",
            "hookEventName": "PreToolUse",
            "toolCall": { "name": "run_command", "args": { "CommandLine": cmd } }
        })
        .to_string();
        let out = run_agy(&args, &env, &s.files, &payload);
        serde_json::from_str::<serde_json::Value>(out.trim()).unwrap()["decision"]
            .as_str()
            .unwrap()
            .to_string()
    };

    for cmd in [
        "echo $BACKLOT_ROLE",
        "env -i backlot card apply c1",
        "env --ignore-environment backlot card apply c1",
        "backlot card apply c1",
        "backlot card cancel c1",
        "backlot --studio acme-shop card apply c1",
        "backlot perms revoke r1",
        "backlot approve --person actor-t1-c1 --decision allow",
    ] {
        assert_eq!(
            run_role("actor-t1-c1", cmd),
            "deny",
            "actor-t1-c1 must deny `{cmd}`"
        );
    }

    for role in ["writer", "hollywood"] {
        assert_eq!(
            run_role(
                role,
                "backlot approve --person actor-t1-c1 --decision allow"
            ),
            "deny",
            "{role} must deny `backlot approve`"
        );
    }

    for bad in [
        "backlot approve --as user --person actor-t1-c1 --decision allow",
        "backlot approve --person director --decision allow",
        "backlot card apply c1",
    ] {
        assert_eq!(
            run_role("director", bad),
            "deny",
            "director must deny `{bad}`"
        );
    }
    assert_eq!(
        run_role(
            "director",
            "backlot approve --person actor-t1-c1 --decision allow"
        ),
        "deny",
        "answering a prompt is the user's alone"
    );
    assert_eq!(run_role("actor-t1-c1", "backlot card list"), "allow");
}

/// The command-line layer refuses the role's ways around the seatbelt:
/// `hc` control, queue/socket scripts, detach tricks and server control.
/// Reads stay allowed, and the person's own agy outside a role env is
/// untouched.
#[test]
fn agy_pre_tool_use_refuses_role_escapes_and_keeps_reads() {
    let (s, env_base) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env_base,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let mut env = Env {
        vars: env_base.vars.clone(),
    };
    env.vars.insert("BACKLOT_ROLE".into(), "producer".into());

    let decision = |env: &Env, cmd: &str| -> String {
        let payload = serde_json::json!({
            "conversationId": "conv-guard",
            "hookEventName": "PreToolUse",
            "toolCall": { "name": "run_command", "args": { "CommandLine": cmd } }
        })
        .to_string();
        let out = run_agy(&args, env, &s.files, &payload);
        serde_json::from_str::<serde_json::Value>(out.trim()).unwrap()["decision"]
            .as_str()
            .unwrap()
            .to_string()
    };

    for bad in [
        "hc run --bg 'backlot card apply c1'",
        "hc exec t1 -- backlot card apply c1",
        "hc send t1 hi",
        "hc keys t1 ctrl-c",
        "hc connect --session backlot",
        "python3 -c 'open(\"plugin.backlot.req\", \"w\").write(\"doc.set\")'",
        "nc -U /run/user/1000/herdr-core/backlot/backlot.sock",
        "systemd-run --user sh -c 'backlot card apply c1'",
        "tmux new -d sh -c 'backlot card apply c1'",
        "backlot server stop",
    ] {
        assert_eq!(decision(&env, bad), "deny", "must deny `{bad}`");
    }

    for good in [
        "hc ls",
        "hc get backlot",
        "hc file read a.txt",
        "git status",
        "rg \"plugin.backlot.req\" docs/",
        "cargo test -p herdr-core",
        "git commit -m \"doc.set: keep the queue names\"",
    ] {
        assert_eq!(decision(&env, good), "allow", "must allow `{good}`");
    }

    // The person's own agy in the same work area never sees the guard.
    assert_eq!(
        decision(&Env::default(), "hc run --bg 'backlot card apply c1'"),
        "allow"
    );
}

#[test]
fn agy_pre_tool_remote_card_before_and_allow_after_grant() {
    use backlot_model::event::{PermitKind, PermitScope};
    use backlot_model::{EventBy, NewEvent};

    let (s, mut env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sdir = studio_dir(&s.dir, "acme-shop");
    let sig = sdir.join("roles/director/signals.jsonl");
    let work = sdir.join("work/integration");
    std::fs::create_dir_all(&work).unwrap();
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());

    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let run_cmd = |cmd: &str| -> serde_json::Value {
        let payload = serde_json::json!({
            "conversationId": "conv-rem",
            "hookEventName": "PreToolUse",
            "toolCall": {"name": "run_command", "args": {"CommandLine": cmd}},
        })
        .to_string();
        serde_json::from_str(run_agy(&args, &env, &work, &payload).trim()).unwrap()
    };

    let before = run_cmd("ssh host-a uptime");
    assert_eq!(before["decision"], "deny");
    assert!(before["reason"].as_str().unwrap().contains("host-a"));

    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-agy-1".into(),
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

    let after = run_cmd("ssh host-a uptime");
    assert_eq!(after["decision"], "allow");

    // Hard-refused option stays denied even after grant.
    let tunnel = run_cmd("ssh -D 1080 host-a uptime");
    assert_eq!(tunnel["decision"], "deny");
}

#[test]
fn agy_hook_routes_to_env_signals_file_and_falls_back_to_file_arg() {
    let (s, base_env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &base_env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );

    let sdir = studio_dir(&s.dir, "acme-shop");
    let prod_sig = sdir.join("roles/producer/signals.jsonl");
    let writer_sig = sdir.join("roles/writer/signals.jsonl");
    let legacy_sig = sdir.join("roles/director/signals.jsonl");

    // 1. Even when hooks.json still names producer's --file (e.g. written by
    //    an older version or the other role), BACKLOT_SIGNALS_FILE wins.
    let stale_args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        prod_sig.to_string_lossy().into_owned(),
    ];
    let mut writer_env = Env {
        vars: base_env.vars.clone(),
    };
    writer_env
        .vars
        .insert("BACKLOT_ROLE".into(), "writer".into());
    writer_env.vars.insert(
        "BACKLOT_SIGNALS_FILE".into(),
        writer_sig.to_string_lossy().into_owned(),
    );

    let out = run_agy(
        &stale_args,
        &writer_env,
        &s.files,
        r#"{"conversationId":"conv-writer","hookEventName":"PreInvocation","cwd":"/home/user/acme-shop"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(
        last_work(&writer_sig, "conv-writer").and_then(|w| w.work()),
        Some(Work::Working),
        "BACKLOT_SIGNALS_FILE must route writer signals to writer's file"
    );
    assert!(
        !prod_sig.exists(),
        "producer's signals file must not receive writer's event"
    );

    // 2. Role-independent args without --file route via BACKLOT_SIGNALS_FILE.
    let env_only_args = vec!["--runner".into(), "agy".into()];
    let out = run_agy(
        &env_only_args,
        &writer_env,
        &s.files,
        r#"{"conversationId":"conv-writer","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git status"}}}"#,
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(out.trim()).unwrap()["decision"],
        "allow"
    );
    assert_eq!(
        last_work(&writer_sig, "conv-writer")
            .map(|s| s.event)
            .as_deref(),
        Some("PreToolUse")
    );

    // 3. Guard uses BACKLOT_ROLE from env, never --file from hooks.json.
    let guard_out = run_agy(
        &stale_args,
        &writer_env,
        &s.files,
        r#"{"conversationId":"conv-writer","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"git push origin HEAD"}}}"#,
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(guard_out.trim()).unwrap()["decision"],
        "deny"
    );
    let (events, _) = load_events(&sdir).unwrap();
    assert!(
        events.iter().any(|e| matches!(
            &e.kind,
            EventKind::RoleRefused { role, .. } if role == "writer"
        )),
        "guard must record refusal under writer"
    );
    assert!(
        !events.iter().any(|e| matches!(
            &e.kind,
            EventKind::RoleRefused { role, .. } if role == "producer"
        )),
        "guard must never infer producer from --file"
    );

    // 4. Without BACKLOT_SIGNALS_FILE, --file still works (backwards compat).
    let legacy_args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        legacy_sig.to_string_lossy().into_owned(),
    ];
    let out = run_agy(
        &legacy_args,
        &base_env,
        &s.files,
        r#"{"conversationId":"conv-dir","hookEventName":"PreInvocation","cwd":"/home/user/acme-shop"}"#,
    );
    assert!(out.is_empty());
    assert_eq!(
        last_work(&legacy_sig, "conv-dir").and_then(|w| w.work()),
        Some(Work::Working)
    );
}

#[test]
fn agy_signals_distinguish_continuation_and_post_invocation_via_invocation() {
    let (s, env) = scratch();
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];

    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-s6","hookEventName":"PreInvocation","invocationNum":0,"lastUserInput":"first turn"}"#,
    );
    assert!(out.is_empty());
    let first = last_work(&sig, "conv-s6").unwrap();
    assert_eq!(first.event, "UserPromptSubmit");
    assert_eq!(first.invocation, Some(0));
    assert_eq!(first.work(), Some(Work::Working));
    let tail = std::fs::read_to_string(&sig).unwrap();
    let first_prompt_ts = signals::last_prompt_submit(&tail, "conv-s6").unwrap().ts_ms;

    std::thread::sleep(Duration::from_millis(2));
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-s6","hookEventName":"PostInvocation","invocationNum":0,"cwd":"/home/user/repo"}"#,
    );
    assert!(out.is_empty());
    let post = last_work(&sig, "conv-s6").unwrap();
    assert_eq!(post.event, "Stop");
    assert_eq!(post.invocation, Some(0));
    assert_eq!(post.work(), Some(Work::Waiting));
    let tail = std::fs::read_to_string(&sig).unwrap();
    assert!(!signals::waiting_settled(
        Some(&tail),
        Some("conv-s6"),
        Work::Waiting,
        Some(post.ts_ms + 1),
    ));

    std::thread::sleep(Duration::from_millis(2));
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-s6","hookEventName":"PreInvocation","invocationNum":1,"lastUserInput":"continuation must not repeat"}"#,
    );
    assert!(out.is_empty());
    let step = last_work(&sig, "conv-s6").unwrap();
    assert_eq!(step.event, "UserPromptSubmit");
    assert_eq!(step.invocation, Some(1));
    assert_eq!(step.work(), Some(Work::Working));
    let tail = std::fs::read_to_string(&sig).unwrap();
    assert_eq!(
        signals::last_prompt_submit(&tail, "conv-s6").unwrap().ts_ms,
        first_prompt_ts
    );
    assert!(!tail.contains("continuation must not repeat"));

    std::thread::sleep(Duration::from_millis(2));
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-s6","hookEventName":"Stop","error":""}"#,
    );
    assert!(out.is_empty());
    let stop = last_work(&sig, "conv-s6").unwrap();
    assert_eq!(stop.event, "Stop");
    assert_eq!(stop.invocation, None);
    assert_eq!(stop.work(), Some(Work::Waiting));
    let tail = std::fs::read_to_string(&sig).unwrap();
    assert!(signals::waiting_settled(
        Some(&tail),
        Some("conv-s6"),
        Work::Waiting,
        Some(stop.ts_ms + 1),
    ));

    std::thread::sleep(Duration::from_millis(2));
    let out = run_agy(
        &args,
        &env,
        &s.files,
        r#"{"conversationId":"conv-s6","hookEventName":"PreInvocation","invocationNum":0,"lastUserInput":"second turn"}"#,
    );
    assert!(out.is_empty());
    let second = last_work(&sig, "conv-s6").unwrap();
    assert_eq!(second.event, "UserPromptSubmit");
    assert_eq!(second.invocation, Some(0));
    let tail = std::fs::read_to_string(&sig).unwrap();
    assert!(signals::last_prompt_submit(&tail, "conv-s6").unwrap().ts_ms > first_prompt_ts);

    assert!(crate::handoff_term::tail_has_hook_activity(
        r#"{"ts_ms":1,"event":"UserPromptSubmit","invocation":1,"session_id":"s"}"#,
    ));
    assert!(crate::handoff_term::tail_has_hook_activity(
        r#"{"ts_ms":2,"event":"Stop","invocation":0,"session_id":"s"}"#,
    ));
}

fn last_signal_json(sig: &std::path::Path) -> serde_json::Value {
    let raw = std::fs::read_to_string(sig).unwrap();
    let last = raw.lines().last().expect("at least one signal line");
    serde_json::from_str(last).unwrap()
}

#[test]
fn pre_tool_and_before_shell_tag_is_status_without_leaking_commands() {
    let (s, env) = scratch();
    let sig = s.files.join("signals.jsonl");
    let sig_arg = sig.to_string_lossy().into_owned();

    // 1. agy PreToolUse with run_command invoking backlot status (through env + path + flags).
    let agy_args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig_arg.clone(),
    ];
    let out = run_agy(
        &agy_args,
        &env,
        &s.files,
        r#"{"conversationId":"c-stat","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"SECRET=CANARY_VALUE_99 backlot --studio acme-shop status --json"}}}"#,
    );
    assert_eq!(out.trim(), r#"{"decision":"allow"}"#);
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PreToolUse");
    assert_eq!(line["is_status"], true);

    let out = run_agy(
        &agy_args,
        &env,
        &s.files,
        r#"{"conversationId":"c-stat","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"FOO=SECRET_TOKEN env BAR=secret2 /usr/local/bin/backlot --studio s1 --json status --all"}}}"#,
    );
    assert_eq!(out.trim(), r#"{"decision":"allow"}"#);
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PreToolUse");
    assert_eq!(line["is_status"], true);

    // 2. agy PreToolUse with non-status subcommand omits is_status.
    run_agy(
        &agy_args,
        &env,
        &s.files,
        r#"{"conversationId":"c-stat","hookEventName":"PreToolUse","toolCall":{"name":"run_command","args":{"CommandLine":"backlot deliver --check fmt=pass"}}}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PreToolUse");
    assert!(line.get("is_status").is_none(), "{line}");

    // 3. Non-agy PreToolUse with tool_input.command running backlot status.
    let claude_args = vec![
        "--runner".into(),
        "claude".into(),
        "--file".into(),
        sig_arg.clone(),
    ];
    run_agy(
        &claude_args,
        &env,
        &s.files,
        r#"{"session_id":"s-cl","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git status && backlot --studio=s2 status"}}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PreToolUse");
    assert_eq!(line["is_status"], true);

    // 4. beforeShellExecution with top-level command.
    let cursor_args = vec!["--file".into(), sig_arg.clone()];
    run_agy(
        &cursor_args,
        &env,
        &s.files,
        r#"{"session_id":"s-bse","hook_event_name":"beforeShellExecution","command":"backlot status"}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "beforeShellExecution");
    assert_eq!(line["is_status"], true);

    // 5. Quoted command / echo "backlot status" and `--studio status` omit is_status.
    run_agy(
        &claude_args,
        &env,
        &s.files,
        r#"{"session_id":"s-q","hook_event_name":"PreToolUse","tool_input":{"command":"echo \"backlot status\"; backlot --studio status deliver"}}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PreToolUse");
    assert!(line.get("is_status").is_none(), "{line}");

    // 6. PermissionRequest and Stop/UserPromptSubmit omit is_status even with matching command text.
    run_agy(
        &claude_args,
        &env,
        &s.files,
        r#"{"session_id":"s-pr","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"backlot status"}}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "PermissionRequest");
    assert!(line.get("is_status").is_none(), "{line}");

    run_agy(
        &agy_args,
        &env,
        &s.files,
        r#"{"conversationId":"c-stat","hookEventName":"PreInvocation","lastUserInput":"backlot status"}"#,
    );
    let line = last_signal_json(&sig);
    assert_eq!(line["event"], "UserPromptSubmit");
    assert!(line.get("is_status").is_none(), "{line}");

    // Privacy: PreToolUse and beforeShellExecution lines must never leak raw commands or secrets.
    let content = std::fs::read_to_string(&sig).unwrap();
    for raw_line in content.lines() {
        let v: serde_json::Value = serde_json::from_str(raw_line).unwrap();
        if matches!(
            v.get("event").and_then(|x| x.as_str()),
            Some("PreToolUse" | "beforeShellExecution")
        ) {
            assert!(v.get("tool_input").is_none(), "{raw_line}");
            assert!(v.get("toolCall").is_none(), "{raw_line}");
            assert!(v.get("command").is_none(), "{raw_line}");
        }
    }
    assert!(!content.contains("CANARY_VALUE_99"));
    assert!(!content.contains("SECRET_TOKEN"));
    assert!(!content.contains("secret2"));
}

#[test]
fn command_invokes_backlot_status_covers_shell_syntax() {
    use crate::hook::command_invokes_backlot_status;

    assert!(command_invokes_backlot_status("backlot status"));
    assert!(command_invokes_backlot_status(
        "/usr/local/bin/backlot status"
    ));
    assert!(command_invokes_backlot_status(
        "backlot --studio acme-shop status --json"
    ));
    assert!(command_invokes_backlot_status(
        "SECRET=CANARY_VALUE_99 backlot status"
    ));
    assert!(command_invokes_backlot_status(
        "/usr/bin/backlot --json status"
    ));
    assert!(command_invokes_backlot_status(
        "A=1 env B='x y' backlot --studio s1 --state-dir=/tmp/st --dir . status"
    ));
    assert!(command_invokes_backlot_status(
        "echo 'ok;backlot deliver'; backlot status"
    ));
    assert!(!command_invokes_backlot_status("echo backlot status"));
    assert!(!command_invokes_backlot_status(r#"echo "backlot status""#));
    assert!(!command_invokes_backlot_status(
        r#"rg "backlot status" src/"#
    ));
    assert!(!command_invokes_backlot_status(
        "git commit -m 'backlot status'"
    ));
    assert!(!command_invokes_backlot_status("backlot progress 'status'"));
    assert!(!command_invokes_backlot_status("cargo test"));
    assert!(!command_invokes_backlot_status(
        r"echo backlot\; backlot status"
    ));
    assert!(!command_invokes_backlot_status("backlot --studio status"));
    assert!(!command_invokes_backlot_status("1BAD=1 backlot status"));
    assert!(!command_invokes_backlot_status("backlot deliver"));
}

#[test]
fn agy_pre_tool_uses_payload_cwd_agents_fallback_and_refuses_missing_card_cwd() {
    let (s, mut env) = scratch();
    let ws = s.files.join("acme-shop");
    let repo = ws.join("repo");
    let agents = ws.join(".agents");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(agents.join("hooks.json"), "{}").unwrap();
    let ws_plain = ws.join("sub");
    let agents_plain = ws_plain.join(".agents");
    std::fs::create_dir_all(ws_plain.join("repo")).unwrap();
    std::fs::create_dir_all(&agents_plain).unwrap();

    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --no-git --cast {cast}",
            ws.display()
        ),
    );
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), "producer".into());
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        s.files.join("signals.jsonl").to_string_lossy().into_owned(),
    ];

    let check_last_refusal = || -> (String, RefusalDisposition) {
        let (events, _) = load_events(&studio_dir(&s.dir, "acme-shop")).unwrap();
        events
            .into_iter()
            .rev()
            .find_map(|e| match e.kind {
                EventKind::RoleRefused {
                    cwd, disposition, ..
                } => Some((cwd, disposition)),
                _ => None,
            })
            .expect("expected RoleRefused event")
    };

    // 1. Subprocess cwd is `<ws>/.agents`, payload `cwd` is `<ws>`.
    //    The refusal records the spawn directory (`<ws>`); the `-C repo`
    //    target (`<ws>/repo`) is resolved once, at proposal time.
    let p1 = serde_json::json!({
        "conversationId": "c-cwd",
        "hookEventName": "PreToolUse",
        "cwd": ws,
        "toolCall": {"name": "run_command", "args": {"CommandLine": "git -C repo push origin HEAD:refs/heads/feat-1"}}
    })
    .to_string();
    let out1: serde_json::Value =
        serde_json::from_str(run_agy(&args, &env, &agents, &p1).trim()).unwrap();
    assert!(
        out1["reason"]
            .as_str()
            .unwrap()
            .contains("sent to the person as a card"),
        "{out1}"
    );
    assert_eq!(
        check_last_refusal(),
        (ws.to_string_lossy().into_owned(), RefusalDisposition::Card),
        "role.refused.cwd is the spawn cwd, never the `-C` target"
    );

    // 2. Per-command relative `toolCall.args.Cwd` overrides enclosing workspace `cwd`.
    //    There is no `-C` left to apply, so spawn and target both read `<ws>/repo`.
    let p2 = serde_json::json!({
        "conversationId": "c-cwd",
        "hookEventName": "PreToolUse",
        "cwd": ws,
        "toolCall": {"name": "run_command", "args": {"CommandLine": "git push origin HEAD:refs/heads/feat-2", "Cwd": "repo"}}
    })
    .to_string();
    let out2: serde_json::Value =
        serde_json::from_str(run_agy(&args, &env, &agents, &p2).trim()).unwrap();
    assert!(
        out2["reason"]
            .as_str()
            .unwrap()
            .contains("sent to the person as a card"),
        "{out2}"
    );
    assert_eq!(
        check_last_refusal(),
        (
            repo.to_string_lossy().into_owned(),
            RefusalDisposition::Card
        )
    );

    // 3. Payload omits `cwd`, subprocess cwd is `<ws>/.agents` containing `hooks.json`.
    let p3 = serde_json::json!({
        "conversationId": "c-cwd",
        "hookEventName": "PreToolUse",
        "toolCall": {"name": "run_command", "args": {"CommandLine": "git -C repo push origin HEAD:refs/heads/feat-3"}}
    })
    .to_string();
    let out3: serde_json::Value =
        serde_json::from_str(run_agy(&args, &env, &agents, &p3).trim()).unwrap();
    assert!(
        out3["reason"]
            .as_str()
            .unwrap()
            .contains("sent to the person as a card"),
        "{out3}"
    );
    assert_eq!(
        check_last_refusal(),
        (ws.to_string_lossy().into_owned(), RefusalDisposition::Card)
    );

    // 4. Without `hooks.json`, `.agents` is not stripped and a missing
    //    payload cwd cannot be proven, so the hook fails closed instead of
    //    classifying against the subprocess's ambient directory.
    let out4 = run_agy(&args, &env, &agents_plain, &p3);
    let out4: serde_json::Value = serde_json::from_str(out4.trim()).unwrap();
    assert_eq!(out4["decision"], "deny", "{out4}");
    let reason4 = out4["reason"].as_str().unwrap();
    assert!(
        reason4.contains("does not prove a working directory"),
        "{reason4}"
    );
    assert_eq!(
        check_last_refusal(),
        (ws.to_string_lossy().into_owned(), RefusalDisposition::Card),
        "an unproven cwd must not record a refusal under the ambient directory"
    );
}

#[test]
fn m07_agy_snake_case_pre_tool_use_is_handled_identically_to_camel_case() {
    let (s, mut env) = scratch();
    let cast = fixture(&s, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    let sig = s.files.join("signals.jsonl");
    let args = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let payload = serde_json::json!({
        "session_id": "conv-snake",
        "hook_event_name": "PreToolUse",
        "cwd": s.files,
        "toolCall": {
            "name": "run_command",
            "args": {"CommandLine": "git push origin HEAD"}
        }
    })
    .to_string();
    let out = run_agy(&args, &env, &s.files, &payload);
    let parsed: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(parsed["decision"], "deny", "snake_case PreToolUse: {out}");
}
