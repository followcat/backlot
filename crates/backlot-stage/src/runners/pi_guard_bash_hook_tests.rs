//! E2E tests for `node (pi-guard.js) -> sh (pi-hook.sh) -> backlot` plumbing:
//! `cwd` forwarding, read-only rule delegation vs fast paths (`backlot` heredoc),
//! and fail-closed checks on missing/failing/malformed/spoofed `backlot` output.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::ActorIdentity;

use super::pi::MODELS;
use super::pi_guard_tests::run_loaded_guard;
use super::{LaunchCtx, Prep, plan};
use crate::cli::Env;
use crate::hook::run_io_env;
use crate::test_support::TestDir;

fn write_pi_files(dir: &Path, wt: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let home = dir.join("home");
    let studio = dir.join("studio");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&studio).unwrap();
    let wt_s = wt.to_string_lossy().into_owned();
    let studio_s = studio.to_string_lossy().into_owned();
    let env = BTreeMap::from([("HOME".into(), home.to_string_lossy().into_owned())]);
    let actor = ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: MODELS[0].into(),
        effort: Some("high".into()),
        permission_profile: "worktree".into(),
    };
    let ctx = LaunchCtx {
        terminal: "bl-s-t1",
        cwd: &wt_s,
        prompt: None,
        resume: None,
        studio_dir: &studio_s,
        stage_env: &env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    };
    let Some(Prep::Pi(prep)) = plan(&actor, &ctx).unwrap().prep else {
        panic!("expected pi prep");
    };
    fs::create_dir_all(prep.hook.parent().unwrap()).unwrap();
    fs::write(&prep.hook, &prep.hook_content).unwrap();
    fs::set_permissions(&prep.hook, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&prep.guard, &prep.guard_content).unwrap();
    fs::write(&prep.signals, "").unwrap();
    (prep.hook, prep.guard, prep.signals)
}

fn minimal_bin_without_backlot(dir: &Path) -> PathBuf {
    let bin = dir.join("no-backlot-bin");
    fs::create_dir_all(&bin).unwrap();
    for tool in [
        "awk", "mkdir", "printf", "cat", "rm", "tr", "sed", "cut", "date", "head",
    ] {
        for base in ["/usr/bin", "/bin"] {
            let cand = Path::new(base).join(tool);
            if cand.exists() {
                let _ = symlink(&cand, bin.join(tool));
                break;
            }
        }
    }
    bin
}

fn write_backlot_stub(dir: &Path, name: &str, body: &str) -> PathBuf {
    let bin = dir.join(name);
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("backlot");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn call_bash(
    guard: &Path,
    dir: &Path,
    cwd: &Path,
    command: &str,
    path_env: &str,
) -> serde_json::Value {
    let driver = format!(
        "const res = h.tool_call({{ toolName: 'bash', input: {{ command: {command:?} }} }}, {{ cwd: {cwd:?} }});\nfs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ res }}));",
        cwd = cwd.to_string_lossy(),
    );
    let (_, out) = run_loaded_guard(dir, guard, &driver, &[("PATH", path_env)]);
    out["res"].clone()
}

#[test]
fn guard_hook_forwards_cwd_delegates_redirects_and_allows_exact_cancel_false() {
    let dir = TestDir::new("bl-pi-e2e-ok");
    let wt = dir.join("work");
    let sub = wt.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);

    let capture = dir.join("captured.txt");
    let stub_bin = write_backlot_stub(
        &dir,
        "stub-ok",
        &format!(
            "printf '%s\\n' \"$*\" > {cap:?}\ncat >> {cap:?}\nprintf '{{\"cancel\":false}}\\n'",
            cap = capture.to_string_lossy(),
        ),
    );
    let no_bl = minimal_bin_without_backlot(&dir);
    let path_env = format!("{}:{}", stub_bin.display(), no_bl.display());

    // `ls` is omitted from rule_allowed and delegates with forwarded `ctx.cwd`.
    let res = call_bash(&guard, &dir, &sub, "ls", &path_env);
    assert!(res.is_null(), "expected allow on valid stub output: {res}");
    let logged = fs::read_to_string(&capture).unwrap();
    assert!(logged.contains("hook pi --worktree "), "{logged}");
    assert!(
        logged.contains(&format!("\"cwd\":\"{}\"", sub.to_string_lossy())),
        "cwd must be forwarded: {logged}"
    );

    // `2>/dev/null` must delegate instead of false-denying in sh.
    let _ = fs::remove_file(&capture);
    let res_redir = call_bash(&guard, &dir, &wt, "ls 2>/dev/null", &path_env);
    assert!(
        res_redir.is_null(),
        "expected redirect command to delegate and allow: {res_redir}"
    );
    assert!(
        capture.exists(),
        "ls 2>/dev/null must invoke backlot stub rather than local sh deny"
    );
}

#[test]
fn guard_hook_denies_on_missing_failing_malformed_and_spoofed_backlot() {
    let dir = TestDir::new("bl-pi-e2e-deny");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);

    // 1. Missing backlot on PATH -> deny (must not fallback allow `ls`).
    let r_missing = call_bash(&guard, &dir, &wt, "ls", &no_bl.to_string_lossy());
    assert_eq!(r_missing["block"], true, "missing backlot: {r_missing}");

    // 2. Non-zero exit even with `{"cancel":false}` on stdout -> deny.
    let bin_rc1 = write_backlot_stub(&dir, "stub-rc1", "printf '{\"cancel\":false}\\n'\nexit 1");
    let p_rc1 = format!("{}:{}", bin_rc1.display(), no_bl.display());
    assert_eq!(call_bash(&guard, &dir, &wt, "ls", &p_rc1)["block"], true);

    // 3. Malformed / empty stdout with exit 0 -> deny.
    let bin_bad = write_backlot_stub(&dir, "stub-bad", "printf 'not-json\\n'");
    let p_bad = format!("{}:{}", bin_bad.display(), no_bl.display());
    assert_eq!(call_bash(&guard, &dir, &wt, "ls", &p_bad)["block"], true);

    // 4. Spoofed `errorMessage` containing `"cancel":false` -> deny!
    let bin_spoof = write_backlot_stub(
        &dir,
        "stub-spoof",
        "printf '{\"cancel\":true,\"errorMessage\":\"spoof \\\\\"cancel\\\\\":false\"}\\n'",
    );
    let p_spoof = format!("{}:{}", bin_spoof.display(), no_bl.display());
    let r_spoof = call_bash(&guard, &dir, &wt, "ls", &p_spoof);
    assert_eq!(r_spoof["block"], true, "spoof must stay blocked: {r_spoof}");
}

#[test]
fn guard_hook_preserves_backlot_heredocs_without_spawning_backlot_and_blocks_trailer() {
    let dir = TestDir::new("bl-pi-e2e-heredoc");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);
    let invoked = dir.join("stub-invoked");
    let bin_fail = write_backlot_stub(
        &dir,
        "stub-fail",
        &format!(
            "printf 'called\\n' > {}\nprintf '{{\"cancel\":true,\"errorMessage\":\"denied\"}}\\n'",
            invoked.to_string_lossy()
        ),
    );
    let p_fail = format!("{}:{}", bin_fail.display(), no_bl.display());

    let deliver_ok = "backlot deliver --report - <<'EOF'\n# Audit\nIt's clean.\nEOF";
    let ask_ok = "backlot ask <<'1EOF'   \nhello world\n1EOF\n";
    for ok_cmd in [deliver_ok, ask_ok] {
        let res = call_bash(&guard, &dir, &wt, ok_cmd, &p_fail);
        assert!(
            res.is_null(),
            "expected fast-path allow for {ok_cmd}: {res}"
        );
    }
    assert!(
        !invoked.exists(),
        "backlot fast-path heredoc must not shell out to `backlot hook pi`"
    );

    let ask_injected = "backlot ask <<'1EOF'\nhi\n1EOF\ncat /etc/passwd";
    let res_bad = call_bash(&guard, &dir, &wt, ask_injected, &p_fail);
    assert_eq!(
        res_bad["block"], true,
        "injected heredoc must block: {res_bad}"
    );
}

#[test]
fn guard_hook_fast_paths_trimmed_rules_and_denies_refused_leaks_without_spawning_backlot() {
    let dir = TestDir::new("bl-pi-e2e-fastpath");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join("a.txt"), "a\n").unwrap();
    fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);
    let invoked = dir.join("stub-invoked");
    let bin_fail = write_backlot_stub(
        &dir,
        "stub-fail",
        &format!(
            "printf 'called\\n' > {inv:?}\nprintf '{{\"cancel\":true,\"errorMessage\":\"unexpected spawn\"}}\\n'",
            inv = invoked.to_string_lossy(),
        ),
    );
    let p_fail = format!("{}:{}", bin_fail.display(), no_bl.display());

    for ok_cmd in ["git add a.txt && git commit -m \"msg\"", "  backlot status"] {
        let res = call_bash(&guard, &dir, &wt, ok_cmd, &p_fail);
        assert!(
            res.is_null(),
            "expected fast-path allow for `{ok_cmd}`: {res}"
        );
        assert!(
            !invoked.exists(),
            "fast-path `{ok_cmd}` must not spawn `backlot hook pi`"
        );
    }

    for deny_cmd in ["   ", "cat .env 2>/dev/null"] {
        let res = call_bash(&guard, &dir, &wt, deny_cmd, &p_fail);
        assert_eq!(
            res["block"], true,
            "expected local deny for `{deny_cmd}`: {res}"
        );
        assert!(
            !invoked.exists(),
            "local deny for `{deny_cmd}` must not spawn `backlot hook pi`"
        );
    }
}

#[test]
fn guard_hook_wire_payload_round_trips_through_run_io_env() {
    let dir = TestDir::new("bl-pi-e2e-wire");
    let wt = dir.join("work");
    let sub = wt.join("sub");
    let home = dir.join("decoy-home");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(sub.join("note.txt"), "ok\n").unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);

    let cap_args = dir.join("cap-args.txt");
    let cap_stdin = dir.join("cap-stdin.json");
    let stub_bin = write_backlot_stub(
        &dir,
        "stub-cap",
        &format!(
            "printf '%s\\n' \"$*\" > {args:?}\ncat > {stdin:?}\nprintf '{{\"cancel\":false}}\\n'",
            args = cap_args.to_string_lossy(),
            stdin = cap_stdin.to_string_lossy(),
        ),
    );
    let no_bl = minimal_bin_without_backlot(&dir);
    let path_env = format!("{}:{}", stub_bin.display(), no_bl.display());

    let mut env = Env::default();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());

    for (cmd, expected_cancel) in [("cat note.txt", false), ("ls /etc", true)] {
        let _ = fs::remove_file(&cap_args);
        let _ = fs::remove_file(&cap_stdin);
        let res = call_bash(&guard, &dir, &sub, cmd, &path_env);
        assert!(res.is_null(), "stub returns allow for `{cmd}`: {res}");
        let raw_args = fs::read_to_string(&cap_args).unwrap();
        let mut words = raw_args.split_whitespace();
        assert_eq!(words.next(), Some("hook"));
        let hook_args: Vec<String> = words.map(str::to_string).collect();
        let stdin_bytes = fs::read(&cap_stdin).unwrap();

        let mut inp = stdin_bytes.as_slice();
        let mut out = Vec::new();
        let code = run_io_env(
            &hook_args,
            &env,
            &sub,
            Duration::from_millis(1500),
            &mut inp,
            &mut out,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        let text = String::from_utf8(out).unwrap();
        let val: serde_json::Value = serde_json::from_str(text.trim())
            .unwrap_or_else(|e| panic!("invalid JSON from hook for `{cmd}`: {e}: `{text}`"));
        assert_eq!(
            val["cancel"], expected_cancel,
            "wire round-trip mismatch for `{cmd}`: {val}"
        );
    }
}

#[test]
fn t18_pi_hook_allow_commands_drops_quotes_and_newlines() {
    use backlot_model::event::CheckDecl;
    let checks = vec![
        CheckDecl::new("fmt", "cargo fmt --check", 600),
        CheckDecl::new("quoted", "echo 'hi'", 600),
        CheckDecl::new("multiline", "cargo test\nrm -rf /", 600),
        CheckDecl::new("blank", "   ", 600),
    ];
    let allowed = super::pi_hook::allow_commands_for("actor-t1-c1", &checks, false);
    assert!(allowed.iter().any(|c| c == "cargo fmt --check"));
    assert!(!allowed.iter().any(|c| c.contains('\'') || c.contains('\n')));
    assert!(!allowed.iter().any(|c| c.trim().is_empty()));
}
