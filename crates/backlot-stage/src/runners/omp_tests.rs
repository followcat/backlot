//! omp adapter tests: fail-closed config overlay + omp-guard/hook prep,
//! pre-assigned `--session-id` / `--resume`, OSC 7501 + compaction config,
//! remote machine `omp-agent` isolation, and approval dialog parsing.

use super::omp::*;
use super::{ActorIdentity, LaunchCtx, Prep, Session, plan};

#[test]
fn thinking_maps_none_to_off() {
    assert_eq!(thinking(None).unwrap(), None);
    assert_eq!(thinking(Some("none")).unwrap(), Some("off"));
    assert_eq!(thinking(Some("high")).unwrap(), Some("high"));
    assert_eq!(thinking(Some("max")).unwrap(), Some("max"));
    assert!(thinking(Some("ultra")).is_err());
}

#[test]
fn config_yaml_enables_7501_compaction_and_disables_noise() {
    let yaml = config_yaml(false, 120_000);
    assert!(yaml.contains("programStatus: true"), "{yaml}");
    assert!(yaml.contains("thresholdTokens: 120000"), "{yaml}");
    assert!(yaml.contains("approvalMode: yolo"), "{yaml}");
    for tool in [
        "eval",
        "ask",
        "task",
        "debug",
        "lsp",
        "ast_edit",
        "web_search",
    ] {
        assert!(yaml.contains(&format!("{tool}: deny")), "{tool} in {yaml}");
    }
    for key in [
        "predictions: false",
        "autocomplete: off",
        "cacheWarming: off",
        "autoqa: false",
        "otlpExportEnabled: false",
        "checkUpdate: false",
        "enableProjectConfig: false",
    ] {
        assert!(yaml.contains(key), "missing {key} in {yaml}");
    }
    // Writable role does not deny write/edit; omp-guard.js enforces worktree confinement.
    assert!(!yaml.contains("\n    write: deny"), "{yaml}");
    assert!(!yaml.contains("\n    edit: deny"), "{yaml}");
    // No bash.patterns catch-all deny: omp-guard.js + backlot hook omp own bash verdicts.
    assert!(!yaml.contains("bash:"), "{yaml}");
}

#[test]
fn readonly_denies_writes_in_config_and_tools_csv() {
    let yaml = config_yaml(true, 180_000);
    for tool in ["write", "edit", "apply_patch", "ast_edit", "eval", "task"] {
        assert!(yaml.contains(&format!("{tool}: deny")), "{tool} in {yaml}");
    }
    assert_eq!(tools_csv(true), "read,bash,grep,glob,todo");
    assert_eq!(tools_csv(false), "read,edit,write,bash,grep,glob,todo");
}

#[test]
fn plan_carries_session_id_guard_tools_and_prompt_on_fresh_and_resume() {
    let identity = ActorIdentity {
        runner: "omp".into(),
        runner_version: None,
        model: "cline-pass/cline-pass/deepseek-v4.1-flash-1017".into(),
        effort: Some("max".into()),
        permission_profile: "worktree".into(),
    };
    let env = std::collections::BTreeMap::new();
    let ctx = |resume: Option<&'static str>, prompt: Option<&'static str>| LaunchCtx {
        terminal: "bl-s-t1",
        cwd: "/home/user/acme-shop",
        prompt,
        resume,
        studio_dir: "/home/user/state/studios/acme-shop",
        stage_env: &env,
        role: "producer",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: Some(150_000),
    };
    let fresh = plan(&identity, &ctx(None, Some("begin"))).unwrap();
    let Session::Chosen(chosen_id) = &fresh.session else {
        panic!(
            "expected pre-assigned Session::Chosen, got {:?}",
            fresh.session
        );
    };
    assert!(
        fresh
            .argv
            .windows(2)
            .any(|w| w == ["--session-id", chosen_id.as_str()]),
        "argv={:?}",
        fresh.argv
    );
    assert!(
        fresh
            .argv
            .windows(2)
            .any(|w| w == ["--tools", "read,edit,write,bash,grep,glob,todo"]),
        "argv={:?}",
        fresh.argv
    );
    assert!(
        fresh.argv.iter().any(|a| a == "--no-extensions"),
        "argv={:?}",
        fresh.argv
    );
    assert!(
        fresh
            .argv
            .windows(2)
            .any(|w| { w[0] == "-e" && w[1].ends_with("/roles/producer/omp-guard.js") }),
        "argv={:?}",
        fresh.argv
    );
    for flag in ["--no-skills", "--no-lsp", "--no-title", "--no-rules"] {
        assert!(
            fresh.argv.iter().any(|a| a == flag),
            "missing {flag} in {:?}",
            fresh.argv
        );
    }
    assert_eq!(fresh.argv.last().unwrap(), "begin");

    // Leading '@' or '-' prompt is prefixed with a space so omp doesn't treat it as a file/flag.
    let at_prompt = plan(&identity, &ctx(None, Some("@file.md"))).unwrap();
    assert_eq!(at_prompt.argv.last().unwrap(), " @file.md");

    let resumed = plan(
        &identity,
        &ctx(Some("01a23c9d-2c9a-70b3-98e3-506a6e5019e4"), Some("begin")),
    )
    .unwrap();
    assert_eq!(
        resumed.session,
        Session::Chosen("01a23c9d-2c9a-70b3-98e3-506a6e5019e4".into())
    );
    assert!(
        resumed
            .argv
            .windows(2)
            .any(|w| w == ["--resume", "01a23c9d-2c9a-70b3-98e3-506a6e5019e4"]),
        "argv={:?}",
        resumed.argv
    );
    assert_eq!(resumed.argv.last().unwrap(), "begin");
    assert!(resumed.argv.iter().any(|a| a == "--thinking"));
    assert!(resumed.argv.iter().any(|a| a == "max"));
    let Some(Prep::Omp(prep)) = resumed.prep else {
        panic!("expected Prep::Omp");
    };
    assert!(prep.config_content.contains("thresholdTokens: 150000"));
    assert!(prep.hook_content.contains("hook omp"));
}

#[test]
fn session_uuid_reads_the_suffix() {
    assert_eq!(
        session_uuid("2026-12-03T15-22-35-593Z_01a23c80-10c9-7533-bcbf-303fc8e7eb62.jsonl"),
        Some("01a23c80-10c9-7533-bcbf-303fc8e7eb62")
    );
    assert_eq!(session_uuid("noseparator.jsonl"), None);
    assert_eq!(session_uuid("notjson"), None);
}

#[test]
fn session_at_picks_newest_in_tree() {
    let root = std::env::temp_dir().join(format!("omp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let nested = root.join("-some-cwd-slug");
    std::fs::create_dir_all(&nested).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    std::fs::write(
        nested.join("2026-12-03T15-22-35-593Z_aaaaaaaa-0000-0000-0000-000000000000.jsonl"),
        "x",
    )
    .unwrap();
    std::fs::write(
        nested.join("2026-12-03T15-23-35-593Z_bbbbbbbb-0000-0000-0000-000000000000.jsonl"),
        "x",
    )
    .unwrap();
    let taken = std::collections::BTreeSet::new();
    let found = session_at(&root, now.saturating_sub(60_000), &taken);
    assert!(found.is_some(), "a session in the tree is found");
    // A taken id is skipped.
    let taken2: std::collections::BTreeSet<String> = [found.clone().unwrap()].into_iter().collect();
    let second = session_at(&root, now.saturating_sub(60_000), &taken2);
    assert_ne!(second, found);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prepare_writes_overlay_guard_hook_signals_and_links_models() {
    let dir = crate::test_support::TestDir::new("bl-omp-prep");
    let home = dir.join("home");
    let shared = home.join(".omp/agent/models.yml");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    std::fs::write(&shared, "providers: {}\n").unwrap();
    let role_dir = dir.join("roles/producer");
    let prep = OmpPrep {
        readonly: false,
        config: role_dir.join("omp-config.yml"),
        config_content: config_yaml(false, 180_000),
        sessions: role_dir.join("omp-sessions"),
        agent_dir: role_dir.join("omp-agent"),
        shared_home: Some(home),
        signals: role_dir.join("omp-signals.jsonl"),
        hook: role_dir.join("omp-hook.sh"),
        hook_content: "#!/bin/sh\n".into(),
        guard: role_dir.join("omp-guard.js"),
        guard_content: "export default function() {}\n".into(),
    };
    assert!(!prepare(&prep).unwrap());
    assert_eq!(
        std::fs::read_to_string(&prep.config).unwrap(),
        prep.config_content
    );
    assert!(prep.sessions.is_dir());
    assert!(role_dir.join("tmp").is_dir());
    assert_eq!(
        std::fs::read_to_string(prep.agent_dir.join("config.yml")).unwrap(),
        "setupVersion: 3\n"
    );
    assert_eq!(
        std::fs::read_link(prep.agent_dir.join("models.yml")).unwrap(),
        shared
    );
    assert!(prep.signals.is_file());
    assert_eq!(
        std::fs::read_to_string(&prep.hook).unwrap(),
        prep.hook_content
    );
    assert_eq!(
        std::fs::read_to_string(&prep.guard).unwrap(),
        prep.guard_content
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&prep.config)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&prep.hook).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&prep.guard).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&prep.agent_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}

#[test]
fn plan_isolates_agent_dir_for_both_hub_and_machine_roles() {
    let identity = ActorIdentity {
        runner: "omp".into(),
        runner_version: None,
        model: "cline-pass/cline-pass/deepseek-v4.1-flash-1017".into(),
        effort: Some("max".into()),
        permission_profile: "worktree".into(),
    };
    let env = std::collections::BTreeMap::from([("HOME".into(), "/home/user".into())]);
    for machine in [false, true] {
        let ctx = LaunchCtx {
            terminal: "bl-s-t1",
            cwd: "/home/user/acme-shop",
            prompt: Some("begin"),
            resume: None,
            studio_dir: "/home/user/state/studios/acme-shop",
            stage_env: &env,
            role: "producer",
            checks: &[],
            answer_trust: true,
            machine,
            compact_tokens: None,
        };
        let launch = plan(&identity, &ctx).unwrap();
        assert_eq!(
            launch
                .env
                .get("DBUS_SESSION_BUS_ADDRESS")
                .map(String::as_str),
            Some("unix:path=/nonexistent")
        );
        assert_eq!(
            launch.env.get("PI_CODING_AGENT_DIR").map(String::as_str),
            Some("/home/user/state/studios/acme-shop/roles/producer/omp-agent")
        );
        let Some(Prep::Omp(prep)) = launch.prep else {
            panic!("omp prep");
        };
        assert_eq!(
            prep.agent_dir,
            std::path::Path::new("/home/user/state/studios/acme-shop/roles/producer/omp-agent")
        );
        if machine {
            assert_eq!(prep.shared_home, None);
        } else {
            assert_eq!(
                prep.shared_home.as_deref(),
                Some(std::path::Path::new("/home/user"))
            );
        }
    }
}

#[test]
fn work_omp_parses_live_rounded_dialog_and_rejects_spoofs() {
    let screen = concat!(
        "╭─ backlot permission ─────────────────────────────────────────────────────────╮\n",
        "│                                                                              │\n",
        "│ backlot permission: cargo test --workspace --test                            │\n",
        "│ integration_long_name_for_wrapping_verification -- --nocapture               │\n",
        "│ Run this shell command?                                                      │\n",
        "│                                                                              │\n",
        "│  ❯ Yes                                                                       │\n",
        "│    No                                                                        │\n",
        "│                                                                              │\n",
        "│ ↑/↓ navigate  ⏎ select  ⎋ cancel                                             │\n",
        "│                                                                              │\n",
        "╰──────────────────────────────────────────────────────────────────────────────╯\n",
        "  ⎋ Running cargo test\n",
    );
    assert!(super::work_omp::omp_permission_dialog(screen));
    assert!(super::work_omp::yes_selected(screen));
    assert_eq!(
        super::prompt_detail("omp", screen).as_deref(),
        Some(
            "cargo test --workspace --test integration_long_name_for_wrapping_verification -- --nocapture"
        )
    );
    assert!(crate::permit::prompt_block("omp", screen).is_some());

    // When `No` is selected, yes_selected is false so auto-approve refuses to hit Enter.
    let no_sel = screen.replace("❯ Yes", "  Yes").replace("   No", " ❯ No");
    assert!(super::work_omp::omp_permission_dialog(&no_sel));
    assert!(!super::work_omp::yes_selected(&no_sel));

    // A stale dialog buried above an idle composer is rejected.
    let stale = format!("{screen}π > \n");
    assert!(!super::work_omp::omp_permission_dialog(&stale));
}

#[test]
fn omp_usage_sync_and_transcript_reader_parse_omp_sessions() {
    let dir = crate::test_support::TestDir::new("bl-omp-usage-tx");
    let role_dir = dir.join("roles/actor-t1-c1");
    let sess_dir = role_dir.join("omp-sessions");
    std::fs::create_dir_all(&sess_dir).unwrap();
    let sid = "01a23e99-538e-750b-8e11-0cdfcb84ee18";
    let file = sess_dir.join(format!("2026-12-14T07-00-00-000Z_{sid}.jsonl"));
    let jsonl = concat!(
        r#"{"type":"session","version":3,"id":"01a23e99-538e-750b-8e11-0cdfcb84ee18","timestamp":"2026-12-14T07:00:00.000Z"}"#,
        "\n",
        r#"{"type":"model_change","timestamp":"2026-12-14T07:00:00.100Z","model":"cline-pass/cline-pass/deepseek-v4.1-flash-1017"}"#,
        "\n",
        r#"{"type":"message","timestamp":"2026-12-14T07:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"Implement feature"}]}}"#,
        "\n",
        r#"{"type":"message","timestamp":"2026-12-14T07:00:02.000Z","message":{"role":"assistant","model":"cline-pass/deepseek-v4.1-flash-1017","stopReason":"stop","content":[{"type":"text","text":"Done"}],"usage":{"input":1200,"output":340,"cacheRead":9000,"cacheWrite":0,"totalTokens":10540}}}"#,
        "\n"
    );
    std::fs::write(&file, jsonl).unwrap();

    assert!(crate::usage_pi::session_stamp_for(dir.path(), "actor-t1-c1", "omp", sid).is_some());
    assert!(crate::usage_pi::sync_session_usage(
        dir.path(),
        "actor-t1-c1",
        "omp",
        sid,
        "cline-pass/cline-pass/deepseek-v4.1-flash-1017",
    ));
    let recs = crate::usage_pi::read_role_omp_records(dir.path(), "actor-t1-c1", None, "");
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].session, sid);
    assert_eq!(recs[0].model, "cline-pass/deepseek-v4.1-flash-1017");
    assert_eq!(recs[0].input_tokens, 1200);
    assert_eq!(recs[0].output_tokens, 340);
    assert_eq!(recs[0].cache_read_tokens, Some(9000));
    assert_eq!(recs[0].llm_calls, Some(1));

    let target = crate::transcript::TranscriptTarget {
        runner: "omp",
        session_id: Some(sid),
        role_dir: &role_dir,
        cwd: "/tmp",
        home: None,
    };
    let exec: &crate::discover::Exec = &|_| Err("unused".into());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let (prov, turns) = crate::transcript_runners::read_turns(&target, sid, exec, deadline)
        .expect("omp transcript turns");
    assert!(prov.contains("omp session"), "{prov}");
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].who, "user");
    assert_eq!(turns[1].who, "assistant");
}

#[test]
fn omp_guard_enforces_tools_paths_results_loop_breaker_and_user_bash() {
    use std::path::PathBuf;
    use std::process::Command;

    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(h) = std::env::var_os("HOME")
        && let Ok(es) = std::fs::read_dir(PathBuf::from(h).join(".nvm/versions/node"))
    {
        dirs.extend(es.flatten().map(|e| e.path().join("bin")));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    let node = dirs
        .into_iter()
        .map(|d| d.join("node"))
        .find(|c| c.is_file())
        .expect("node binary for omp_guard test");

    let dir = crate::test_support::TestDir::new("bl-omp-guard");
    let wt = dir.join("work/t1");
    let outside = dir.join("outside");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    std::fs::create_dir_all(wt.join(".git")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(wt.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(wt.join(".git/config"), "[core]\n").unwrap();
    std::fs::write(outside.join("secret.txt"), "nope\n").unwrap();

    let hook = dir.join("omp-hook.sh");
    let signals = dir.join("omp-signals.jsonl");
    let wt_str = wt.to_string_lossy().into_owned();
    let allowed = vec!["git status".into()];
    let spec = super::cline_hook::Spec {
        worktree: &wt_str,
        signals: &signals,
        allowed: &allowed,
        role: "actor-t1-c1",
    };
    std::fs::write(&hook, super::cline_hook::script(&spec)).unwrap();
    let guard = dir.join("omp-guard.js");
    std::fs::write(&guard, super::omp_guard::guard_script(&hook, &wt, &[])).unwrap();

    let out_json = dir.join("out.json");
    let driver = dir.join("driver.mjs");
    let driver_src = format!(
        r##"import fs from "node:fs";
import init from {guard_lit};
const handlers = new Map();
const pi = {{ on(ev, fn) {{ handlers.set(ev, fn); }} }};
init(pi);
const tc = handlers.get("tool_call");
const tr = handlers.get("tool_result");
const te = handlers.get("tool_execution_end");
const ae = handlers.get("agent_end");
const ub = handlers.get("user_bash");
const ctx = {{ cwd: {wt_lit}, hasUI: false, aborted: false, abort() {{ this.aborted = true; }} }};

const results = {{
  read_ok: await tc({{ toolName: "read", input: {{ path: "src/main.rs:1-5:raw" }} }}, ctx),
  read_local_ok: await tc({{ toolName: "read", input: {{ path: "local://0.log:1-20" }} }}, ctx),
  read_local_bad: await tc({{ toolName: "read", input: {{ path: "local://../x.log" }} }}, ctx),
  read_cfg_bad: await tc({{ toolName: "read", input: {{ path: "cfg://tools/approval" }} }}, ctx),
  read_https_bad: await tc({{ toolName: "read", input: {{ path: "https://example.com" }} }}, ctx),
  read_env_sel_bad: await tc({{ toolName: "read", input: {{ path: ".env:1-5" }} }}, ctx),
  write_ok: await tc({{ toolName: "write", input: {{ path: "src/new.rs" }} }}, ctx),
  write_out_bad: await tc({{ toolName: "write", input: {{ path: {out_file_lit} }} }}, ctx),
  write_guard_bad: await tc({{ toolName: "write", input: {{ path: {guard_lit} }} }}, ctx),
  bash_ok: await tc({{ toolName: "bash", input: {{ command: "git status" }} }}, ctx),
  bash_bad_cwd: await tc({{ toolName: "bash", input: {{ command: "git status", cwd: {out_dir_lit} }} }}, ctx),
  glob_ok: await tc({{ toolName: "glob", input: {{ path: "src/**/*.rs" }} }}, ctx),
  glob_semi_ok: await tc({{ toolName: "glob", input: {{ path: "src/*.rs;src/*.txt" }} }}, ctx),
  glob_git_bad: await tc({{ toolName: "glob", input: {{ path: ".git/*" }} }}, ctx),
  glob_out_bad: await tc({{ toolName: "glob", input: {{ path: {out_glob_lit} }} }}, ctx),
  grep_ok: await tc({{ toolName: "grep", input: {{ pattern: "main", path: "src" }} }}, ctx),
  todo_ok: await tc({{ toolName: "todo", input: {{ op: "list" }} }}, ctx),
  task_bad: await tc({{ toolName: "task", input: {{ tasks: [] }} }}, ctx),
  eval_bad: await tc({{ toolName: "eval", input: {{ code: "1+1" }} }}, ctx),
  user_bash: ub({{ command: "id" }}),
  filter_grep: tr({{
    toolName: "grep",
    isError: false,
    input: {{ pattern: "x", path: {wt_lit} }},
    content: [{{
      type: "text",
      text: "# " + {wt_lit} + "/\n## src/main.rs\n*1|fn main() {{}}\n## .env\n*1|SECRET=1\n"
    }}]
  }}, ctx),
}};

for (let i = 0; i < 5; i++) {{
  te({{ toolName: "bash", isError: true, result: {{ content: [{{ type: "text", text: "boom" }}] }} }}, ctx);
}}
results.loop_aborted = ctx.aborted;
results.loop_blocks_next = await tc({{ toolName: "todo", input: {{ op: "list" }} }}, ctx);
ae({{}});
await new Promise((r) => setTimeout(r, 20));
fs.writeFileSync({out_json_lit}, JSON.stringify(results));
"##,
        guard_lit = serde_json::to_string(&guard.to_string_lossy().as_ref()).unwrap(),
        wt_lit = serde_json::to_string(&wt_str).unwrap(),
        out_file_lit =
            serde_json::to_string(&outside.join("x.rs").to_string_lossy().as_ref()).unwrap(),
        out_dir_lit = serde_json::to_string(&outside.to_string_lossy().as_ref()).unwrap(),
        out_glob_lit = serde_json::to_string(&format!("{}/*", outside.to_string_lossy())).unwrap(),
        out_json_lit = serde_json::to_string(&out_json.to_string_lossy().as_ref()).unwrap(),
    );
    std::fs::write(&driver, driver_src).unwrap();
    let out = Command::new(&node).arg(&driver).output().unwrap();
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\x1b]7501;state=error:app=omp:msg="),
        "expected OSC 7501 loop error on stdout, got: {stdout:?}"
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out_json).unwrap()).unwrap();
    for ok_key in [
        "read_ok",
        "read_local_ok",
        "write_ok",
        "bash_ok",
        "glob_ok",
        "glob_semi_ok",
        "grep_ok",
        "todo_ok",
    ] {
        assert!(
            v.get(ok_key).is_none() || v[ok_key].is_null(),
            "{ok_key}: {}",
            v[ok_key]
        );
    }
    for block_key in [
        "read_local_bad",
        "read_cfg_bad",
        "read_https_bad",
        "read_env_sel_bad",
        "write_out_bad",
        "write_guard_bad",
        "bash_bad_cwd",
        "glob_git_bad",
        "glob_out_bad",
        "task_bad",
        "eval_bad",
        "loop_blocks_next",
    ] {
        assert_eq!(v[block_key]["block"], true, "{block_key}: {}", v[block_key]);
    }
    assert_eq!(v["user_bash"]["result"]["cancelled"], true);
    assert_eq!(v["loop_aborted"], true);
    let filtered = v["filter_grep"]["content"][0]["text"].as_str().unwrap();
    assert!(filtered.contains("src/main.rs"), "filtered={filtered}");
    assert!(!filtered.contains(".env"), "filtered={filtered}");
    assert!(!filtered.contains("SECRET=1"), "filtered={filtered}");
}
