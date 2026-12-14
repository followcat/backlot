//! Fail-first tests for `refusal_help.rs`, `OUTWARD_ACTION` suppression,
//! the 10/turn refusal flood cap, and the `N = 3` loop breaker across
//! `guard.rs`, `hook.rs` (`cline`, `claude`, `agy`), and `hook_pi.rs`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::event::{EventKind, LOOPING, OUTWARD_ACTION, RefusalDisposition};
use backlot_model::{EventBy, NewEvent};
use serde_json::{Value, json};

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, git};
use crate::guard::{apply_env, prepare_role, record_verdict_to_dir, run_in};
use crate::guard_git_tests::{GitStudio, argv, setup_git_studio};
use crate::hook::run_io_env;
use crate::store::{Pending, append, load_events};

const STOP_MARKER: &str = "\nSTOP: refused 3 times for (";

fn readonly_director_cast() -> String {
    CAST_TOML.replace(
        "[director]\nrunner = \"runner-d\"\nmodel = \"model-d\"\neffort = \"high\"\npermission_profile = \"standard\"",
        "[director]\nrunner = \"runner-d\"\nmodel = \"model-d\"\neffort = \"high\"\npermission_profile = \"readonly\"",
    )
}

fn env_for(gs: &GitStudio, role: &str, task: Option<&str>) -> (Env, PathBuf) {
    let role_dir = gs.sdir.join("roles").join(role);
    let exe_dir = gs.scratch.files.join("exe");
    prepare_role(&role_dir, exe_dir.to_str().unwrap()).unwrap();
    let fake_gh = exe_dir.join("gh");
    if !fake_gh.exists() {
        fs::write(&fake_gh, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&fake_gh, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut vars = gs.env.vars.clone();
    vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    vars.insert("BACKLOT_ROLE".into(), role.into());
    match task {
        Some(t) => {
            vars.insert("BACKLOT_TASK".into(), t.into());
        }
        None => {
            vars.remove("BACKLOT_TASK");
        }
    }
    vars.remove("GIT_CONFIG_COUNT");
    vars.remove("GIT_CONFIG_PARAMETERS");
    for i in 0..4 {
        vars.remove(&format!("GIT_CONFIG_KEY_{i}"));
        vars.remove(&format!("GIT_CONFIG_VALUE_{i}"));
    }
    let base_path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    apply_env(
        &mut vars,
        &role_dir,
        exe_dir.to_str().unwrap(),
        &base_path,
        Some(&base_path),
    );
    (Env { vars }, role_dir)
}

fn run_hook(args: &[&str], env: &Env, cwd: &Path, payload: &Value) -> Value {
    let argv_s: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let bytes = payload.to_string().into_bytes();
    let mut inp = bytes.as_slice();
    let mut out = Vec::new();
    let code = run_io_env(
        &argv_s,
        env,
        cwd,
        Duration::from_millis(1500),
        &mut inp,
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS, "{args:?}");
    let text = String::from_utf8(out).unwrap();
    serde_json::from_str(text.trim())
        .unwrap_or_else(|e| panic!("hook must emit JSON: {e}: `{text}`"))
}

fn hook_deny_reason(runner: &str, v: &Value) -> String {
    match runner {
        "claude" | "cmd" => v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap_or_else(|| panic!("expected claude deny reason, got {v}"))
            .to_string(),
        "agy" => v["reason"]
            .as_str()
            .unwrap_or_else(|| panic!("expected agy deny reason, got {v}"))
            .to_string(),
        "cline" | "pi" => v["errorMessage"]
            .as_str()
            .unwrap_or_else(|| panic!("expected cline/pi deny errorMessage, got {v}"))
            .to_string(),
        _ => unreachable!(),
    }
}

fn hook_payload(runner: &str, cwd: &Path, cmd: &str) -> Value {
    match runner {
        "claude" | "cmd" => json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "cwd": cwd,
            "tool_input": { "command": cmd },
        }),
        "agy" => json!({
            "conversationId": "conv-refusal-help",
            "hookEventName": "PreToolUse",
            "cwd": cwd,
            "toolCall": { "name": "run_command", "args": { "CommandLine": cmd } },
        }),
        "cline" | "pi" => json!({
            "cwd": cwd,
            "tool_call": { "name": "run_commands", "input": { "commands": [cmd] } },
        }),
        _ => unreachable!(),
    }
}

fn events_of(sdir: &Path) -> Vec<EventKind> {
    load_events(sdir)
        .unwrap()
        .0
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

fn count_attention(events: &[EventKind], role: &str, reason: &str) -> usize {
    events
        .iter()
        .filter(|k| {
            matches!(
                k,
                EventKind::AttentionRaised {
                    role: r,
                    reason: re,
                    needs_user: false,
                    ..
                } if r == role && re == reason
            )
        })
        .count()
}

fn count_refused(events: &[EventKind], role: &str) -> usize {
    events
        .iter()
        .filter(|k| {
            matches!(
                k,
                EventKind::RoleRefused {
                    role: r,
                    disposition: RefusalDisposition::Refused,
                    ..
                } if r == role
            )
        })
        .count()
}

#[test]
fn local_containment_and_readonly_refusal_help_and_outward_suppression() {
    let cast = readonly_director_cast();
    let gs = setup_git_studio(&cast);
    let (actor_env, actor_dir) = env_for(&gs, "actor-t1-c1", Some("t1"));
    let (director_env, director_dir) = env_for(&gs, "director", None);
    let outside = gs.scratch.files.join("outside-work");
    fs::create_dir_all(&outside).unwrap();

    // 1. Local containment via shim (`git -C /outside status`) shows alternatives and omits ask-person.
    let (code, msg) = run_in(
        &argv(&["git", "--", "-C", outside.to_str().unwrap(), "status"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert_eq!(code, ExitCode::from(126));
    let msg = msg.expect("containment refusal text");
    assert!(msg.contains("Allowed alternatives:"), "{msg}");
    assert!(msg.contains("$ROLE_SCRATCH_DIR"), "{msg}");
    let actor_scratch = actor_dir.join("scratch");
    assert!(
        msg.contains(actor_scratch.to_string_lossy().as_ref()),
        "must name literal scratch path {actor_scratch:?}: {msg}"
    );
    assert!(
        msg.contains("backlot check-run <name> -- <subset>"),
        "{msg}"
    );
    assert!(!msg.contains("ask with backlot ask"), "{msg}");
    assert!(!msg.contains("is the person's to run"), "{msg}");
    assert!(msg.contains("not an outward action"), "{msg}");
    assert!(msg.contains("do not run `backlot ask`"), "{msg}");

    // 2. Readonly refusal via shim (inside director's worktree) + agy file write tool shows check-run & check logs.
    let integration = gs.sdir.join("work/integration");
    git(
        &gs.repo,
        &[
            "worktree",
            "add",
            "-b",
            "integration",
            integration.to_str().unwrap(),
        ],
    );
    let (code_ro, msg_ro) = run_in(
        &argv(&["git", "--", "commit", "-m", "nope"]),
        &director_env,
        &integration,
        false,
    );
    assert_eq!(code_ro, ExitCode::from(126));
    let msg_ro = msg_ro.expect("readonly refusal text");
    assert!(msg_ro.contains("Allowed alternatives:"), "{msg_ro}");
    assert!(msg_ro.contains("$ROLE_SCRATCH_DIR"), "{msg_ro}");
    let director_scratch = director_dir.join("scratch");
    assert!(
        msg_ro.contains(director_scratch.to_string_lossy().as_ref()),
        "{msg_ro}"
    );
    assert!(
        msg_ro.contains("backlot check-run <name> -- <subset>"),
        "{msg_ro}"
    );
    let log_prefix = format!("{}/checks/<seq>-<name>.log", gs.sdir.display());
    assert!(
        msg_ro.contains(&log_prefix) || msg_ro.contains("checks/*.log"),
        "expected studio check log hint in readonly refusal: {msg_ro}"
    );
    assert!(!msg_ro.contains("ask with backlot ask"), "{msg_ro}");
    assert!(msg_ro.contains("not an outward action"), "{msg_ro}");
    assert!(msg_ro.contains("do not run `backlot ask`"), "{msg_ro}");

    let agy_tool = run_hook(
        &["--runner", "agy"],
        &director_env,
        &gs.work,
        &json!({
            "conversationId": "conv-ro",
            "hookEventName": "PreToolUse",
            "cwd": gs.work,
            "toolCall": { "name": "write_to_file", "args": { "TargetFile": "a.txt" } },
        }),
    );
    let agy_reason = hook_deny_reason("agy", &agy_tool);
    assert!(
        agy_reason.contains("readonly role cannot run 'write_to_file'"),
        "{agy_reason}"
    );
    assert!(agy_reason.contains("Allowed alternatives:"), "{agy_reason}");
    assert!(agy_reason.contains("checks/*.log"), "{agy_reason}");
    assert!(!agy_reason.contains("ask with backlot ask"), "{agy_reason}");
    assert!(agy_reason.contains("not an outward action"), "{agy_reason}");
    assert!(
        agy_reason.contains("do not run `backlot ask`"),
        "{agy_reason}"
    );

    // 3. Claude hook containment (`git -c core.hooksPath=/dev/null status`) suppresses OUTWARD_ACTION.
    let sig = gs.scratch.files.join("claude.signals.jsonl");
    let claude_out = run_hook(
        &["--runner", "claude", "--file", sig.to_str().unwrap()],
        &actor_env,
        &gs.work,
        &hook_payload("claude", &gs.work, "git -c core.hooksPath=/dev/null status"),
    );
    let claude_reason = hook_deny_reason("claude", &claude_out);
    assert!(
        claude_reason.contains("Allowed alternatives:"),
        "{claude_reason}"
    );
    assert!(
        !claude_reason.contains("ask with backlot ask"),
        "{claude_reason}"
    );
    assert!(
        claude_reason.contains("not an outward action"),
        "{claude_reason}"
    );
    assert!(
        claude_reason.contains("do not run `backlot ask`"),
        "{claude_reason}"
    );

    let ev_local = events_of(&gs.sdir);
    assert_eq!(count_attention(&ev_local, "actor-t1-c1", OUTWARD_ACTION), 0);
    assert_eq!(count_attention(&ev_local, "director", OUTWARD_ACTION), 0);

    // 4. True outward rule keeps person wording AND raises OUTWARD_ACTION.
    let (code_out, msg_out) = run_in(
        &argv(&["gh", "--", "pr", "close", "42"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert_eq!(code_out, ExitCode::from(126));
    assert_eq!(
        msg_out.as_deref(),
        Some(
            "refused by backlot: gh pr close 42 is the person's to run; ask with backlot ask (gh write)"
        )
    );
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", OUTWARD_ACTION),
        1
    );

    // 5. snapshot_error wording stays unchanged on containment/readonly refusals.
    let mut bad_env = Env {
        vars: Default::default(),
    };
    bad_env.vars.insert("BACKLOT_ROLE".into(), "actor-m".into());
    bad_env
        .vars
        .insert("BACKLOT_ROLE_TOKEN".into(), "tok".into());
    bad_env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        gs.scratch
            .dir
            .join("machine")
            .to_string_lossy()
            .into_owned(),
    );
    let snap_out = run_hook(
        &["--runner", "agy"],
        &bad_env,
        &gs.work,
        &hook_payload("agy", &gs.work, "git -C /outside status"),
    );
    let snap_reason = hook_deny_reason("agy", &snap_out);
    assert!(
        snap_reason.contains("blocked until guard snapshot is valid"),
        "{snap_reason}"
    );
}

#[test]
fn turn_flood_cap_stops_at_ten_and_resets_on_message_delivered_and_role_started() {
    let gs = setup_git_studio(CAST_TOML);
    let (actor_env, _) = env_for(&gs, "actor-t1-c1", Some("t1"));
    append(&gs.sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "actor-t1-c1".into(),
                    terminal: None,
                    actor: None,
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

    for i in 1..=12 {
        let out_dir = gs.scratch.files.join(format!("out-{i}"));
        fs::create_dir_all(&out_dir).unwrap();
        let (code, msg) = run_in(
            &argv(&["git", "--", "-C", out_dir.to_str().unwrap(), "status"]),
            &actor_env,
            &gs.work,
            false,
        );
        assert_eq!(code, ExitCode::from(126));
        let msg = msg.unwrap();
        if i < 3 {
            assert!(!msg.contains(STOP_MARKER), "hit {i}: {msg}");
        } else {
            let expected_stop = "\nSTOP: refused 3 times for (git path outside work area). Stage raised one attention to your reviewer. Stop running commands, end your turn immediately, and wait for guidance.";
            assert!(msg.ends_with(expected_stop), "hit {i}: {msg}");
        }
    }

    let evs = events_of(&gs.sdir);
    assert_eq!(
        count_refused(&evs, "actor-t1-c1"),
        10,
        "10/turn flood cap must skip RoleRefused #11 and #12"
    );
    assert_eq!(
        count_attention(&evs, "actor-t1-c1", LOOPING),
        1,
        "only one LOOPING attention raised in the turn"
    );
    assert_eq!(count_attention(&evs, "actor-t1-c1", OUTWARD_ACTION), 0);

    // Key None rule distinctly by command: 10 of cmd-a + 1 of cmd-b = 11 recorded; 11th cmd-a capped.
    for _ in 0..11 {
        record_verdict_to_dir(
            &gs.sdir,
            "actor-t1-c1".into(),
            Some("t1".into()),
            None,
            None,
            &gs.work,
            "cmd-alpha",
            &[String::from("cmd-alpha")],
            None,
            RefusalDisposition::Refused,
            &[],
        )
        .unwrap();
    }
    record_verdict_to_dir(
        &gs.sdir,
        "actor-t1-c1".into(),
        Some("t1".into()),
        None,
        None,
        &gs.work,
        "cmd-beta",
        &[String::from("cmd-beta")],
        None,
        RefusalDisposition::Refused,
        &[],
    )
    .unwrap();
    let evs_none = events_of(&gs.sdir);
    assert_eq!(count_refused(&evs_none, "actor-t1-c1"), 21);
    assert_eq!(count_attention(&evs_none, "actor-t1-c1", LOOPING), 1);

    // Advance turn via MessageDelivered -> counter resets so #1 of new turn records and omits STOP.
    let queued_seq = append(&gs.sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("director"),
                EventKind::MessageQueued {
                    to: "actor-t1-c1".into(),
                    file: None,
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
    .unwrap()
    .seq;
    append(&gs.sdir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::MessageDelivered { target: queued_seq },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let next_out = gs.scratch.files.join("out-after-deliver");
    fs::create_dir_all(&next_out).unwrap();
    let (_, msg_new_turn) = run_in(
        &argv(&["git", "--", "-C", next_out.to_str().unwrap(), "status"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert!(!msg_new_turn.unwrap().contains(STOP_MARKER));
    assert_eq!(count_refused(&events_of(&gs.sdir), "actor-t1-c1"), 22);

    // Advance turn via RoleStarted -> counter resets again.
    for _ in 0..2 {
        let _ = run_in(
            &argv(&["git", "--", "-C", next_out.to_str().unwrap(), "status"]),
            &actor_env,
            &gs.work,
            false,
        );
    }
    append(&gs.sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "actor-t1-c1".into(),
                    terminal: None,
                    actor: None,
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
    let (_, after_restart) = run_in(
        &argv(&["git", "--", "-C", next_out.to_str().unwrap(), "status"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert!(!after_restart.unwrap().contains(STOP_MARKER));
}

#[test]
fn loop_breaker_stop_trailer_across_all_hooks() {
    let cast = readonly_director_cast();
    let gs = setup_git_studio(&cast);
    let outside = gs.scratch.files.join("ext");
    fs::create_dir_all(&outside).unwrap();
    let cmd = format!("git -C {} status", outside.display());

    let sig = gs.scratch.files.join("loop-claude.signals.jsonl");
    let claude_args = ["--runner", "claude", "--file", sig.to_str().unwrap()];
    for (runner, args, role) in [
        ("cline", &["--runner", "cline"][..], "actor-t1-c1"),
        ("claude", &claude_args[..], "actor-t2-c1"),
        ("agy", &["--runner", "agy"][..], "director"),
        ("pi", &["--runner", "pi"][..], "writer"),
    ] {
        let task = role
            .strip_prefix("actor-")
            .and_then(|s| s.split('-').next());
        let (env, _) = env_for(&gs, role, task);
        for attempt in 1..=3 {
            let payload = if runner == "agy" {
                json!({
                    "conversationId": "conv-loop",
                    "hookEventName": "PreToolUse",
                    "cwd": gs.work,
                    "toolCall": { "name": "edit_file", "args": { "Path": "a.rs" } },
                })
            } else {
                hook_payload(runner, &gs.work, &cmd)
            };
            let out = run_hook(args, &env, &gs.work, &payload);
            let reason = hook_deny_reason(runner, &out);
            if attempt < 3 {
                assert!(
                    !reason.contains(STOP_MARKER),
                    "{runner} #{attempt}: {reason}"
                );
            } else {
                let expected_rule = if runner == "agy" {
                    "readonly file write"
                } else {
                    "git path outside work area"
                };
                let stop = format!(
                    "\nSTOP: refused 3 times for ({expected_rule}). Stage raised one attention to your reviewer. Stop running commands, end your turn immediately, and wait for guidance."
                );
                assert!(reason.ends_with(&stop), "{runner} #{attempt}: {reason}");
            }
        }
        assert_eq!(
            count_attention(&events_of(&gs.sdir), role, LOOPING),
            1,
            "{runner}"
        );
    }
}

fn start_role_turn(sdir: &Path, role: &str) -> u64 {
    append(sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: role.into(),
                    terminal: None,
                    actor: None,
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
    .unwrap()
    .seq
}

fn clear_latest_looping(sdir: &Path, role: &str) {
    let target = load_events(sdir)
        .unwrap()
        .0
        .into_iter()
        .rev()
        .find_map(|e| match e.kind {
            EventKind::AttentionRaised {
                role: r,
                reason,
                needs_user: false,
                ..
            } if r == role && reason == LOOPING => Some(e.seq),
            _ => None,
        })
        .expect("open looping attention to clear");
    append(sdir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("director"),
                EventKind::AttentionCleared {
                    target,
                    reason: Some("cleared".into()),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

#[test]
fn looping_attention_reraises_on_new_turn_diff_rule_and_over_10m_window() {
    let gs = setup_git_studio(CAST_TOML);
    let (actor_env, _) = env_for(&gs, "actor-t1-c1", Some("t1"));
    let outside = gs.scratch.files.join("loop-outside");
    fs::create_dir_all(&outside).unwrap();
    let out_s = outside.to_str().unwrap();

    // 1. Turn 1: 3 refusals on rule A raise LOOPING #1, then reviewer clears it.
    let _t1 = start_role_turn(&gs.sdir, "actor-t1-c1");
    for _ in 0..3 {
        assert_eq!(
            run_in(
                &argv(&["git", "--", "-C", out_s, "status"]),
                &actor_env,
                &gs.work,
                false
            )
            .0,
            ExitCode::from(126)
        );
    }
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        1
    );
    clear_latest_looping(&gs.sdir, "actor-t1-c1");

    // Same turn + same rule (#4) must stay deduplicated after clear.
    assert_eq!(
        run_in(
            &argv(&["git", "--", "-C", out_s, "status"]),
            &actor_env,
            &gs.work,
            false
        )
        .0,
        ExitCode::from(126)
    );
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        1
    );

    // Same turn + DIFFERENT rule (hooksPath tampered) reaches N=3 -> raises LOOPING #2.
    for _ in 0..3 {
        assert_eq!(
            run_in(
                &argv(&["git", "--", "-c", "core.hooksPath=/dev/null", "status"]),
                &actor_env,
                &gs.work,
                false
            )
            .0,
            ExitCode::from(126)
        );
    }
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        2
    );
    clear_latest_looping(&gs.sdir, "actor-t1-c1");

    // 2. New turn (Turn 2) within 10m of cleared attention: 3 refusals raise LOOPING #3.
    let _t2 = start_role_turn(&gs.sdir, "actor-t1-c1");
    for _ in 0..3 {
        let _ = run_in(
            &argv(&["git", "--", "-C", out_s, "status"]),
            &actor_env,
            &gs.work,
            false,
        );
    }
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        3
    );

    // 3. New turn while LOOPING #3 is still OPEN must NOT raise another LOOPING attention.
    let _t3 = start_role_turn(&gs.sdir, "actor-t1-c1");
    for _ in 0..3 {
        let _ = run_in(
            &argv(&["git", "--", "-C", out_s, "status"]),
            &actor_env,
            &gs.work,
            false,
        );
    }
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        3
    );
    clear_latest_looping(&gs.sdir, "actor-t1-c1");

    // 4. Turn 4 with hits spanning >10m (first 2 RoleRefused aged back 15m): #3 raises LOOPING #4.
    let t4 = start_role_turn(&gs.sdir, "actor-t1-c1");
    for _ in 0..2 {
        let _ = run_in(
            &argv(&["git", "--", "-C", out_s, "status"]),
            &actor_env,
            &gs.work,
            false,
        );
    }
    let aged: Vec<String> = load_events(&gs.sdir)
        .unwrap()
        .0
        .into_iter()
        .map(|mut e| {
            if e.seq > t4 && matches!(e.kind, EventKind::RoleRefused { .. }) {
                e.ts_ms = e.ts_ms.saturating_sub(15 * 60 * 1000);
            }
            serde_json::to_string(&e).unwrap()
        })
        .collect();
    fs::write(
        gs.sdir.join("events.jsonl"),
        format!("{}\n", aged.join("\n")),
    )
    .unwrap();

    let (_, msg3) = run_in(
        &argv(&["git", "--", "-C", out_s, "status"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert!(msg3.unwrap().contains(STOP_MARKER));
    assert_eq!(
        count_attention(&events_of(&gs.sdir), "actor-t1-c1", LOOPING),
        4
    );
}

/// M-17 regression:
/// 1) `role_turn_seq` advances on `RoleResumed` as well as `RoleStarted`, so a
///    resumed session starts a fresh refusal turn count instead of triggering
///    `STOP:` on its very first refusal.
/// 2) Remote machine roles track local per-turn refusals and receive the N=3
///    `STOP:` rule from `record_verdict_with_hosts_counted`.
#[test]
fn role_resumed_advances_turn_seq_and_machine_roles_get_loop_stop() {
    let gs = setup_git_studio(CAST_TOML);
    let (actor_env, _) = env_for(&gs, "actor-t1-c1", Some("t1"));
    let outside = gs.scratch.files.join("outside-m17");
    fs::create_dir_all(&outside).unwrap();
    let out_s = outside.to_str().unwrap();

    // Two refusals before resume.
    for _ in 0..2 {
        let (_, msg) = run_in(
            &argv(&["git", "--", "-C", out_s, "status"]),
            &actor_env,
            &gs.work,
            false,
        );
        assert!(!msg.unwrap().contains(STOP_MARKER));
    }

    // Resume the role: `role_turn_seq` must advance to the `RoleResumed` seq.
    let resumed = append(&gs.sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleResumed {
                    role: "actor-t1-c1".into(),
                    terminal: Some("bl-acme-shop-t1".into()),
                    actor: None,
                    session_id: Some("sess-1".into()),
                    reason: Some("recovered".into()),
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                    conversation_db_bytes: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(
        crate::refusal_help::role_turn_seq(&gs.sdir, "actor-t1-c1"),
        resumed.seq
    );

    // First refusal after resume must NOT fire N=3 STOP:.
    let (_, msg_after_resume) = run_in(
        &argv(&["git", "--", "-C", out_s, "status"]),
        &actor_env,
        &gs.work,
        false,
    );
    assert!(
        !msg_after_resume.unwrap().contains(STOP_MARKER),
        "first refusal after RoleResumed must not inherit prior session's count"
    );

    // Machine role: 3rd matching refusal returns `Some(rule)` for the STOP: trailer
    // even without a reachable hub.
    let mbase = gs.scratch.dir.join("machine-m17");
    fs::create_dir_all(&mbase).unwrap();
    let mut mvars = std::collections::BTreeMap::new();
    mvars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    mvars.insert("BACKLOT_ROLE_TOKEN".into(), "tok-m17".into());
    mvars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    mvars.insert("HC_TERMINAL_ID".into(), "term-m17-1".into());
    let menv = Env { vars: mvars };
    let rule = Some("git path outside work area");
    let args = vec!["git".into(), "-C".into(), out_s.into(), "status".into()];
    let r1 = crate::guard::record_verdict_with_hosts_counted(
        &menv,
        &gs.work,
        "git status",
        &args,
        rule,
        RefusalDisposition::Refused,
        &[],
    );
    assert!(!matches!(r1, Ok(Some(_))), "1st refusal must not STOP: {r1:?}");
    let r2 = crate::guard::record_verdict_with_hosts_counted(
        &menv,
        &gs.work,
        "git status",
        &args,
        rule,
        RefusalDisposition::Refused,
        &[],
    );
    assert!(!matches!(r2, Ok(Some(_))), "2nd refusal must not STOP: {r2:?}");
    let r3 = crate::guard::record_verdict_with_hosts_counted(
        &menv,
        &gs.work,
        "git status",
        &args,
        rule,
        RefusalDisposition::Refused,
        &[],
    );
    assert_eq!(
        r3,
        Ok(Some("git path outside work area".into())),
        "3rd machine refusal must return stop_rule for STOP: trailer"
    );
}
