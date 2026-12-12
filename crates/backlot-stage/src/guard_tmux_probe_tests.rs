//! Measured probe for C2B-07 on this machine: a role client that reaches a
//! `tmux` server started without role markers can run a shell command whose
//! process has neither the role environment nor a role ancestor, so the
//! process gate cannot see it.
//!
//! Scratch-only by construction: the server owns an explicit socket under a
//! temporary directory, starts from a cleared environment and is killed at
//! the end. No host, XDG or `hc` session is touched, and the probe never
//! attaches to a pre-existing server.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use backlot_model::event::ActorIdentity;

use crate::act::role_env;
use crate::proc_guard::{find_role_ancestor, real_proc_entry};
use crate::reconcile::{RoleKind, Start};
use crate::test_support::TestDir;

fn have(program: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {program}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A role the stage would launch, so the probe uses the product's own
/// environment helper instead of naming role markers itself.
fn probe_role() -> Start {
    Start {
        role: "actor-t1-c1".into(),
        kind: RoleKind::Actor,
        task: Some("t1".into()),
        terminal: "bl-acme-shop-t1".into(),
        actor: ActorIdentity {
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: None,
            permission_profile: "standard".into(),
        },
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

/// A payload that records its own PID after its child exists and then lives
/// long enough to be inspected, exactly as a `backlot card apply` would.
fn payload(dir: &TestDir) -> (PathBuf, PathBuf) {
    let pid_file = dir.join("payload.pid");
    let script = dir.join("payload.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 60 &\nprintf %s \"$!\" > '{}'\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    (script, pid_file)
}

fn wait_for_pid(path: &Path) -> Option<u32> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            return Some(pid);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn run(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn clean_scratch(cmd: &mut Command, dir: &TestDir) {
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("PATH", "/usr/bin:/bin");
}

fn kill_server(dir: &TestDir, socket: &Path) {
    let mut cmd = Command::new("tmux");
    cmd.args(["-S", socket.to_str().unwrap(), "kill-server"]);
    clean_scratch(&mut cmd, dir);
    let _ = cmd.status();
}

#[test]
fn run_shell_on_a_person_started_server_escapes_the_role_gate() {
    if !have("tmux") {
        eprintln!("skipping: tmux is not installed");
        return;
    }
    let dir = TestDir::new("bl-tmux-probe");
    let socket = dir.join("server.sock");
    let (script, pid_file) = payload(&dir);

    // The person's server: a cleared environment, so no role marker is in
    // its own tree and the client's role environment never reaches it.
    let mut person = Command::new("tmux");
    person.args(["-S", socket.to_str().unwrap(), "new", "-d", "sleep 300"]);
    clean_scratch(&mut person, &dir);
    if !run(&mut person) {
        eprintln!("skipping: cannot start a scratch tmux server");
        return;
    }

    let role_env = role_env(
        "acme-shop",
        &probe_role(),
        dir.to_str().unwrap(),
        "/usr/bin",
        "/usr/bin",
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let mut role = Command::new("tmux");
    role.args([
        "-S",
        socket.to_str().unwrap(),
        "run-shell",
        "-b",
        script.to_str().unwrap(),
    ]);
    role.env_clear().envs(role_env);
    let started = run(&mut role);

    let pid = wait_for_pid(&pid_file);
    let gate_seen = pid.map(|p| find_role_ancestor(p, &real_proc_entry).is_some());
    if let Some(pid) = pid {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
    }
    kill_server(&dir, &socket);

    assert!(started, "the role's run-shell client reached the server");
    let gate_seen = gate_seen.expect("the run-shell payload started and wrote its PID");
    assert!(
        !gate_seen,
        "a run-shell payload on the person's server carries neither the role environment nor a role ancestor"
    );
}
