//! Fail-first tests for `handoff_term` signal redirection (`F4`).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::handoff_term::apply_handoff_isolation;
use crate::runners::claude::sh_quote;
use crate::runners::cline::ClinePrep;
use crate::runners::cline_hook::{Spec, script};
use crate::runners::pi::PiPrep;
use crate::runners::{Launch, Prep, Session};
use crate::test_support::TestDir;

fn make_hook(worktree: &str, signals: &std::path::Path) -> String {
    script(&Spec {
        worktree,
        signals,
        allowed: &["backlot".into()],
        role: "hollywood",
    })
}

fn run_hook(hook_content: &str, dir: &std::path::Path, name: &str) {
    let hook_path = dir.join(name);
    fs::write(&hook_path, hook_content).unwrap();
    let payload = serde_json::json!({
        "tool_call": { "name": "run_commands", "input": { "commands": ["backlot status"] } }
    })
    .to_string();
    let mut child = Command::new("sh")
        .arg(&hook_path)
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
            "invalid hook JSON ({e}): {stdout:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    assert_eq!(v["cancel"].as_bool(), Some(false), "hook should allow");
}

#[test]
fn apply_handoff_isolation_redirects_quoted_signals_for_cline_and_pi() {
    let dir = TestDir::new("bl-handoff-sig");
    let old_dir = dir
        .path()
        .join("old'studio")
        .join("roles")
        .join("hollywood");
    let old_sig = old_dir.join("signals.jsonl");
    let cand_hdir = dir.path().join("cand'studio");
    let cand_sig = cand_hdir
        .join("roles")
        .join("hollywood")
        .join("handoff-h1-signals.jsonl");
    fs::create_dir_all(cand_sig.parent().unwrap()).unwrap();

    let hook_src = make_hook("/home/user/acme-shop/work", &old_sig);

    let mut cline_launch = Launch {
        argv: vec!["cline".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Cline(ClinePrep {
            hook: dir.path().join("PreToolUse.sh"),
            hook_content: hook_src.clone(),
            mcp: dir.path().join("mcp.json"),
            signals: old_sig.clone(),
            cwd: PathBuf::from("/home/user/acme-shop/work"),
        })),
    };
    let (sig_out, _) = apply_handoff_isolation(&mut cline_launch, &cand_hdir, "h1");
    assert_eq!(sig_out.as_deref(), Some(cand_sig.as_path()));
    let Prep::Cline(cline_p) = cline_launch.prep.unwrap() else {
        panic!("cline prep");
    };
    assert_eq!(cline_p.signals, cand_sig);
    let expected_line = format!("signals={}\n", sh_quote(&cand_sig.to_string_lossy()));
    let old_line = format!("signals={}\n", sh_quote(&old_sig.to_string_lossy()));
    assert!(cline_p.hook_content.contains(&expected_line));
    assert!(!cline_p.hook_content.contains(&old_line));
    run_hook(&cline_p.hook_content, dir.path(), "cline-hook.sh");
    assert!(cand_sig.exists(), "candidate signals should be written");
    assert!(!old_sig.exists(), "live signals must remain untouched");

    let _ = fs::remove_file(&cand_sig);
    let mut pi_launch = Launch {
        argv: vec!["pi".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Pi(PiPrep {
            readonly: false,
            agent_dir: dir.path().join("pi-agent"),
            sessions_dir: dir.path().join("pi-sessions"),
            settings_content: "{}".into(),
            model: String::new(),
            compact_tokens: 0,
            signals: old_sig.clone(),
            hook: dir.path().join("pi-hook.sh"),
            hook_content: hook_src,
            guard: dir.path().join("pi-guard.js"),
            guard_content: String::new(),
            shared_home: Some(PathBuf::from("/home/user")),
        })),
    };
    let _ = apply_handoff_isolation(&mut pi_launch, &cand_hdir, "h1");
    let Prep::Pi(pi_p) = pi_launch.prep.unwrap() else {
        panic!("pi prep");
    };
    assert_eq!(pi_p.signals, cand_sig);
    assert!(pi_p.hook_content.contains(&expected_line));
    assert!(!pi_p.hook_content.contains(&old_line));
    run_hook(&pi_p.hook_content, dir.path(), "pi-hook.sh");
    assert!(cand_sig.exists(), "pi candidate signals should be written");
    assert!(!old_sig.exists(), "live signals must remain untouched");
}

#[test]
fn apply_handoff_isolation_preserves_unrelated_path_substrings() {
    let dir = TestDir::new("bl-handoff-sub");
    let shared_path = PathBuf::from("/home/user/shared-sig");
    let cand_hdir = dir.path().join("cand-studio");
    let cand_sig = cand_hdir
        .join("roles")
        .join("hollywood")
        .join("handoff-h2-signals.jsonl");

    // Deliberately make worktree match old `signals` path so substring replace would corrupt it.
    let hook_src = make_hook(&shared_path.to_string_lossy(), &shared_path);
    let mut launch = Launch {
        argv: vec!["pi".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Pi(PiPrep {
            readonly: false,
            agent_dir: dir.path().join("pi-agent"),
            sessions_dir: dir.path().join("pi-sessions"),
            settings_content: "{}".into(),
            model: String::new(),
            compact_tokens: 0,
            signals: shared_path.clone(),
            hook: dir.path().join("pi-hook.sh"),
            hook_content: hook_src,
            guard: dir.path().join("pi-guard.js"),
            guard_content: String::new(),
            shared_home: Some(PathBuf::from("/home/user")),
        })),
    };
    let _ = apply_handoff_isolation(&mut launch, &cand_hdir, "h2");
    let Prep::Pi(pi_p) = launch.prep.unwrap() else {
        panic!("pi prep");
    };
    assert!(
        pi_p.hook_content
            .contains("worktree='/home/user/shared-sig'\n"),
        "worktree line must not be rewritten: {}",
        pi_p.hook_content
    );
    assert!(
        pi_p.hook_content.contains(&format!(
            "signals={}\n",
            sh_quote(&cand_sig.to_string_lossy())
        )),
        "signals line must be redirected"
    );
}
