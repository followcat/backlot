//! Remembered grants land in each runner's measured native form.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use backlot_model::event::{PermitKind, PermitRecord, PermitScope};

use super::cline_hook::{Spec, script};
use super::{Launch, Prep, Session, apply_permits};
use crate::test_support::TestDir;

fn permit(kind: PermitKind, rule: &str) -> PermitRecord {
    PermitRecord {
        id: "p2".into(),
        scope: PermitScope::Role,
        role: Some("actor-alice".into()),
        kind,
        rule: rule.into(),
        outward: false,
        from: 1,
        runner: "fake".into(),
        seq: 2,
        ts_ms: 1,
        max_uses: None,
        retry_after_fix: false,
        evidence_run: false,
        uses_consumed: 0,
    }
}

fn pi_launch(readonly: bool, signals: PathBuf, hook_content: String) -> Launch {
    launch(Prep::Pi(super::pi::PiPrep {
        readonly,
        agent_dir: PathBuf::from("/tmp/pi-agent"),
        sessions_dir: PathBuf::from("/tmp/pi-sessions"),
        settings_content: "{}".into(),
        model: String::new(),
        compact_tokens: 0,
        signals,
        hook: PathBuf::from("/tmp/pi-hook.sh"),
        hook_content,
        guard: PathBuf::from("/tmp/pi-guard.js"),
        guard_content: String::new(),
        shared_home: Some(PathBuf::from("/home/user")),
    }))
}

fn launch(prep: Prep) -> Launch {
    Launch {
        argv: vec!["agent".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(prep),
    }
}

#[test]
fn apply_permits_writes_native_shell_and_edit_forms() {
    let permits = vec![
        permit(PermitKind::Shell, "git status"),
        permit(PermitKind::Edit, "/home/user/repo/src/a.rs"),
    ];

    let mut cursor = launch(Prep::Cursor(super::cursor::CursorPrep {
        root: PathBuf::from("/tmp/cursor"),
        project: "p".into(),
        allow: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        readonly: false,
        hooks: PathBuf::from("/tmp/work/.cursor/hooks.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
    }));
    apply_permits(&mut cursor, "cursor", &permits);
    let Prep::Cursor(p) = cursor.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.contains(&"Shell(git status)".to_string()));
    assert!(
        p.allow
            .contains(&"Write(/home/user/repo/src/a.rs)".to_string())
    );

    let mut cmd = launch(Prep::Cmd(super::cmd::CmdPrep {
        settings: PathBuf::from("/tmp/settings.json"),
        allow: Vec::new(),
        additional_dirs: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        readonly: false,
        default_mode: None,
    }));
    apply_permits(&mut cmd, "cmd", &permits);
    let Prep::Cmd(p) = cmd.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.contains(&"Shell(git status:*)".to_string()));

    let mut agy = launch(Prep::Agy(super::agy::AgyPrep {
        settings: PathBuf::from("/tmp/a.json"),
        hooks: PathBuf::from("/tmp/hooks.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        trusted_workspaces: Vec::new(),
        allow: Vec::new(),
        readonly: false,
    }));
    apply_permits(&mut agy, "agy", &permits);
    let Prep::Agy(p) = agy.prep.unwrap() else {
        panic!()
    };
    assert_eq!(p.allow, vec!["git status"]);

    let mut devin = launch(Prep::Devin(super::devin::DevinPrep {
        config: PathBuf::from("/tmp/config.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        allow: Vec::new(),
        readonly: false,
    }));
    apply_permits(&mut devin, "devin", &permits);
    let Prep::Devin(p) = devin.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.contains(&"Exec(git status)".to_string()));
}

#[test]
fn apply_permits_rewrites_claude_allowed_tools() {
    let permits = vec![
        permit(PermitKind::Shell, "git diff"),
        permit(PermitKind::Edit, "/home/user/repo/src/a.rs"),
    ];
    let mut claude = Launch {
        argv: vec!["claude".into(), "--allowedTools".into(), "Bash(ls)".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: None,
    };
    apply_permits(&mut claude, "claude", &permits);
    let tools = &claude.argv[2];
    assert!(tools.contains("Bash(git diff)"), "{tools}");
    assert!(tools.contains("Bash(git diff *)"), "{tools}");
    assert!(tools.contains("Edit(/home/user/repo/src/a.rs)"), "{tools}");
}

#[test]
fn exec_capable_rule_families_stay_ledger_only_and_devin_rules_are_cleaned() {
    for rule in ["find", "fd", "rg", "sort", "tar tzf", "sed -n"] {
        let permits = vec![permit(PermitKind::Shell, rule)];
        for runner in ["devin", "cmd", "cursor", "agy"] {
            let prep = match runner {
                "devin" => Prep::Devin(super::devin::DevinPrep {
                    config: PathBuf::from("/tmp/config.json"),
                    signals: PathBuf::from("/tmp/signals.jsonl"),
                    allow: Vec::new(),
                    readonly: false,
                }),
                "cmd" => Prep::Cmd(super::cmd::CmdPrep {
                    settings: PathBuf::from("/tmp/settings.json"),
                    allow: Vec::new(),
                    additional_dirs: Vec::new(),
                    global_mcp: PathBuf::from("/tmp/mcp.json"),
                    signals: PathBuf::from("/tmp/signals.jsonl"),
                    readonly: false,
                    default_mode: None,
                }),
                "cursor" => Prep::Cursor(super::cursor::CursorPrep {
                    root: PathBuf::from("/tmp/cursor"),
                    project: "p".into(),
                    allow: Vec::new(),
                    global_mcp: PathBuf::from("/tmp/mcp.json"),
                    readonly: false,
                    hooks: PathBuf::from("/tmp/work/.cursor/hooks.json"),
                    signals: PathBuf::from("/tmp/signals.jsonl"),
                }),
                _ => Prep::Agy(super::agy::AgyPrep {
                    settings: PathBuf::from("/tmp/a.json"),
                    hooks: PathBuf::from("/tmp/hooks.json"),
                    signals: PathBuf::from("/tmp/signals.jsonl"),
                    trusted_workspaces: Vec::new(),
                    allow: Vec::new(),
                    readonly: false,
                }),
            };
            let mut launch = launch(prep);
            apply_permits(&mut launch, runner, &permits);
            match launch.prep.unwrap() {
                Prep::Devin(p) => assert!(p.allow.is_empty(), "{runner} wrote {rule}"),
                Prep::Cmd(p) => assert!(p.allow.is_empty(), "{runner} wrote {rule}"),
                Prep::Cursor(p) => assert!(p.allow.is_empty(), "{runner} wrote {rule}"),
                Prep::Agy(p) => assert!(p.allow.is_empty(), "{runner} wrote {rule}"),
                _ => unreachable!(),
            }
        }
    }

    let permits = vec![permit(PermitKind::Shell, "cargo test *")];
    let mut devin = launch(Prep::Devin(super::devin::DevinPrep {
        config: PathBuf::from("/tmp/config.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        allow: Vec::new(),
        readonly: false,
    }));
    apply_permits(&mut devin, "devin", &permits);
    let Prep::Devin(p) = devin.prep.unwrap() else {
        panic!()
    };
    assert!(
        p.allow.is_empty(),
        "metacharacters reached Devin: {:?}",
        p.allow
    );
}

#[test]
fn apply_permits_writes_native_path_forms() {
    let permits = vec![permit(PermitKind::Path, "/home/user/checkout")];

    let mut cursor = launch(Prep::Cursor(super::cursor::CursorPrep {
        root: PathBuf::from("/tmp/cursor"),
        project: "p".into(),
        allow: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        readonly: false,
        hooks: PathBuf::from("/tmp/work/.cursor/hooks.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
    }));
    apply_permits(&mut cursor, "cursor", &permits);
    let Prep::Cursor(p) = cursor.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.contains(&"Write(/home/user/checkout)".to_string()));

    let mut cmd = launch(Prep::Cmd(super::cmd::CmdPrep {
        settings: PathBuf::from("/tmp/settings.json"),
        allow: Vec::new(),
        additional_dirs: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        readonly: false,
        default_mode: None,
    }));
    apply_permits(&mut cmd, "cmd", &permits);
    let Prep::Cmd(p) = cmd.prep.unwrap() else {
        panic!()
    };
    assert_eq!(p.additional_dirs, vec!["/home/user/checkout"]);
    assert!(
        cmd.argv
            .windows(2)
            .any(|w| w == ["--add-dir", "/home/user/checkout"])
    );

    let mut claude = Launch {
        argv: vec!["claude".into(), "--allowedTools".into(), "Bash(ls)".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: None,
    };
    apply_permits(&mut claude, "claude", &permits);
    assert!(claude.argv[2].contains("Edit(/home/user/checkout)"));

    let mut cline = launch(Prep::Cline(super::cline::ClinePrep {
        hook: PathBuf::from("/tmp/work/.cline/hooks/PreToolUse.sh"),
        hook_content: "case \"$path\" in \"$worktree\"/*) ;; *) deny ;; esac".into(),
        mcp: PathBuf::from("/tmp/mcp.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        cwd: PathBuf::from("/tmp/work"),
    }));
    apply_permits(&mut cline, "cline", &permits);
    let Prep::Cline(p) = cline.prep.unwrap() else {
        panic!()
    };
    assert!(
        p.hook_content
            .contains("'/home/user/checkout'|'/home/user/checkout'/*"),
        "{}",
        p.hook_content
    );

    let hook_stub = "case \"$path\" in \"$worktree\"/*) ;; *) deny ;; esac".to_string();
    let mut pi_wt = pi_launch(
        false,
        PathBuf::from("/tmp/signals.jsonl"),
        hook_stub.clone(),
    );
    apply_permits(&mut pi_wt, "pi", &permits);
    let Prep::Pi(p) = pi_wt.prep.unwrap() else {
        panic!()
    };
    assert!(
        p.hook_content
            .contains("'/home/user/checkout'|'/home/user/checkout'/*"),
        "{}",
        p.hook_content
    );

    let mut pi_ro = pi_launch(true, PathBuf::from("/tmp/signals.jsonl"), hook_stub);
    apply_permits(&mut pi_ro, "pi", &permits);
    let Prep::Pi(p_ro) = pi_ro.prep.unwrap() else {
        panic!()
    };
    assert!(
        !p_ro.hook_content.contains("/home/user/checkout"),
        "readonly pi hook must not be patched: {}",
        p_ro.hook_content
    );
}

#[test]
fn apply_permits_rejects_injection_and_runs_in_sh() {
    let bad_permits = vec![
        permit(PermitKind::Shell, "git `id`"),
        permit(PermitKind::Shell, "echo $HOME"),
        permit(PermitKind::Shell, "ls\nid"),
        permit(PermitKind::Path, "/tmp/`id`"),
        permit(PermitKind::Path, "/tmp/$(id)"),
        permit(PermitKind::Path, "/tmp/$HOME/x"),
        permit(PermitKind::Path, "/home/user/a\nb"),
        permit(PermitKind::Path, "/home/user/a\tb"),
    ];
    let mut claude = Launch {
        argv: vec!["claude".into(), "--allowedTools".into(), "Bash(ls)".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: None,
    };
    apply_permits(&mut claude, "claude", &bad_permits);
    assert_eq!(claude.argv[2], "Bash(ls)");

    let dir = TestDir::new("bl-permit-sh");
    let signals = dir.path().join("signals.jsonl");
    let base_hook = script(&Spec {
        worktree: "/home/user/acme-shop/work",
        signals: &signals,
        allowed: &[],
        role: "actor-t1-c1",
    });

    let mut root_and_bad = bad_permits;
    root_and_bad.extend([
        permit(PermitKind::Path, "/"),
        permit(PermitKind::Path, "///"),
    ]);

    let mut pi_bad = pi_launch(false, signals.clone(), base_hook.clone());
    apply_permits(&mut pi_bad, "pi", &root_and_bad);
    let Prep::Pi(p_bad) = pi_bad.prep.unwrap() else {
        panic!()
    };
    assert_eq!(
        p_bad.hook_content, base_hook,
        "disallowed/root permits must not alter hook"
    );

    let mut mixed = root_and_bad;
    mixed.extend([
        permit(PermitKind::Path, "/home/user/checkout/"),
        permit(PermitKind::Path, "/home/user/al'ice"),
        permit(PermitKind::Path, "/home/user/bad\"quote"),
    ]);
    let mut pi_ok = pi_launch(false, signals, base_hook);
    apply_permits(&mut pi_ok, "pi", &mixed);
    let Prep::Pi(p_ok) = pi_ok.prep.unwrap() else {
        panic!()
    };
    let hook_file = dir.path().join("pi-hook.sh");
    fs::write(&hook_file, &p_ok.hook_content).unwrap();

    let run_editor = |target: &str| -> bool {
        let payload = serde_json::json!({
            "tool_call": { "name": "editor", "input": { "path": target } }
        })
        .to_string();
        let mut child = Command::new("sh")
            .arg(&hook_file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
            panic!(
                "invalid hook json for {target:?} ({e}): {stdout:?} stderr={:?}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        v["cancel"].as_bool().expect("cancel bool")
    };

    for allow in [
        "/home/user/checkout",
        "/home/user/checkout/file.rs",
        "/home/user/al'ice",
        "/home/user/al'ice/note.txt",
        "/home/user/bad\"quote/file.txt",
    ] {
        assert!(!run_editor(allow), "expected sh hook to allow {allow}");
    }
    for deny in [
        "/home/user/checkout2/file.rs",
        "/home/user/al'ice2/note.txt",
        "/etc/passwd",
        "/tmp/$(id)",
        "/tmp/`id`",
    ] {
        assert!(run_editor(deny), "expected sh hook to deny {deny}");
    }
}

#[test]
fn m06_apply_permits_skips_readonly_for_all_runners() {
    let permits = vec![
        permit(PermitKind::Shell, "cargo test"),
        permit(PermitKind::Edit, "/home/user/repo/src/a.rs"),
        permit(PermitKind::Path, "/home/user/extra-checkout"),
    ];

    // devin readonly
    let mut devin = launch(Prep::Devin(super::devin::DevinPrep {
        config: PathBuf::from("/tmp/config.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        allow: Vec::new(),
        readonly: true,
    }));
    apply_permits(&mut devin, "devin", &permits);
    let Prep::Devin(p) = devin.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.is_empty(), "readonly devin widened: {:?}", p.allow);

    // cmd readonly (no Shell rules, no additional_dirs, no --add-dir)
    let mut cmd = launch(Prep::Cmd(super::cmd::CmdPrep {
        settings: PathBuf::from("/tmp/settings.json"),
        allow: Vec::new(),
        additional_dirs: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        readonly: true,
        default_mode: None,
    }));
    apply_permits(&mut cmd, "cmd", &permits);
    let Prep::Cmd(p) = cmd.prep.unwrap() else {
        panic!()
    };
    assert!(
        p.allow.is_empty(),
        "readonly cmd widened allow: {:?}",
        p.allow
    );
    assert!(
        p.additional_dirs.is_empty(),
        "readonly cmd widened additional_dirs: {:?}",
        p.additional_dirs
    );
    assert!(
        !cmd.argv.iter().any(|a| a == "--add-dir"),
        "readonly cmd added --add-dir: {:?}",
        cmd.argv
    );

    // cursor readonly
    let mut cursor = launch(Prep::Cursor(super::cursor::CursorPrep {
        root: PathBuf::from("/tmp/cursor"),
        project: "p".into(),
        allow: Vec::new(),
        global_mcp: PathBuf::from("/tmp/mcp.json"),
        readonly: true,
        hooks: PathBuf::from("/tmp/work/.cursor/hooks.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
    }));
    apply_permits(&mut cursor, "cursor", &permits);
    let Prep::Cursor(p) = cursor.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.is_empty(), "readonly cursor widened: {:?}", p.allow);

    // agy readonly
    let mut agy = launch(Prep::Agy(super::agy::AgyPrep {
        settings: PathBuf::from("/tmp/a.json"),
        hooks: PathBuf::from("/tmp/hooks.json"),
        signals: PathBuf::from("/tmp/signals.jsonl"),
        trusted_workspaces: Vec::new(),
        allow: Vec::new(),
        readonly: true,
    }));
    apply_permits(&mut agy, "agy", &permits);
    let Prep::Agy(p) = agy.prep.unwrap() else {
        panic!()
    };
    assert!(p.allow.is_empty(), "readonly agy widened: {:?}", p.allow);

    // claude readonly
    let mut claude = Launch {
        argv: vec!["claude".into(), "--allowedTools".into(), "Bash(ls)".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: Some(super::HookSetup {
            settings: PathBuf::from("/tmp/claude-settings.json"),
            signals: PathBuf::from("/tmp/signals.jsonl"),
            content: "{}".into(),
            command: "backlot hook".into(),
            readonly: true,
        }),
        prep: None,
    };
    apply_permits(&mut claude, "claude", &permits);
    assert_eq!(
        claude.argv[2], "Bash(ls)",
        "readonly claude widened --allowedTools: {}",
        claude.argv[2]
    );
}
