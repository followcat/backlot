//! Tests for `discover`: fake rollout trees and injected exec output —
//! nothing here spawns a real CLI.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::discover::{ExecCall, Look, find_session, real_exec, runner_version};
use crate::test_support::TestDir;
use crate::watch::discovery_floor_ms;

const CWD: &str = "/home/user/acme-shop";

/// A fake `~/.codex/sessions/<y>/<m>/<d>/rollout-<n>.jsonl` tree.
fn rollout(home: &Path, day: &str, name: &str, id: &str, cwd: &str) {
    let dir = home.join(".codex/sessions").join(day);
    fs::create_dir_all(&dir).unwrap();
    let first = format!("{{\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\"}}}}\n");
    fs::write(dir.join(name), first).unwrap();
}

fn tmp(tag: &str) -> TestDir {
    TestDir::new(&format!("bl-discover-{tag}"))
}

fn no_exec(_: &ExecCall) -> Result<String, String> {
    panic!("tests never spawn")
}

/// A rollout from this run, in the role's cwd, is the session.
#[test]
fn codex_finds_its_rollout() {
    let home = tmp("codex-ok");
    rollout(&home, "2026/11/09", "rollout-a.jsonl", "sess-1", CWD);
    let role_dir = Path::new("/rd");
    let taken = BTreeSet::new();
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &taken,
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("sess-1")
    );
}

/// The oldest matching rollout wins: a person's own codex session
/// opened later in the same folder — a newer day directory, a later
/// filename — can never take a role's id.
#[test]
fn codex_prefers_the_oldest_match() {
    let home = tmp("codex-oldest");
    // The role's file first, a person's later one second — the
    // names sort the same way they were made.
    rollout(&home, "2026/11/09", "rollout-a.jsonl", "sess-role", CWD);
    rollout(&home, "2026/11/09", "rollout-z.jsonl", "sess-person", CWD);
    rollout(&home, "2026/11/10", "rollout-b.jsonl", "sess-next-day", CWD);
    let role_dir = Path::new("/rd");
    let taken = BTreeSet::new();
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &taken,
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("sess-role"),
        "the earliest rollout in the folder is the role's own"
    );
    // With the role's id already claimed, the next-oldest serves.
    let taken = BTreeSet::from(["sess-role".to_string()]);
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &taken,
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("sess-person")
    );
}

/// A day directory older than the day before the role started is
/// never read — its files are not even opened.
#[test]
fn codex_skips_day_directories_before_the_role() {
    let home = tmp("codex-days");
    rollout(&home, "1970/01/01", "rollout-a.jsonl", "sess-ancient", CWD);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let role_dir = Path::new("/rd");
    // The file itself is fresh — only its day directory is stale.
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            now.saturating_sub(60_000),
            &BTreeSet::new(),
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None,
        "a day directory from before the role started is never read"
    );
}

/// The newest day is scanned first; a wrong cwd or an already
/// claimed id does not count, and a pre-start file never does.
#[test]
fn codex_rejects_the_wrong_files() {
    let home = tmp("codex-reject");
    // Wrong cwd on the newest day, the right one a day older.
    rollout(
        &home,
        "2026/11/10",
        "rollout-b.jsonl",
        "sess-new",
        "/elsewhere",
    );
    rollout(&home, "2026/11/09", "rollout-a.jsonl", "sess-old", CWD);
    let role_dir = Path::new("/rd");
    let taken = BTreeSet::new();
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &taken,
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("sess-old"),
        "the scan keeps going past a wrong-cwd file"
    );
    // An id another role claims is not this role's.
    let taken = BTreeSet::from(["sess-old".to_string()]);
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &taken,
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None
    );
    // A start far in the future makes every file pre-start.
    let far = u64::MAX;
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            far,
            &BTreeSet::new(),
            &Look {
                home: &home,
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None
    );
    // And a tree that is not there at all finds nothing.
    let empty = tmp("codex-empty");
    assert_eq!(
        find_session(
            "codex",
            &[],
            CWD,
            1,
            &BTreeSet::new(),
            &Look {
                home: &empty,
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None
    );
}

/// `devin list` runs in the role's cwd; the oldest entry active at
/// or after the role's start wins — a session a person opened later
/// in the same folder cannot.
#[test]
fn devin_finds_its_entry() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let exec = move |call: &ExecCall| {
        seen.lock()
            .unwrap()
            .push((call.argv.clone(), call.cwd.clone()));
        Ok(r#"[
            {"id": "dev-old", "last_activity_at": 90},
            {"id": "dev-person", "last_activity_at": 140},
            {"id": "dev-taken", "last_activity_at": 150},
            {"id": "dev-new", "last_activity_at": 120}
        ]"#
        .to_string())
    };
    let role_dir = Path::new("/rd");
    let taken = BTreeSet::from(["dev-taken".to_string()]);
    // Role started at 100s: dev-old is pre-start, dev-taken is
    // claimed, dev-person came later — dev-new is the role's own.
    assert_eq!(
        find_session(
            "devin",
            &[],
            CWD,
            100_000,
            &taken,
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &exec
        )
        .as_deref(),
        Some("dev-new")
    );
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls[0].0,
        ["devin", "list", "--format", "json"]
            .map(String::from)
            .to_vec()
    );
    assert_eq!(calls[0].1, CWD);
}

/// A failing or malformed `devin list` finds nothing.
#[test]
fn devin_failures_find_nothing() {
    let role_dir = Path::new("/rd");
    let failing = |_: &ExecCall| Err("no devin".to_string());
    assert_eq!(
        find_session(
            "devin",
            &[],
            CWD,
            1,
            &BTreeSet::new(),
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &failing
        ),
        None
    );
    let garbage = |_: &ExecCall| Ok("not json".to_string());
    assert_eq!(
        find_session(
            "devin",
            &[],
            CWD,
            1,
            &BTreeSet::new(),
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &garbage
        ),
        None
    );
}

/// A fake `<role>/cursor/config/chats/<hash>/<uuid>/meta.json`
/// tree, as `session_at` reads it.
fn cursor_chat(role_dir: &Path, hash: &str, uuid: &str, created_ms: u64, cwd: &str) {
    let dir = role_dir.join("cursor/config/chats").join(hash).join(uuid);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("meta.json"),
        format!("{{\"createdAtMs\":{created_ms},\"cwd\":\"{cwd}\"}}"),
    )
    .unwrap();
}

/// A cursor role's chat under its own isolated config tree is the
/// session — at or after the role's start, in the role's cwd and
/// not already claimed. An older chat, a different cwd and a taken
/// id are never it.
#[test]
fn cursor_finds_its_chat() {
    let home = tmp("cursor-home");
    let role_dir = tmp("cursor-rd");
    let (u1, u2) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    );
    cursor_chat(&role_dir, "hash-a", u1, 100, CWD);
    cursor_chat(&role_dir, "hash-b", u2, 200, CWD);
    let find = |taken: &BTreeSet<String>, started: u64| {
        find_session(
            "cursor",
            &[],
            CWD,
            started,
            taken,
            &Look {
                home: &home,
                role_dir: &role_dir,
                pid: None,
            },
            &no_exec,
        )
    };
    // The newest matching chat is the session.
    assert_eq!(find(&BTreeSet::new(), 1).as_deref(), Some(u2));
    // Claimed already: the older one serves.
    assert_eq!(
        find(&BTreeSet::from([u2.to_string()]), 1).as_deref(),
        Some(u1)
    );
    // Both from before the role's start: nothing.
    assert_eq!(find(&BTreeSet::new(), 300), None);
    // A chat in a different cwd is never the role's.
    cursor_chat(
        &role_dir,
        "hash-c",
        "33333333-3333-4333-8333-333333333333",
        400,
        "/home/user/other",
    );
    assert_eq!(find(&BTreeSet::new(), 1).as_deref(), Some(u2));
}

/// A cursor chat can be written after its terminal exists but before
/// the stage appends `role.started`; discovery still finds it from
/// the terminal's creation floor, while the ledger time alone rejects it.
#[test]
fn cursor_chat_written_before_role_started_uses_the_terminal_floor() {
    let home = tmp("cursor-race-home");
    let role_dir = tmp("cursor-race-rd");
    let uuid = "11111111-2222-4333-8333-555555555555";
    let old = "00000000-1111-4111-8111-111111111111";
    cursor_chat(&role_dir, "hash-old", old, 50, CWD);
    cursor_chat(&role_dir, "hash-a", uuid, 200, CWD);
    let find = |started: u64, taken: &BTreeSet<String>| {
        find_session(
            "cursor",
            &[],
            CWD,
            started,
            taken,
            &Look {
                home: &home,
                role_dir: &role_dir,
                pid: None,
            },
            &no_exec,
        )
    };
    let floor = discovery_floor_ms("cursor", 300, 100);
    assert_eq!(find(300, &BTreeSet::new()), None);
    assert_eq!(find(floor, &BTreeSet::new()).as_deref(), Some(uuid));
    assert_eq!(find(floor, &BTreeSet::from([uuid.to_string()])), None);
    assert_eq!(discovery_floor_ms("cursor", 300, 0), 300);
    assert_eq!(discovery_floor_ms("codex", 300, 100), 300);
}

/// A fake `~/.commandcode/projects/<slug>/<uuid>.jsonl` whose first
/// line is the session record, as `session_at` reads it.
fn cmd_transcript(home: &Path, slug_dir: &str, uuid: &str, cwd: &str) {
    let dir = home.join(".commandcode/projects").join(slug_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{uuid}.jsonl")),
        format!("{{\"type\":\"session\",\"version\":3,\"id\":\"{uuid}\",\"cwd\":\"{cwd}\"}}\n"),
    )
    .unwrap();
}

/// A cmd role's transcript lives under the user's HOME (cmd has no
/// per-role state tree): the newest uuid `.jsonl` at or after the
/// role's start whose line 1 names the cwd is the session. A
/// resumed role's id reads back off its argv instead.
#[test]
fn cmd_finds_its_transcript() {
    let home = tmp("cmd-home");
    let role_dir = tmp("cmd-rd");
    let (u1, u2) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    );
    cmd_transcript(&home, "home-user-acme-shop", u1, CWD);
    cmd_transcript(&home, "home-user-acme-shop", u2, CWD);
    let find = |taken: &BTreeSet<String>| {
        find_session(
            "cmd",
            &[],
            CWD,
            1,
            taken,
            &Look {
                home: &home,
                role_dir: &role_dir,
                pid: None,
            },
            &no_exec,
        )
    };
    let found = find(&BTreeSet::new());
    assert!(found.as_deref() == Some(u1) || found.as_deref() == Some(u2));
    // Both taken: nothing; one taken: the other serves.
    assert_eq!(
        find(&BTreeSet::from([u1.to_string(), u2.to_string()])),
        None
    );
    // A resumed role's `-r <id>` reads off argv — taken or not,
    // argv wins only when the id is free.
    let argv = vec!["cmd".into(), "-r".into(), "sess-9".into()];
    assert_eq!(
        find_session(
            "cmd",
            &argv,
            CWD,
            1,
            &BTreeSet::new(),
            &Look {
                home: &home,
                role_dir: &role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("sess-9")
    );
}

/// A fake `~/.cline/data/sessions/<id>/<id>.json` manifest.
fn cline_manifest(home: &Path, id: &str, cwd: &str, pid: u32) {
    let dir = home.join(".cline/data/sessions").join(id);
    fs::create_dir_all(&dir).unwrap();
    let v = serde_json::json!({
        "version": 1, "session_id": id, "source": "cli", "pid": pid,
        "cwd": cwd, "workspace_root": cwd, "interactive": true,
    });
    fs::write(dir.join(format!("{id}.json")), v.to_string()).unwrap();
}

/// A cline role's manifest lives under the user's HOME (its login
/// and store are shared, no per-role tree): the session whose cwd is
/// the role's is the one, and a resumed role's `--id` reads off argv
/// first. The pid filter needs a real process tree, so the fixture
/// names no owner pid — the fixture-level `session_at` tests cover
/// the pid.
#[test]
fn cline_finds_its_manifest() {
    let home = tmp("cline-home");
    let role_dir = tmp("cline-rd");
    let mine = "1794894104593_rurer";
    let other = "1794894104594_other";
    cline_manifest(&home, mine, CWD, 4242);
    cline_manifest(&home, other, "/home/user/other-repo", 4243);
    let look = Look {
        home: &home,
        role_dir: &role_dir,
        pid: None,
    };
    assert_eq!(
        find_session("cline", &[], CWD, 1, &BTreeSet::new(), &look, &no_exec).as_deref(),
        Some(mine)
    );
    // A claimed id is skipped; the other folder's manifest is never
    // the role's, so nothing is left.
    assert_eq!(
        find_session(
            "cline",
            &[],
            CWD,
            1,
            &BTreeSet::from([mine.to_string()]),
            &look,
            &no_exec
        ),
        None
    );
    // A resumed role's id sits in its own argv.
    let argv = vec![
        "cline".to_string(),
        "-i".to_string(),
        "--yolo".to_string(),
        "--id".to_string(),
        mine.to_string(),
    ];
    assert_eq!(
        find_session("cline", &argv, CWD, 1, &BTreeSet::new(), &look, &no_exec).as_deref(),
        Some(mine)
    );
}

/// Chosen ids read back off argv respect `taken`; runners that
/// do not choose give nothing here.
#[test]
fn chosen_ids_come_off_argv() {
    let argv = vec![
        "claude".to_string(),
        "--session-id".to_string(),
        "uuid-1".to_string(),
    ];
    let role_dir = Path::new("/rd");
    let taken = BTreeSet::new();
    assert_eq!(
        find_session(
            "claude",
            &argv,
            CWD,
            0,
            &taken,
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &no_exec
        )
        .as_deref(),
        Some("uuid-1")
    );
    let taken = BTreeSet::from(["uuid-1".to_string()]);
    assert_eq!(
        find_session(
            "claude",
            &argv,
            CWD,
            0,
            &taken,
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None
    );
    assert_eq!(
        find_session(
            "fake",
            &argv,
            CWD,
            0,
            &BTreeSet::new(),
            &Look {
                home: Path::new("/h"),
                role_dir,
                pid: None,
            },
            &no_exec
        ),
        None
    );
}

/// `real_exec` is the one place a command really spawns: output
/// bigger than a pipe holds must still come back whole — a child
/// that fills its stdout would otherwise deadlock against a reader
/// that only starts after exit.
#[cfg(unix)]
#[test]
fn real_exec_drains_a_full_pipe() {
    use std::time::Duration;
    let dir = tmp("exec-pipe");
    let big = dir.join("big.txt");
    fs::write(&big, "x".repeat(200_000)).unwrap();
    let call = ExecCall {
        argv: vec!["cat".into(), big.to_string_lossy().into_owned()],
        cwd: ".".into(),
        timeout: Duration::from_secs(10),
    };
    let out = real_exec(&call).unwrap();
    assert_eq!(out.len(), 200_000, "the whole file came back");
}

/// A grandchild that keeps the pipe open must not hang the join:
/// the child's own exit is the end, the reader gets a short grace
/// for what is already written, and the call returns it — a runner
/// that backgrounds a service would otherwise stop the stage loop.
#[cfg(unix)]
#[test]
fn real_exec_returns_despite_a_pipe_holding_grandchild() {
    use std::time::{Duration, Instant};
    let call = ExecCall {
        // `sleep 30` inherits stdout and holds it long past `echo`.
        argv: vec!["sh".into(), "-c".into(), "sleep 30 & echo hi".into()],
        cwd: ".".into(),
        timeout: Duration::from_secs(10),
    };
    let started = Instant::now();
    let out = real_exec(&call).unwrap();
    assert_eq!(out.trim(), "hi");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?} — the grandchild's pipe held the join",
        started.elapsed()
    );
}

/// The timeout path never joins either: a killed child whose
/// grandchild keeps the pipe returns its error at once.
#[cfg(unix)]
#[test]
fn real_exec_timeout_returns_without_the_reader() {
    use std::time::{Duration, Instant};
    let call = ExecCall {
        argv: vec!["sh".into(), "-c".into(), "sleep 30 & sleep 30".into()],
        cwd: ".".into(),
        timeout: Duration::from_millis(200),
    };
    let started = Instant::now();
    let err = real_exec(&call).unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?} — the kill path waited on the reader",
        started.elapsed()
    );
}

/// The version probe takes the first line; failure and empty
/// output leave it unset.
#[test]
fn version_is_the_first_line_or_nothing() {
    let exec = |call: &ExecCall| {
        assert_eq!(call.argv, ["devin".to_string(), "--version".to_string()]);
        Ok("devin 3000.12.32\nmore\n".to_string())
    };
    assert_eq!(
        runner_version(&exec, "devin").as_deref(),
        Some("devin 3000.12.32")
    );
    let failing = |_: &ExecCall| Err("gone".to_string());
    assert_eq!(runner_version(&failing, "gone"), None);
    let empty = |_: &ExecCall| Ok("\n".to_string());
    assert_eq!(runner_version(&empty, "quiet"), None);
}

/// S11d: the probe runs on the program the launch plan uses —
/// `cursor` launches `cursor-agent`, and `cursor --version` would
/// answer the IDE launcher's version (3.21.16 in S11c); `claude`
/// still launches `claude`.
#[test]
fn version_asks_the_launch_program() {
    use backlot_model::ActorIdentity;
    use std::collections::BTreeMap;

    use crate::runners::{LaunchCtx, plan};

    let env = BTreeMap::new();
    let ctx = LaunchCtx {
        terminal: "bl-s-t1",
        cwd: "/home/user/acme-shop",
        prompt: None,
        resume: None,
        studio_dir: "/home/user/state/studios/acme-shop",
        stage_env: &env,
        role: "producer",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    };
    let ident = |runner: &str| ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    };
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let exec = move |call: &ExecCall| {
        seen.lock().unwrap().push(call.argv.clone());
        Ok("v 1.0\n".to_string())
    };
    for (runner, program) in [("cursor", "cursor-agent"), ("claude", "claude")] {
        let launch = plan(&ident(runner), &ctx).unwrap();
        assert_eq!(launch.argv[0], program, "{runner}");
        assert_eq!(
            runner_version(&exec, &launch.argv[0]).as_deref(),
            Some("v 1.0")
        );
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ["cursor-agent", "--version"].map(String::from).to_vec(),
            ["claude", "--version"].map(String::from).to_vec(),
        ]
    );
}
