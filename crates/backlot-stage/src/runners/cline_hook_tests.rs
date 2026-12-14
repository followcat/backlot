//! The generated hook, run for real: `sh` reads a tool call's JSON on
//! stdin and answers with cline's verdict object. Each test also reads
//! the signals file the decision appended to.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use super::cline_hook::{MESSAGE, Spec, TARGET_CAP, script};
use crate::test_support::TestDir;

const WORKTREE: &str = "/home/user/acme-shop/work";

pub(super) fn tmp(tag: &str) -> TestDir {
    TestDir::new(&format!("bl-cline-hook-{tag}"))
}

fn rules() -> Vec<String> {
    [
        "backlot",
        "git status",
        "git diff",
        "git commit",
        "git add",
        "cargo test",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// One tool call, encoded by a real JSON encoder — the hook must read
/// what the agent will actually see on the wire, escapes included.
pub(super) fn call(name: &str, input: serde_json::Value) -> String {
    serde_json::json!({"tool_call": {"name": name, "input": input}}).to_string()
}

pub(super) fn commands_of(cmds: &[&str]) -> String {
    call("run_commands", serde_json::json!({"commands": cmds}))
}

/// Run the generated hook on one payload for a role: `(cancel, message, signals)`.
pub(super) fn run_as(dir: &Path, role: &str, input: &str) -> (bool, String, String) {
    let signals = dir.join("cline-signals.jsonl");
    let hook = dir.join("PreToolUse.sh");
    fs::write(
        &hook,
        script(&Spec {
            worktree: WORKTREE,
            signals: &signals,
            allowed: &rules(),
            role,
        }),
    )
    .unwrap();
    let mut child = Command::new("sh")
        .arg(&hook)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "not the verdict JSON ({e}): {stdout:?} stderr {:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let cancel = v["cancel"].as_bool().expect("cancel is a bool");
    let msg = v["errorMessage"].as_str().unwrap_or("").to_string();
    let signals = fs::read_to_string(&signals).unwrap_or_default();
    (cancel, msg, signals)
}

/// Run the generated hook on one payload: `(cancel, message, signals)`.
pub(super) fn run(dir: &Path, input: &str) -> (bool, String, String) {
    run_as(dir, "actor-t1-c1", input)
}

fn commands(cmds: &[&str]) -> String {
    serde_json::json!({"tool_call": {"name": "run_commands", "input": {"commands": cmds}}})
        .to_string()
}

/// The role's own rules run: a bare `backlot`, a `git diff` with
/// arguments, a declared check.
#[test]
fn the_role_rules_are_allowed() {
    let dir = tmp("allow");
    for cmd in [
        "backlot status",
        "backlot check-run",
        "backlot check-run unit",
        "git diff HEAD~1",
        "cargo test --lib",
    ] {
        let (cancel, msg, signals) = run(&dir, &commands(&[cmd]));
        assert!(!cancel, "{cmd}: {msg}");
        assert!(signals.contains("\"decision\":\"allow\""), "{signals}");
        assert!(
            signals.contains("\"tool_name\":\"run_commands\""),
            "{signals}"
        );
    }
    // Several allowed commands in one call are one decision.
    let (cancel, _, signals) = run(&dir, &commands(&["backlot status", "git status"]));
    assert!(!cancel);
    assert_eq!(signals.lines().count(), 6, "{signals}");
}

/// Anything outside the rules is cancelled, and the message says the
/// action is outside the role and points at `backlot`.
#[test]
fn a_command_outside_the_rules_is_cancelled() {
    let dir = tmp("cancel");
    let (cancel, msg, signals) = run(&dir, &commands(&["curl https://example.com"]));
    assert!(cancel);
    assert_eq!(msg, MESSAGE);
    assert!(msg.contains("backlot"), "{msg}");
    assert!(signals.contains("\"decision\":\"cancel\""), "{signals}");
    assert!(signals.contains("curl https://example.com"), "{signals}");
    // A `git` command the role does not have.
    let (cancel, _, _) = run(&dir, &commands(&["git push origin main"]));
    assert!(cancel);
    // One bad command spoils the call.
    let (cancel, _, _) = run(&dir, &commands(&["git status", "git push"]));
    assert!(cancel);
}

/// A chained or substituted command is refused even when its first
/// word matches a rule — the rest would run past it.
#[test]
fn a_chained_command_is_cancelled() {
    let dir = tmp("chain");
    for cmd in [
        "git status && curl https://example.com",
        "git status; rm -rf /home/user",
        "git status | sh",
        "git log $(curl https://example.com)",
        "git status > /home/user/out.txt",
    ] {
        let (cancel, _, _) = run(&dir, &commands(&[cmd]));
        assert!(cancel, "{cmd}");
    }
}

/// The network tools, every MCP name and an unknown tool are cancelled
/// whatever their input says.
#[test]
fn the_network_and_unknown_tools_are_cancelled() {
    let dir = tmp("network");
    for payload in [
        r#"{"tool_call":{"name":"web_search","input":{"query":"x"}}}"#,
        r#"{"tool_call":{"name":"fetch_web_content","input":{"url":"https://example.com"}}}"#,
        r#"{"tool_call":{"name":"composio_search_tools","input":{}}}"#,
        r#"{"tool_call":{"name":"composio_multi_execute_tool","input":{}}}"#,
        r#"{"tool_call":{"name":"github__create_issue","input":{}}}"#,
        r#"{"tool_call":{"name":"ask_question","input":{}}}"#,
        r#"{"tool_call":{"name":"skills","input":{}}}"#,
        "not json at all",
    ] {
        let (cancel, msg, _) = run(&dir, payload);
        assert!(cancel, "{payload}");
        assert_eq!(msg, MESSAGE);
    }
    // A search is a read: allowed.
    let (cancel, _, signals) = run(
        &dir,
        r#"{"tool_call":{"name":"search_codebase","input":{"query":"fn main"}}}"#,
    );
    assert!(!cancel, "{signals}");
}

/// Reads stay inside the role's reach: a secret path is cancelled, an
/// ordinary file under the work area or the studio is not.
#[test]
fn a_secret_read_is_cancelled() {
    let dir = tmp("read");
    let read = |paths: &[&str]| {
        serde_json::json!({"tool_call": {"name": "read_files", "input": {
            "files": paths.iter().map(|p| serde_json::json!({"path": p})).collect::<Vec<_>>()
        }}})
        .to_string()
    };
    for path in [
        "/home/alice/.ssh/id_rsa",
        "/home/alice/.aws/credentials",
        "/home/alice/.netrc",
        "/home/alice/.git-credentials",
        "/home/alice/acme-shop/.env",
        "/home/alice/.cline/data/settings/cline_mcp_settings.json",
    ] {
        let (cancel, _, signals) = run(&dir, &read(&[path]));
        assert!(cancel, "{path}: {signals}");
    }
    for path in [
        "/home/user/acme-shop/work/src/main.rs",
        "/home/user/state/studios/acme-shop/req/1-req.md",
        "src/lib.rs",
    ] {
        let (cancel, _, signals) = run(&dir, &read(&[path]));
        assert!(!cancel, "{path}: {signals}");
    }
    // One secret among many spoils the call, and `..` never passes.
    assert!(run(&dir, &read(&["src/lib.rs", "/home/alice/.ssh/id_rsa"])).0);
    assert!(run(&dir, &read(&["../../alice/.ssh/id_rsa"])).0);
}

/// Edits land only inside the role's work area: an absolute path
/// elsewhere, a `..` escape and the stage's own `.cline/` are
/// cancelled, a file in the worktree is not.
#[test]
fn a_write_outside_the_worktree_is_cancelled() {
    let dir = tmp("write");
    let edit = |path: &str| {
        serde_json::json!({"tool_call": {"name": "editor", "input": {
            "path": path, "new_text": "hello", "old_text": "hi"
        }}})
        .to_string()
    };
    let outside = "/home/user/other-repo/src/main.rs";
    let (cancel, _, signals) = run(&dir, &edit(outside));
    assert!(cancel, "{signals}");
    assert!(signals.contains(outside), "the path is recorded: {signals}");
    for bad in [
        "/home/alice/acme-shop/work/../secret.txt",
        "/home/user/acme-shop/work/.cline/hooks/PreToolUse.sh",
        "/home/user/acme-shop/work/.git/config",
        "../outside.txt",
    ] {
        assert!(run(&dir, &edit(bad)).0, "{bad}");
    }
    for good in ["/home/user/acme-shop/work/src/main.rs", "src/main.rs"] {
        let (cancel, _, signals) = run(&dir, &edit(good));
        assert!(!cancel, "{good}: {signals}");
    }
}

/// The role's own `roles/<role>/scratch` and `roles/<role>/tmp` take
/// edits; another role's scratch, the stage's guard files, secrets and
/// `..` escapes stay cancelled.
#[test]
fn the_roles_own_scratch_and_tmp_take_edits_only() {
    let dir = tmp("write-private");
    let scratch = dir.join("scratch");
    let role_tmp = dir.join("tmp");
    let other = dir.join("other-role/scratch");
    for d in [&scratch, &role_tmp, &other] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(scratch.join("pi-guard.js"), "").unwrap();
    let edit = |path: &Path| {
        serde_json::json!({"tool_call": {"name": "editor", "input": {
            "path": path.to_string_lossy(), "new_text": "hello", "old_text": "hi"
        }}})
        .to_string()
    };
    for good in [scratch.join("ad-1.md"), role_tmp.join("x")] {
        let (cancel, msg, signals) = run(&dir, &edit(&good));
        assert!(!cancel, "{}: {msg} {signals}", good.display());
    }
    for bad in [
        other.join("x"),
        scratch.join("pi-guard.js"),
        scratch.join(".env"),
        scratch.join("nested/../../pi-guard.js"),
        scratch.join("../pi-hook.sh"),
    ] {
        let (cancel, _, signals) = run(&dir, &edit(&bad));
        assert!(cancel, "{}: {signals}", bad.display());
    }
}

/// One line per decision, and never a byte of what an edit carries:
/// the signals file holds the tool and one bounded target only.
#[test]
fn the_signals_hold_no_file_contents() {
    let dir = tmp("signals");
    let payload = serde_json::json!({"tool_call": {"name": "editor", "input": {
        "path": "/home/user/acme-shop/work/src/main.rs",
        "old_text": "OLD-CONTENT-MARKER",
        "new_text": "NEW-CONTENT-MARKER"
    }}})
    .to_string();
    let (cancel, _, signals) = run(&dir, &payload);
    assert!(!cancel, "{signals}");
    assert!(!signals.contains("OLD-CONTENT-MARKER"), "{signals}");
    assert!(!signals.contains("NEW-CONTENT-MARKER"), "{signals}");
    let line: serde_json::Value = serde_json::from_str(signals.lines().next().unwrap()).unwrap();
    assert_eq!(line["decision"], "allow");
    assert_eq!(line["event"], "PreToolUse");
    assert_eq!(line["tool_name"], "editor");
    assert_eq!(
        line["tool_input"]["path"],
        "/home/user/acme-shop/work/src/main.rs"
    );
    assert!(line["ts_ms"].as_u64().is_some(), "{line}");
}

/// A `*` in a command reaches the rule test as a character: globbing
/// is off, so a pattern never expands against the worktree into other
/// words the rules were never asked about.
#[test]
fn a_glob_stays_a_character() {
    let dir = tmp("glob");
    // `backlot` is allowed with any arguments, `git status` too.
    for cmd in ["backlot tell producer --file *", "git status *.txt"] {
        let (cancel, _, signals) = run(&dir, &commands(&[cmd]));
        assert!(!cancel, "{cmd}: {signals}");
    }
    // And a glob cannot smuggle a second command in.
    let (cancel, _, _) = run(&dir, &commands(&["backlot * && rm -rf /home/user"]));
    assert!(cancel);
}

/// The recorded target is bounded: a long command is cut to
/// `TARGET_CAP` characters and the line stays valid JSON.
#[test]
fn the_recorded_target_is_bounded() {
    let dir = tmp("cap");
    let long = format!("backlot tell producer --file {}", "x".repeat(400));
    let (cancel, _, signals) = run(&dir, &commands(&[&long]));
    assert!(!cancel, "{signals}");
    let line: serde_json::Value = serde_json::from_str(signals.trim()).unwrap();
    let target = line["tool_input"]["command"].as_str().expect("a command");
    assert_eq!(target.chars().count(), TARGET_CAP, "{target}");
    assert!(target.starts_with("backlot tell producer"), "{target}");
}

/// A payload with no tool name at all is cancelled, and a missing
/// signals directory never stops the verdict from printing.
#[test]
fn a_nameless_call_is_cancelled() {
    let dir = tmp("nameless");
    let (cancel, msg, _) = run(&dir, "{}");
    assert!(cancel);
    assert_eq!(msg, MESSAGE);
    // The verdict still prints when the signals file cannot be
    // written.
    let empty = tmp("nosignals");
    let hook = empty.join("PreToolUse.sh");
    fs::write(
        &hook,
        script(&Spec {
            worktree: WORKTREE,
            signals: &empty.join("gone/deeper/signals.jsonl"),
            allowed: &rules(),
            role: "actor-t1-c1",
        }),
    )
    .unwrap();
    let out = Command::new("sh")
        .arg(&hook)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = {
        let mut child = out;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(commands(&["git status"]).as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("the verdict JSON prints anyway");
    assert_eq!(v["cancel"], false);
    assert!(
        out.stderr.is_empty(),
        "a hook never writes to stderr: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn cline_hook_blocks_self_approval_backlot_env_and_mutations() {
    let dir = tmp("self-approve");
    for cmd in [
        "BACKLOT_ROLE=user backlot status",
        "backlot status $BACKLOT_ROLE",
        "env -i backlot card apply c1",
        "env --ignore-environment backlot card apply c1",
        "backlot card apply c1",
        "backlot card cancel c1",
        "backlot --studio acme-shop card apply c1",
        "backlot perms revoke r1",
        "backlot permit revoke r1",
        "backlot approve --person actor-t1-c1 --decision allow",
    ] {
        let (cancel, _, _) = run_as(&dir, "actor-t1-c1", &commands(&[cmd]));
        assert!(cancel, "actor-t1-c1 must cancel `{cmd}`");
    }

    for role in ["writer", "hollywood"] {
        let (cancel, _, _) = run_as(
            &dir,
            role,
            &commands(&["backlot approve --person actor-t1-c1 --decision allow"]),
        );
        assert!(cancel, "{role} must cancel `backlot approve`");
    }

    // `director` is blocked on `--as` override or approving self, but allowed for an actor.
    for bad in [
        "backlot approve --as user --person actor-t1-c1 --decision allow",
        "backlot approve --person director --decision allow",
        "backlot card apply c1",
    ] {
        let (cancel, _, _) = run_as(&dir, "director", &commands(&[bad]));
        assert!(cancel, "director must cancel `{bad}`");
    }
    let (cancel, msg, _) = run_as(
        &dir,
        "director",
        &commands(&["backlot approve --person actor-t1-c1 --decision allow"]),
    );
    assert!(!cancel, "director approve actor-t1-c1 failed: {msg}");
}

/// The hook's own escape rules run before the role's allowed list: a
/// command ruled in (a declared check, or any `backlot` call) still
/// cannot name the queue/socket, detach, or control the server.
fn run_with_allowed(dir: &Path, allowed: &[&str], cmd: &str) -> bool {
    let signals = dir.join("escape-signals.jsonl");
    let hook = dir.join("PreToolUse-escape.sh");
    let allowed: Vec<String> = allowed.iter().map(|s| (*s).to_string()).collect();
    fs::write(
        &hook,
        script(&Spec {
            worktree: WORKTREE,
            signals: &signals,
            allowed: &allowed,
            role: "actor-t1-c1",
        }),
    )
    .unwrap();
    let mut child = Command::new("sh")
        .arg(&hook)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(commands_of(&[cmd]).as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let v: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
    v["cancel"].as_bool().unwrap()
}

#[test]
fn a_role_escape_is_cancelled_even_when_its_command_is_ruled_in() {
    let dir = tmp("escape");
    let allowed = [
        "backlot",
        "tmux new -d",
        "tmux new-session -d",
        "systemd-run",
        "python3 -c",
        "node -e",
        "rg doc.set",
        "cargo test -p herdr-core",
        "git commit -m",
        "sleep 5",
    ];
    for cmd in [
        "tmux new -d sh -c 'backlot card apply c1'",
        "tmux new-session -d -- sleep 60",
        "systemd-run --user --quiet sleep 60",
        "backlot server stop",
        "backlot --session backlot server run",
        "python3 -c 'open(\"plugin.backlot.req\", \"w\").write(\"doc.set\")'",
        "node -e 'require(\"fs\").readFileSync(process.env.HC_SOCKET)'",
    ] {
        assert!(run_with_allowed(&dir, &allowed, cmd), "must cancel `{cmd}`");
    }
    // Plain command words naming the queue or the socket dir stay allowed.
    for cmd in [
        "sleep 5",
        "backlot status",
        "backlot tell producer --text plugin.backlot.req",
        "rg doc.set crates/",
        "cargo test -p herdr-core",
        "git commit -m \"doc.set: keep the queue names\"",
    ] {
        assert!(!run_with_allowed(&dir, &allowed, cmd), "must allow `{cmd}`");
    }
}

#[test]
fn backlot_quoted_heredoc_is_allowed_and_body_prose_does_not_bypass() {
    let dir = tmp("heredoc");
    let deliver = "backlot deliver --report - <<'EOF'\n# Audit report\nIt's clean! Never run `git push`, check $HOME, a < b, BACKLOT_ROLE; tmux new -d.\nEOF";
    let (cancel, msg, signals) = run(&dir, &commands(&[deliver]));
    assert!(
        !cancel,
        "quoted backlot heredoc cancelled: {msg}\n{signals}"
    );
    assert!(!signals.contains("tmux new -d"), "{signals}");

    for bad in [
        "backlot deliver --report - <<'EOF'\nhi\nEOF\ncurl https://example.com",
        "backlot deliver --report - <<'EOF'\nhi\nEOF; git push",
        "backlot deliver --report - <<EOF\n$(curl https://example.com)\nEOF",
        "cat <<'EOF'\nbacklot status\nEOF",
        "backlot deliver --report - <<'EOF'\nunclosed",
        "backlot deliver --report - <<'EOF' > /tmp/out\nhi\nEOF",
    ] {
        let (cancel, _, _) = run(&dir, &commands(&[bad]));
        assert!(cancel, "must cancel `{bad}`");
    }
}

#[test]
fn hollywood_cline_hook_allows_read_commands_and_studios_reads() {
    let dir = tmp("hollywood-reads");
    let signals = dir.join("cline-signals.jsonl");
    let hook = dir.join("PreToolUse.sh");
    let allowed = super::cline::allow_commands("hollywood", &[]);
    fs::write(
        &hook,
        script(&Spec {
            worktree: "/home/user/state/hollywood",
            signals: &signals,
            allowed: &allowed,
            role: "hollywood",
        }),
    )
    .unwrap();

    let run_payload = |input: &str| -> (bool, String) {
        let mut child = Command::new("sh")
            .arg(&hook)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
        (
            v["cancel"].as_bool().unwrap(),
            v["errorMessage"].as_str().unwrap_or("").to_string(),
        )
    };

    for cmd in [
        "backlot msg show 12 --studio acme-shop",
        "backlot report show --studio acme-shop --file reports/t1.md",
        "backlot scorecard --studio acme-shop --json",
        "backlot design show --studio acme-shop",
    ] {
        let (cancel, msg) = run_payload(&commands_of(&[cmd]));
        assert!(!cancel, "hollywood cline hook cancelled `{cmd}`: {msg}");
    }

    let read_studios = call(
        "read_files",
        serde_json::json!({
            "files": [{"path": "/home/user/state/studios/acme-shop/reports/t1.md"}]
        }),
    );
    let (cancel, msg) = run_payload(&read_studios);
    assert!(
        !cancel,
        "hollywood cline hook cancelled studios read: {msg}"
    );
}

#[test]
fn cline_pre_tool_script_delegates_remote_transport_to_backlot() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tmp("remote-delegate");
    let fake_bin = dir.join("fake-bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let backlot_exe = fake_bin.join("backlot");
    let mode_file = dir.join("granted");

    // Fake `backlot hook --runner cline` returning cancel before grant and allow after.
    let script_body = format!(
        "#!/bin/sh\nif [ \"$1\" = hook ] && [ \"$2\" = --runner ] && [ \"$3\" = cline ]; then\n  if [ -f {} ]; then\n    printf '{{\"cancel\":false}}\\n'\n  else\n    printf '{{\"cancel\":true,\"errorMessage\":\"refused by backlot (remote connection): host-a approval requested\"}}\\n'\n  fi\n  exit 0\nfi\nexit 1\n",
        mode_file.display()
    );
    fs::write(&backlot_exe, script_body).unwrap();
    fs::set_permissions(&backlot_exe, fs::Permissions::from_mode(0o755)).unwrap();

    let signals = dir.join("cline-signals.jsonl");
    let hook = dir.join("PreToolUse.sh");
    fs::write(
        &hook,
        script(&Spec {
            worktree: WORKTREE,
            signals: &signals,
            allowed: &rules(),
            role: "actor-t1-c1",
        }),
    )
    .unwrap();

    let run_hook = |cmd: &str| -> (bool, String) {
        let mut child = Command::new("sh")
            .arg(&hook)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    fake_bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = commands_of(&[cmd]);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let v: serde_json::Value =
            serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
        (
            v["cancel"].as_bool().unwrap(),
            v["errorMessage"].as_str().unwrap_or("").to_string(),
        )
    };

    let (cancel_before, msg_before) = run_hook("sshpass -e ssh host-a uptime");
    assert!(cancel_before);
    assert!(msg_before.contains("host-a"), "{msg_before}");

    // Mixed non-remote unallowed command still fails closed without delegating.
    let (cancel_mix, _) = run_hook("ssh host-a uptime && curl https://example.com");
    assert!(cancel_mix);

    // Simulate granted host -> allowed.
    fs::write(&mode_file, "ok").unwrap();
    let (cancel_after, _) = run_hook("ssh host-a uptime");
    assert!(!cancel_after);
}

#[test]
fn relative_and_agent_dir_secrets_are_blocked() {
    let dir = tmp("rel-secrets");
    let read = |path: &str| {
        serde_json::json!({"tool_call": {"name": "read_files", "input": {
            "files": [{"path": path}]
        }}})
        .to_string()
    };
    let edit = |path: &str| {
        serde_json::json!({"tool_call": {"name": "editor", "input": {
            "path": path, "old_text": "a", "new_text": "b"
        }}})
        .to_string()
    };
    for bad in [
        ".ssh/config",
        "./.ssh/config",
        ".env",
        "./.env.local",
        ".git/config",
        "./.git/config",
        ".pi/agent/auth.json",
        "/home/alice/.pi/agent/models.json",
        "roles/actor-t1-c1/pi-agent/models.json",
        "/home/alice/.omp/agent/models.yml",
        "omp-agent/models.json",
        "pi-guard.js",
        "pi-hook.sh",
        "/proc/self/environ",
        "proc/thread-self/environ",
    ] {
        assert!(run(&dir, &read(bad)).0, "read should deny {bad}");
        assert!(run(&dir, &edit(bad)).0, "edit should deny {bad}");
    }
    assert!(
        run(&dir, &edit(".git/HEAD")).0,
        "edit should deny .git/HEAD"
    );
    // Worktree config/models.json is ordinary repo config, not an agent secret (Binding #38).
    for good in [
        "/home/user/acme-shop/work/config/models.json",
        "config/models.json",
    ] {
        assert!(!run(&dir, &read(good)).0, "read should allow {good}");
        assert!(!run(&dir, &edit(good)).0, "edit should allow {good}");
    }
    let rendered = script(&Spec {
        worktree: WORKTREE,
        signals: &dir.join("s.jsonl"),
        allowed: &rules(),
        role: "actor-t1-c1",
    });
    assert!(rendered.contains("\"$worktree\"/*)"));
}

#[test]
fn env_dump_and_agent_secret_commands_are_blocked() {
    let dir = tmp("env-dump");
    for cmd in [
        "env",
        "env -0",
        "/usr/bin/env git status",
        "printenv",
        "printenv PATH",
        "export",
        "export -p",
        "declare",
        "declare -g",
        "declare -p",
        "declare -x",
        "typeset",
        "typeset -g",
        "typeset -p",
        "typeset -x",
        "set",
        "compgen -e",
        "compgen -v",
        "compgen -A export",
        "compgen -Aexport",
        "compgen -Avariable",
        "git status && env",
        "git diff --no-index .env.local /dev/null",
        "git add pi-guard.js",
        "git add pi-hook.sh",
        "git add roles/actor-t1-c1/pi-agent/auth.json",
    ] {
        assert!(run(&dir, &commands(&[cmd])).0, "should block: {cmd}");
    }
    let hole3_allowed = [
        "env", "printenv", "export", "declare", "typeset", "set", "compgen",
    ];
    for cmd in [
        "env",
        "printenv",
        "export",
        "export -p",
        "declare",
        "declare -g",
        "typeset -g",
        "set",
        "compgen -A export",
        "compgen -Aexport",
        "compgen -Avariable",
    ] {
        assert!(
            run_with_allowed(&dir, &hole3_allowed, cmd),
            "hole3 should block even when ruled in: {cmd}"
        );
    }
    for ok in [
        "declare -g x=1",
        "declare -A map",
        "export X=1",
        "set -- a",
        "compgen -A alias",
    ] {
        assert!(
            !run_with_allowed(&dir, &hole3_allowed, ok),
            "hole3 should allow: {ok}"
        );
    }
    for ok in ["git status", "git diff config/models.json", "cargo test"] {
        assert!(!run(&dir, &commands(&[ok])).0, "should allow: {ok}");
    }
}

#[test]
fn cline_hook_blocks_hole3_past_all_common_value_flags() {
    let dir = tmp("hole3-common-flags");
    for flag_val in [
        "--studio acme-shop",
        "--as user",
        "--task t1",
        "--session s1",
        "--remote host-a",
        "--server host-a",
        "--via x",
    ] {
        for sub in [
            "approve --person actor-t1-c1 --decision allow",
            "card apply c1",
            "perms revoke r1",
            "server stop",
        ] {
            let cmd = format!("backlot {flag_val} {sub}");
            let (cancel, msg, _) = run_as(&dir, "actor-t1-c1", &commands(&[&cmd]));
            assert!(cancel, "actor-t1-c1 must cancel `{cmd}` (msg={msg})");
        }
    }
    for inter_cmd in [
        "backlot card --via x apply c1",
        "backlot card --server host-a cancel c1",
        "backlot perms --via x revoke r1",
        "backlot server --server host-a stop",
        "backlot --via x machine install",
        "backlot --server host-a studio member add alice",
    ] {
        let (cancel, msg, _) = run_as(&dir, "actor-t1-c1", &commands(&[inter_cmd]));
        assert!(cancel, "actor-t1-c1 must cancel `{inter_cmd}` (msg={msg})");
    }
    // Director still allowed past --server/--via unless overriding --as or self-approving.
    for ok in [
        "backlot --via x approve --person actor-t1-c1 --decision allow",
        "backlot --server host-a approve --person actor-t1-c1 --decision allow",
    ] {
        let (cancel, msg, _) = run_as(&dir, "director", &commands(&[ok]));
        assert!(!cancel, "director should allow `{ok}`: {msg}");
    }
    let (cancel, msg, _) = run_as(
        &dir,
        "director",
        &commands(&["backlot --via x approve --as user --person actor-t1-c1 --decision allow"]),
    );
    assert!(
        cancel,
        "director must block --as override past --via: {msg}"
    );
}

/// Producer and writer native `write`/`edit` reach only their own
/// `roles/<role>/{scratch,tmp}`; the host main repo is their worktree too,
/// so absolute and relative worktree paths are refused. Actors and the
/// director keep editing their own isolated worktree.
#[test]
fn producer_and_writer_edit_only_their_private_dirs() {
    let dir = tmp("fixed-role-writes");
    for sub in ["scratch", "tmp"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let edit = |path: &str| {
        serde_json::json!({"tool_call": {"name": "editor", "input": {
            "path": path, "new_text": "hello", "old_text": "hi"
        }}})
        .to_string()
    };

    for role in ["producer", "writer"] {
        for bad in [
            "/home/user/acme-shop/work/src/main.rs",
            "src/main.rs",
            "/home/user/acme-shop/work/../secret.txt",
            "../outside.txt",
        ] {
            let (cancel, _, signals) = run_as(&dir, role, &edit(bad));
            assert!(cancel, "{role}: {bad}: {signals}");
        }
        for good in [dir.join("scratch/ad-1.md"), dir.join("tmp/x")] {
            let (cancel, _, signals) = run_as(&dir, role, &edit(good.to_str().unwrap()));
            assert!(!cancel, "{role}: {}: {signals}", good.display());
        }
    }

    for role in ["actor-t1-c1", "director"] {
        for good in ["/home/user/acme-shop/work/src/main.rs", "src/main.rs"] {
            let (cancel, _, signals) = run_as(&dir, role, &edit(good));
            assert!(!cancel, "{role}: {good}: {signals}");
        }
    }
}

#[test]
fn h01_and_h12_hole3_blocks_hollywood_design_declare_plus_and_clustered_compgen() {
    let dir = tmp("hole3-batch5");
    for cmd in [
        "backlot hollywood switch",
        "backlot hollywood setup",
        "backlot design sign",
        "declare +x",
        "typeset +x",
        "declare +a",
        "declare +r",
        "declare +x FOO",
        "compgen -aAexport",
        "compgen -aAvariable",
        "compgen -aA export",
        "compgen -eAalias",
    ] {
        let (cancel, msg, _) = run_as(&dir, "actor-t1-c1", &commands(&[cmd]));
        assert!(cancel, "hole3 must cancel `{cmd}` (msg={msg})");
    }
}
