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

pub(crate) fn invoke_pi(args: &[&str], env: &Env, cwd: &Path, payload: &[u8]) -> Value {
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

pub(crate) fn bash_payload(cwd: &Path, cmd: &str) -> Vec<u8> {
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
fn pi_resolves_relative_tool_call_cwd_against_session_cwd_and_fails_closed_without_one() {
    let (_s, env, _sdir, work, sig) = setup_studio_role("director");
    let sig_s = sig.to_string_lossy().into_owned();
    let payload = json!({
        "cwd": work,
        "tool_call": {
            "name": "run_commands",
            "input": {"cwd": "config", "commands": ["ls"]}
        },
    });
    let out = invoke_pi(
        &["pi", "--file", &sig_s],
        &env,
        &work,
        &serde_json::to_vec(&payload).unwrap(),
    );
    assert_eq!(out["cancel"], false, "{out}");
    let auto = fs::read_to_string(&sig).unwrap();
    let line: Value = serde_json::from_str(auto.lines().next_back().unwrap()).unwrap();
    assert_eq!(line["event"], "PermitAutoAllow", "{line}");
    assert_eq!(
        line["cwd"],
        work.join("config").to_string_lossy().as_ref(),
        "{line}"
    );

    // Without a proven session cwd the relative tool cwd stays unproven.
    let payload = json!({
        "tool_call": {
            "name": "run_commands",
            "input": {"cwd": "config", "commands": ["ls"]}
        },
    });
    let out = invoke_pi(&["pi"], &env, &work, &serde_json::to_vec(&payload).unwrap());
    assert_eq!(out["cancel"], true, "{out}");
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

pub(crate) fn setup_v2_hub(
    checks: &[(&str, &str)],
) -> (crate::cli_testkit::Scratch, Env, PathBuf, PathBuf) {
    use backlot_model::event::{ActorIdentity, CheckDecl};
    use backlot_model::testkit::{ev, studio_kind, task_created};

    let (s, mut env) = scratch();
    let sdir = studio_dir(&s.dir, "acme-shop");
    let repo = sdir.join("repo");
    let work_t1 = sdir.join("work/t1");
    let work_t2 = sdir.join("work/t2");
    let work_t3 = sdir.join("work/t3");
    let work_int = sdir.join("work/integration");
    for d in [&sdir, &repo, &work_t1, &work_t2, &work_t3, &work_int] {
        fs::create_dir_all(d).unwrap();
    }
    fs::create_dir_all(work_t1.join("config")).unwrap();
    fs::write(work_t1.join("config/models.json"), "{}\n").unwrap();
    fs::write(work_t1.join(".env"), "SECRET=1\n").unwrap();
    let home = s.files.join("decoy-home");
    fs::create_dir_all(&home).unwrap();
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());

    let mut created = studio_kind();
    if let EventKind::StudioCreated {
        repo: r, checks: c, ..
    } = &mut created
    {
        *r = repo.to_string_lossy().into_owned();
        *c = checks
            .iter()
            .map(|(n, cmd)| CheckDecl::new(*n, *cmd, 600))
            .collect();
    }
    let actor = |profile: &str| ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    };
    let events = [
        created,
        task_created("t1", "feature", 1),
        EventKind::TaskCast {
            task: "t1".into(),
            candidate: "actor-a".into(),
            actor: actor("worktree"),
            reason: "work".into(),
            tier_override: false,
            priority: None,
        },
        EventKind::RoleStarted {
            role: "actor-t1-c1".into(),
            terminal: Some("t1-p1".into()),
            actor: None,
            session_id: None,
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
        task_created("t2", "audit", 1),
        EventKind::TaskCast {
            task: "t2".into(),
            candidate: "actor-b".into(),
            actor: actor("worktree"),
            reason: "audit".into(),
            tier_override: false,
            priority: None,
        },
        task_created("t3", "feature", 1),
        EventKind::TaskCast {
            task: "t3".into(),
            candidate: "actor-b".into(),
            actor: actor("readonly"),
            reason: "ro".into(),
            tier_override: false,
            priority: None,
        },
    ];
    let lines: Vec<String> = events
        .into_iter()
        .enumerate()
        .map(|(i, k)| {
            let who = if matches!(k, EventKind::RoleStarted { .. }) {
                "stage"
            } else {
                "director"
            };
            serde_json::to_string(&ev((i + 1) as u64, who, k)).unwrap()
        })
        .collect();
    fs::write(sdir.join("events.jsonl"), lines.join("\n") + "\n").unwrap();
    (s, env, sdir, work_t1)
}

pub(crate) fn assert_verdict(out: &Value, decision: &str, cancel: bool, ctx: &str) {
    assert_eq!(out["decision"], decision, "{ctx}: {out}");
    assert_eq!(out["cancel"], cancel, "{ctx}: {out}");
    match decision {
        "ask" => assert!(
            out["reason"].as_str().is_some_and(|r| !r.is_empty()),
            "{ctx}: {out}"
        ),
        "deny" => assert!(
            out["errorMessage"].as_str().is_some_and(|m| !m.is_empty()),
            "{ctx}: {out}"
        ),
        _ => {}
    }
}

#[test]
fn pi_three_verdicts_checks_permits_and_role_gates_on_hub() {
    let checks = [("pytest", "sh -c 'pytest -q'"), ("poison", "sh -c 'env'")];
    let (s, env, sdir, work) = setup_v2_hub(&checks);
    let sig = sdir.join("roles/actor-t1-c1/pi-signals.jsonl");
    let sig_s = sig.to_string_lossy().into_owned();
    let outside = s.files.join("outside");
    fs::create_dir_all(&outside).unwrap();

    // 1. Read-only -> allow, in-worktree clean actor command -> allow,
    //    outside-worktree / network / env-probe -> ask, hard deny -> deny.
    let ro = invoke_pi(
        &["pi"],
        &env,
        &work,
        &bash_payload(&work, "cat config/models.json"),
    );
    assert_verdict(&ro, "allow", false, "readonly cat");

    let in_wt = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, "touch new.txt"));
    assert_verdict(&in_wt, "allow", false, "in-worktree actor auto-allow");

    let out_touch = format!("touch {}/new.txt", outside.display());
    for prompt_cmd in [
        out_touch.as_str(),
        "curl https://example.com",
        "ls /tmp",
        "uv run python -c \"import os; print(sorted(os.environ))\"",
        "ps eww",
    ] {
        let ask = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, prompt_cmd));
        assert_verdict(&ask, "ask", true, prompt_cmd);
    }

    for bad in [
        "cat .env",
        "printenv",
        "env > /tmp/leak.txt",
        &format!("echo x > {}/events.jsonl", sdir.display()),
        "sh -c 'env'",
        "echo 'unterminated",
        "   ",
    ] {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, bad));
        assert_verdict(&out, "deny", true, bad);
    }

    // 2. Exact `[[checks]]` allow + PermitAutoAllow; extra args/chains stay ask.
    for ok_check in ["sh -c 'pytest -q'", "  sh -c 'pytest -q'  "] {
        let out = invoke_pi(
            &["pi", "--file", &sig_s],
            &env,
            &work,
            &bash_payload(&work, ok_check),
        );
        assert_verdict(&out, "allow", false, ok_check);
    }
    assert!(
        fs::read_to_string(&sig)
            .unwrap()
            .contains("PermitAutoAllow")
    );

    let non_exact_outside = format!("sh -c 'pytest -q' && touch {}/evil", outside.display());
    for non_exact in [
        non_exact_outside.as_str(),
        "sh -c 'pytest -q' && curl https://example.com",
    ] {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, non_exact));
        assert_verdict(&out, "ask", true, non_exact);
    }

    // 3. Remembered PermitKind::Shell pre-allow still matches first + logs EventKind::PermitUsed.
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work,
            &bash_payload(&work, &format!("pytest -q > {}/out.log", outside.display())),
        ),
        "ask",
        true,
        "outside redirect asks before permit",
    );
    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-sh-1".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: PermitKind::Shell,
                    rule: "pytest -q".into(),
                    outward: false,
                    from: 1,
                    runner: "pi".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    for ok_perm in ["pytest -q", "git status && pytest -q"] {
        let _ = fs::remove_file(&sig);
        let out = invoke_pi(
            &["pi", "--file", &sig_s],
            &env,
            &work,
            &bash_payload(&work, ok_perm),
        );
        assert_verdict(&out, "allow", false, ok_perm);
        assert!(
            fs::read_to_string(&sig)
                .unwrap()
                .contains("PermitAutoAllow")
        );
    }
    let (events, _) = load_events(&sdir).unwrap();
    let used_count = events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::PermitUsed { grants, role } if grants == &vec!["p-sh-1".to_string()] && role == "actor-t1-c1"))
        .count();
    assert_eq!(used_count, 2, "expected 2 PermitUsed events");
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work,
            &bash_payload(
                &work,
                &format!("pytest -q && touch {}/new.txt", outside.display()),
            ),
        ),
        "ask",
        true,
        "partially uncovered compound escaping worktree",
    );
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work,
            &bash_payload(&work, "pytest -q && cat .env"),
        ),
        "deny",
        true,
        "hard deny inside compound",
    );

    // 4. Role gates: --readonly, readonly profile, audit task, hollywood, broken state, standalone.
    for cmd in ["touch new.txt", "sh -c 'pytest -q'", "pytest -q"] {
        let ro_flag = invoke_pi(
            &["pi", "--readonly"],
            &env,
            &work,
            &bash_payload(&work, cmd),
        );
        assert_verdict(&ro_flag, "deny", true, &format!("--readonly: {cmd}"));
    }
    for (role, area, cmd) in [
        ("actor-t2-c1", sdir.join("work/t2"), "touch new.txt"),
        ("actor-t2-c1", sdir.join("work/t2"), "sh -c 'pytest -q'"),
        ("actor-t3-c1", sdir.join("work/t3"), "touch new.txt"),
        ("actor-t3-c1", sdir.join("work/t3"), "sh -c 'pytest -q'"),
        ("hollywood", work.clone(), "touch new.txt"),
        ("actor-t9-c1", work.clone(), "touch new.txt"),
    ] {
        let mut r_env = Env {
            vars: env.vars.clone(),
        };
        r_env.vars.insert("BACKLOT_ROLE".into(), role.into());
        assert_verdict(
            &invoke_pi(&["pi"], &r_env, &area, &bash_payload(&area, cmd)),
            "deny",
            true,
            &format!("{role}: {cmd}"),
        );
    }
    let mut bad_studio = Env {
        vars: env.vars.clone(),
    };
    bad_studio
        .vars
        .insert("BACKLOT_STUDIO".into(), "missing-studio".into());
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &bad_studio,
            &work,
            &bash_payload(&work, "touch new.txt"),
        ),
        "deny",
        true,
        "unreadable studio state",
    );
    let mut no_sdir = Env {
        vars: env.vars.clone(),
    };
    no_sdir.vars.remove("BACKLOT_STATE_DIR");
    let wt_s = work.to_string_lossy().into_owned();
    assert_verdict(
        &invoke_pi(
            &["pi", "--worktree", &wt_s],
            &no_sdir,
            &work,
            &bash_payload(&work, "cat config/models.json"),
        ),
        "deny",
        true,
        "incomplete role env",
    );
    let mut std_env = Env::default();
    std_env.vars.insert("HOME".into(), env.vars["HOME"].clone());
    assert_verdict(
        &invoke_pi(
            &["pi", "--worktree", &wt_s],
            &std_env,
            &work,
            &bash_payload(&work, "touch new.txt"),
        ),
        "deny",
        true,
        "standalone never asks",
    );
    assert_verdict(
        &invoke_pi(
            &["pi", "--worktree", &wt_s],
            &std_env,
            &work,
            &bash_payload(&work, "cat config/models.json"),
        ),
        "allow",
        false,
        "standalone allows read-only",
    );
}

#[test]
fn pi_three_verdicts_and_shell_permit_on_machine_without_hub_ledger() {
    use backlot_model::guard_snapshot::GuardSnapshot;

    let checks = [("pytest", "sh -c 'pytest -q'"), ("poison", "sh -c 'env'")];
    let (s, _env, sdir, _work) = setup_v2_hub(&checks);
    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-mach-1".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: PermitKind::Shell,
                    rule: "pytest -q".into(),
                    outward: false,
                    from: 1,
                    runner: "pi".into(),
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let state = crate::store::load_state(&sdir).unwrap();
    let snap = GuardSnapshot::from_state("acme-shop", &state).unwrap();

    let mach_base = s.files.join("mach-base");
    let mach_work_t1 = mach_base.join("work/t1");
    let mach_work_t2 = mach_base.join("work/t2");
    let mach_role = mach_base.join("roles/actor-t1-c1");
    let mach_role_t2 = mach_base.join("roles/actor-t2-c1");
    for d in [&mach_work_t1, &mach_work_t2, &mach_role, &mach_role_t2] {
        fs::create_dir_all(d).unwrap();
    }
    let mut mach_snap = snap;
    mach_snap.worker_dir = Some(mach_base.to_string_lossy().into_owned());
    mach_snap.repo_root = Some(mach_base.join("repo").to_string_lossy().into_owned());
    fs::write(
        mach_base.join("guard.json"),
        serde_json::to_string(&mach_snap).unwrap(),
    )
    .unwrap();

    let mut env = Env::default();
    env.vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars.insert("BACKLOT_ROLE_TOKEN".into(), "tok".into());
    env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mach_base.to_string_lossy().into_owned(),
    );
    env.vars.insert(
        "HOME".into(),
        s.files.join("decoy-home").to_string_lossy().into_owned(),
    );
    let sig = mach_role.join("pi-signals.jsonl");
    let sig_s = sig.to_string_lossy().into_owned();

    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "touch x.txt"),
        ),
        "allow",
        false,
        "machine worktree allow",
    );
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "touch /outside-machine-escape/x.txt"),
        ),
        "ask",
        true,
        "machine outside ask",
    );
    for ok_cmd in ["sh -c 'pytest -q'", "pytest -q", "git status && pytest -q"] {
        let out = invoke_pi(
            &["pi", "--file", &sig_s],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, ok_cmd),
        );
        assert_verdict(&out, "allow", false, ok_cmd);
    }
    // Machine auto-allow keeps the same fail-closed proof: unknown programs
    // ask, escaping input channels ask, and an unshadowed role temp variable
    // stays allowed.
    for cmd in [
        "xargs rm -rf .".to_string(),
        "awk 'BEGIN{system(\"env\")}' x.txt".to_string(),
        format!("strings {}/secret", mach_work_t2.display()),
        "find . -exec sh -c env ;".to_string(),
        "rg --pre env needle .".to_string(),
        "printf x | bash".to_string(),
        format!(
            "export TMPDIR={} && touch \"$TMPDIR/pwn\"",
            mach_work_t2.display()
        ),
    ] {
        let out = invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, &cmd),
        );
        assert_eq!(out["cancel"], true, "machine {cmd}: {out}");
    }
    for cmd in ["touch x.txt", "touch \"$TMPDIR/x\"", "pytest -q"] {
        let out = invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, cmd),
        );
        assert_verdict(&out, "allow", false, &format!("machine allow {cmd}"));
    }
    assert!(
        fs::read_to_string(&sig)
            .unwrap()
            .contains("PermitAutoAllow")
    );
    assert!(!mach_base.join("events.jsonl").exists());

    assert_verdict(
        &invoke_pi(
            &["pi", "--readonly"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "touch x.txt"),
        ),
        "deny",
        true,
        "machine --readonly",
    );
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "sh -c 'env'"),
        ),
        "deny",
        true,
        "machine poison",
    );

    let mut audit_env = Env {
        vars: env.vars.clone(),
    };
    audit_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &audit_env,
            &mach_work_t2,
            &bash_payload(&mach_work_t2, "touch x.txt"),
        ),
        "deny",
        true,
        "machine audit",
    );

    let mut unverified = Env {
        vars: env.vars.clone(),
    };
    unverified
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t99-c1".into());
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &unverified,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "touch x.txt"),
        ),
        "deny",
        true,
        "machine unverified",
    );

    fs::write(mach_base.join("guard.json"), "{corrupt").unwrap();
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &mach_work_t1,
            &bash_payload(&mach_work_t1, "ls"),
        ),
        "deny",
        true,
        "machine corrupt guard.json",
    );
}

#[test]
fn machine_actor_allows_worktree_writes_and_readonly_roots_while_keeping_ext_ro_immutable() {
    use backlot_model::event::{ActorIdentity, RoleConfigs, StudioMode};
    use backlot_model::guard_snapshot::GuardSnapshot;
    use backlot_model::state::StudioConfig;

    let tmp = TestDir::new("bl-pi-mach-ro");
    let mbase = tmp.join("remote/acme");
    let work = mbase.join("work/t1");
    let role_dir = mbase.join("roles/actor-t1-c1");
    let role_scratch = role_dir.join("scratch/sub");
    let ext_ro = tmp.join("ext-ro");
    let other_dir = tmp.join("other-dir");
    let home = tmp.join("home");
    let ssh_dir = home.join(".ssh");
    let symlink_to_ssh = tmp.join("link-ssh");
    for d in [
        &mbase,
        &work,
        &role_scratch,
        &ext_ro,
        &other_dir,
        &home,
        &ssh_dir,
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("main.py"), "print('ok')\n").unwrap();
    fs::write(ext_ro.join("baseline.py"), "needle = 1\n").unwrap();
    fs::write(other_dir.join("secret.py"), "needle = 2\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&ssh_dir, &symlink_to_ssh).unwrap();

    let actor = |profile: &str| ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("max".into()),
        permission_profile: profile.into(),
    };
    let mut snap = GuardSnapshot::from_state(
        "acme",
        &backlot_model::state::StudioState {
            studio: Some(StudioConfig {
                title: "acme".into(),
                repo: ext_ro.to_string_lossy().into_owned(),
                members: Vec::new(),
                no_git: false,
                mode: StudioMode::Standard,
                roles: RoleConfigs {
                    producer: actor("standard"),
                    director: actor("standard"),
                    writer: actor("readonly"),
                    supervisor: None,
                },
                candidates: Vec::new(),
                rework_cap: 2,
                stall_limit_s: 600,
                nudge_after_s: 180,
                escalate_after_s: 600,
                check_env: Vec::new(),
                checks: Vec::new(),
                task_budget_s: None,
                check_timeout_s: None,
                verify_auto_allow: true,
                readonly_roots: vec![
                    ext_ro.to_string_lossy().into_owned(),
                    symlink_to_ssh.to_string_lossy().into_owned(),
                ],
                protected_paths: Vec::new(),
                evidence_budget_per_req: None,
                limits: Default::default(),
                max_actors: backlot_model::event::default_max_actors(),
                push: Default::default(),
                design_gate: backlot_model::event::DesignGate::Off,
                machine: Some("remote-a".into()),
                worker_dir: Some(mbase.to_string_lossy().into_owned()),
                compaction: Default::default(),
                park_after_s: backlot_model::park::default_park_after_s(),
            }),
            roles: [(
                "actor-t1-c1".into(),
                backlot_model::state::RoleState {
                    live: true,
                    actor: Some(actor("standard")),
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        },
    )
    .unwrap();
    snap.seq = 1;
    snap.declared_checks = vec!["cargo check".into()];
    fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();

    let mut env = Env::default();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        role_dir.to_string_lossy().into_owned(),
    );
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars.insert("BACKLOT_STUDIO".into(), "acme".into());
    env.vars
        .insert("BACKLOT_ROLE_TOKEN".into(), "tok-test".into());
    env.vars.insert(
        "BACKLOT_GUARD_SNAPSHOT".into(),
        mbase.join("guard.json").to_string_lossy().into_owned(),
    );

    let ext_s = ext_ro.to_string_lossy().into_owned();
    let other_s = other_dir.to_string_lossy().into_owned();
    let scratch_s = role_scratch.to_string_lossy().into_owned();
    for allow_cmd in [
        "touch created_in_worktree.txt".to_string(),
        format!("mkdir -p {scratch_s}/nested"),
        format!("ls -la {ext_s}"),
        format!("wc -l {ext_s}/baseline.py"),
        format!("sha256sum {ext_s}/baseline.py"),
        format!("sed -n '/needle/p' {ext_s}/baseline.py"),
        format!("grep needle {ext_s}/baseline.py"),
        format!("rg needle {ext_s}/baseline.py"),
        format!("cp -p {ext_s}/baseline.py {scratch_s}/copy.py"),
        "pytest -q".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, &allow_cmd));
        assert_eq!(
            out["cancel"], false,
            "expected allow for `{allow_cmd}`: {out}"
        );
    }

    for blocked_cmd in [
        format!("touch {ext_s}/evil.txt"),
        format!("mkdir -p {ext_s}/evil-dir"),
        format!("echo bad > {ext_s}/baseline.py"),
        format!("sed -i 's/needle/bad/' {ext_s}/baseline.py"),
        format!("rm {ext_s}/baseline.py"),
        format!("sed -n '/needle/p' {other_s}/secret.py"),
        format!("ls {}", symlink_to_ssh.display()),
    ] {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, &blocked_cmd));
        assert_eq!(
            out["cancel"], true,
            "expected blocked/ask for `{blocked_cmd}`: {out}"
        );
    }
}

#[test]
fn writable_actor_auto_allow_is_fail_closed_for_unproven_programs_and_inputs() {
    let (s, env, sdir, work) = setup_v2_hub(&[]);
    let outside = s.files.join("outside");
    let sibling = sdir.join("work/t2");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    fs::write(outside.join("secret.txt"), "TOP\n").unwrap();
    fs::write(outside.join("archive.tar"), "not a tar\n").unwrap();
    fs::write(outside.join("script.sh"), "touch pwn\n").unwrap();
    let out_s = outside.to_string_lossy().into_owned();
    let sib = sibling.to_string_lossy().into_owned();

    let cases = [
        "xargs rm -rf .".to_string(),
        "awk 'BEGIN{system(\"env\")}' config/models.json".to_string(),
        format!("strings {out_s}/secret.txt"),
        format!("xxd {out_s}/secret.txt"),
        "uvx ruff check .".to_string(),
        format!("sed -n '1w {out_s}/events.jsonl' config/models.json"),
        format!("sed -n '1W {out_s}/events.jsonl' config/models.json"),
        // Literal /home/user escape: the test home path contains a `w`, which
        // the conservative script-write scanner would catch by accident.
        "sed -n 'r /home/user/outside/notes.txt' config/models.json".to_string(),
        "sed -n 'R /home/user/outside/notes.txt' config/models.json".to_string(),
        "sed -n '\\#needle#r /home/user/outside/notes.txt' config/models.json".to_string(),
        format!("tar -tf {out_s}/archive.tar"),
        format!("tar -C {out_s} -tf archive.tar"),
        "find . -exec sh -c env ;".to_string(),
        "rg --pre env needle .".to_string(),
        format!("cat < {out_s}/secret.txt"),
        format!("bash < {out_s}/script.sh"),
        "printf x | bash".to_string(),
        "cat config/models.json | python3".to_string(),
        format!("export TMPDIR={sib} && touch \"$TMPDIR/pwn\""),
        format!("export ROLE_SCRATCH_DIR={sib} && touch \"$ROLE_SCRATCH_DIR/pwn\""),
    ];
    for cmd in &cases {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, cmd));
        assert_eq!(out["cancel"], true, "{cmd}: {out}");
        assert!(
            matches!(out["decision"].as_str(), Some("ask" | "deny")),
            "{cmd}: {out}"
        );
    }

    // The documented routine allow shapes, including the unshadowed role
    // temp/scratch variables, stay green.
    for cmd in [
        "touch new.txt",
        "pytest -q",
        "sed -n 'r config/models.json' config/models.json",
        "touch \"$TMPDIR/x\"",
        "touch \"$ROLE_SCRATCH_DIR/x\"",
    ] {
        let out = invoke_pi(&["pi"], &env, &work, &bash_payload(&work, cmd));
        assert_verdict(&out, "allow", false, cmd);
    }
}

#[test]
fn remote_fast_path_requires_a_resolved_host_for_local_copies() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let t2 = sdir.join("work/t2");
    let t3 = sdir.join("work/t3");
    let local_copies = ["scp a.txt b.txt", "rsync -a a.txt b.txt"];

    // Readonly and audit roles must not auto-allow a host-less local copy.
    for (role, area, label) in [
        ("actor-t3-c1", t3.clone(), "readonly"),
        ("actor-t2-c1", t2.clone(), "audit"),
    ] {
        let mut r_env = Env {
            vars: env.vars.clone(),
        };
        r_env.vars.insert("BACKLOT_ROLE".into(), role.into());
        for cmd in local_copies {
            let out = invoke_pi(&["pi"], &r_env, &area, &bash_payload(&area, cmd));
            assert_verdict(&out, "deny", true, &format!("{label} {role}: {cmd}"));
        }
    }

    // A writable actor's local copy reaches at least an interactive ask.
    for cmd in local_copies {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, cmd));
        assert_verdict(&out, "ask", true, &format!("writable actor: {cmd}"));
    }

    // A real host still allows once granted, and stays denied before the grant.
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work_t1,
            &bash_payload(&work_t1, "ssh host-a uptime"),
        ),
        "deny",
        true,
        "ungranted host-a",
    );
    crate::store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: NewEvent::new(
                EventBy::role("user"),
                EventKind::PermitGranted {
                    id: "p-rem-t14".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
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
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work_t1,
            &bash_payload(&work_t1, "ssh host-a uptime"),
        ),
        "allow",
        false,
        "granted host-a",
    );

    // C-10: readonly, audit, and unverified roles must never auto-allow remote-only commands.
    assert_verdict(
        &invoke_pi(
            &["pi", "--readonly"],
            &env,
            &work_t1,
            &bash_payload(&work_t1, "ssh host-a uptime"),
        ),
        "deny",
        true,
        "readonly flag must not auto-allow granted remote",
    );
    let mut unverified_env = Env {
        vars: env.vars.clone(),
    };
    unverified_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-unknown".into());
    fs::create_dir_all(sdir.join("roles/actor-unknown")).unwrap();
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &unverified_env,
            &work_t1,
            &bash_payload(&work_t1, "ssh -V example.com"),
        ),
        "deny",
        true,
        "unverified role must not auto-allow remote-only",
    );

    // H-14: eff_cwd and cd tracking inside handle_pi_pre_tool deny state writes.
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &sdir,
            &bash_payload(&sdir, "echo forged > events.jsonl"),
        ),
        "deny",
        true,
        "eff_cwd at studio must deny events.jsonl write",
    );
    assert_verdict(
        &invoke_pi(
            &["pi"],
            &env,
            &work_t1,
            &bash_payload(
                &work_t1,
                &format!("cd {} && echo forged > events.jsonl", sdir.display()),
            ),
        ),
        "deny",
        true,
        "cd studio && echo forged > events.jsonl must deny",
    );
}

#[test]
fn p0_1_protocol_verbs_uv_pins_and_safe_git_env_auto_allow_on_pi() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[(
        "pytest-cov",
        "uv run --with lightgbm==4.7.0 --with scikit-learn==1.6.1 pytest --cov=finfake",
    )]);
    let t2 = sdir.join("work/t2");
    fs::create_dir_all(work_t1.join("tests")).unwrap();
    let own_studio = env.get("BACKLOT_STUDIO").unwrap().to_string();

    // Writable actor: routine backlot protocol verbs + own studio + uv_pins + GIT_OPTIONAL_LOCKS=0.
    for cmd in [
        "backlot progress \"phase 1 -> phase 2\"",
        "backlot deliver --report - <<'EOF'\n# Summary\nA -> B\nEOF",
        "backlot deliver --help",
        "backlot tell director --file \"$ROLE_SCRATCH_DIR/note.md\"",
        &format!("backlot status --studio {own_studio}"),
        "backlot design show --json",
        "uv run --with lightgbm==4.7.0 --with scikit-learn==1.6.1 pytest tests/test_a.py -q",
        "uv run --frozen --with lightgbm==4.7.0 pytest tests/test_a.py | tail -n 20",
        "GIT_OPTIONAL_LOCKS=0 git status",
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, cmd));
        assert_verdict(&out, "allow", false, cmd);
    }

    // Cross-studio, undeclared --with, and person-only verbs never auto-allow.
    for (cmd, want) in [
        ("backlot status --studio other", "ask"),
        (
            "uv run --with requests==2.32.0 pytest tests/test_a.py",
            "ask",
        ),
        ("backlot approve actor-t1-c1 allow", "deny"),
        ("backlot design sign", "deny"),
        ("backlot studio finish --reason done", "ask"),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, cmd));
        assert_verdict(&out, want, true, cmd);
    }

    // Readonly audit task (t2): verdict/progress/help/own-studio status allow; deliver/uv --with deny.
    let mut ro_env = Env {
        vars: env.vars.clone(),
    };
    ro_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    for cmd in [
        "backlot verdict --help",
        "backlot verdict --task t2 --verdict pass --report - <<'EOF'\nA -> B\nEOF",
        "backlot progress \"audit -> verdict\"",
        &format!("backlot status --studio {own_studio}"),
        "GIT_OPTIONAL_LOCKS=0 git status",
    ] {
        let out = invoke_pi(&["pi", "--readonly"], &ro_env, &t2, &bash_payload(&t2, cmd));
        assert_verdict(&out, "allow", false, &format!("readonly {cmd}"));
    }
    for cmd in [
        "backlot deliver --report -",
        "uv run --with lightgbm==4.7.0 pytest tests/test_a.py",
        "backlot status --studio other",
    ] {
        let out = invoke_pi(&["pi", "--readonly"], &ro_env, &t2, &bash_payload(&t2, cmd));
        assert_verdict(&out, "deny", true, &format!("readonly {cmd}"));
    }
}
