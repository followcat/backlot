//! Integration tests for `pi_guard` executing generated `pi-guard.js` with
//! real `node` + `/bin/sh` (`cline_hook`).

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::cline_hook::{Spec, script, script_readonly};
use super::pi_guard::guard_script;
use crate::test_support::TestDir;

fn find_node() -> PathBuf {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(h) = std::env::var_os("HOME")
        && let Ok(es) = fs::read_dir(PathBuf::from(h).join(".nvm/versions/node"))
    {
        let mut nvm: Vec<_> = es
            .flatten()
            .filter_map(|e| {
                let s = e.file_name().into_string().ok()?;
                let mut n = s
                    .trim_start_matches('v')
                    .split('.')
                    .map(|v| v.parse::<u64>().ok());
                Some(((n.next()??, n.next()??, n.next()??), e.path().join("bin")))
            })
            .collect();
        nvm.sort_by_key(|a| std::cmp::Reverse(a.0));
        dirs.extend(nvm.into_iter().map(|(_, p)| p));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs.into_iter()
        .map(|d| d.join("node"))
        .find(|c| c.is_file())
        .expect("pi_guard_tests require `node` on PATH or ~/.nvm/versions/node/*/bin")
}

pub(super) fn write_guard_mode(
    dir: &Path,
    spec_wt: &Path,
    guard_wt: &Path,
    ro: bool,
) -> (PathBuf, PathBuf) {
    write_guard_with_roots(dir, &dir.join("signals.jsonl"), spec_wt, guard_wt, ro, &[])
}

pub(super) fn write_guard_with_roots(
    dir: &Path,
    signals: &Path,
    spec_wt: &Path,
    guard_wt: &Path,
    ro: bool,
    roots: &[PathBuf],
) -> (PathBuf, PathBuf) {
    let tag = if ro { "-ro" } else { "" };
    let hook = dir.join(format!("pi-hook{tag}.sh"));
    let allowed: Vec<String> = ["backlot", "git status", "git diff", "git add", "cargo test"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let wt_str = spec_wt.to_string_lossy().into_owned();
    let spec = Spec {
        worktree: &wt_str,
        signals,
        allowed: &allowed,
        role: "actor-t1-c1",
    };
    let hook_body = if ro {
        script_readonly(&spec)
    } else {
        script(&spec)
    };
    fs::write(&hook, hook_body).unwrap();
    let guard = dir.join(format!("pi-guard{tag}.js"));
    fs::write(&guard, guard_script(&hook, guard_wt, roots)).unwrap();
    (guard, hook)
}

pub(super) fn write_guard(dir: &Path, spec_wt: &Path, guard_wt: &Path) -> (PathBuf, PathBuf) {
    write_guard_mode(dir, spec_wt, guard_wt, false)
}

fn run_node(dir: &Path, driver_js: &str, envs: &[(&str, &str)]) -> (Vec<u8>, serde_json::Value) {
    let node = find_node();
    let driver = dir.join("driver.mjs");
    let out_json = dir.join("driver-out.json");
    fs::write(&driver, driver_js).unwrap();
    let fake_home = dir.join("fake-home");
    fs::create_dir_all(&fake_home).unwrap();
    let mut cmd = Command::new(node);
    cmd.arg(&driver)
        .env("HOME", &fake_home)
        .env("DRIVER_OUT", &out_json)
        .env_remove("PI_PROGRAM_STATUS");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "node exited with {:?}: stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let data = fs::read_to_string(&out_json).unwrap();
    let json = serde_json::from_str(&data).unwrap();
    (output.stdout, json)
}

pub(super) fn run_loaded_guard(
    dir: &Path,
    guard: &Path,
    body_js: &str,
    envs: &[(&str, &str)],
) -> (Vec<u8>, serde_json::Value) {
    let driver = format!(
        r#"import fs from "node:fs";
import {{ pathToFileURL }} from "node:url";
const mod = await import(pathToFileURL({:?}).href);
const h = {{}};
mod.default({{ on(name, fn) {{ h[name] = fn; }} }});
{body_js}"#,
        guard.to_string_lossy()
    );
    run_node(dir, &driver, envs)
}

pub(super) fn assert_verdicts(res: &serde_json::Value) {
    for (idx, v) in res["allowed"].as_array().unwrap().iter().enumerate() {
        assert!(v.is_null(), "allowed[{idx}] blocked: {v}");
    }
    for (idx, v) in res["blocked"].as_array().unwrap().iter().enumerate() {
        assert_eq!(v["block"], true, "blocked[{idx}] leaked: {v}");
    }
}

#[test]
fn guard_throws_at_load_when_hook_or_worktree_missing() {
    let dir = TestDir::new("bl-pi-guard-load-fail");
    let wt = dir.join("work");
    fs::create_dir_all(&wt).unwrap();
    let bad_hook = dir.join("bad-hook.js");
    let bad_wt = dir.join("bad-wt.js");
    let (_, hook) = write_guard(&dir, &wt, &wt);
    fs::write(&bad_hook, guard_script(&dir.join("no.sh"), &wt, &[])).unwrap();
    fs::write(&bad_wt, guard_script(&hook, &dir.join("no-wt"), &[])).unwrap();
    let driver = format!(
        r#"import fs from "node:fs";
import {{ pathToFileURL }} from "node:url";
const errs = [];
for (const p of [{:?}, {:?}]) {{
  const mod = await import(pathToFileURL(p).href);
  try {{ mod.default({{ on() {{}} }}); errs.push("loaded"); }} catch (e) {{ errs.push("threw:" + (e.code || e.message)); }}
}}
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ errs }}));"#,
        bad_hook.to_string_lossy(),
        bad_wt.to_string_lossy()
    );
    let (_, res) = run_node(&dir, &driver, &[]);
    let errs = res["errs"].as_array().unwrap();
    assert_eq!(errs.len(), 2);
    assert!(errs[0].as_str().unwrap().starts_with("threw:"));
    assert!(errs[1].as_str().unwrap().starts_with("threw:"));
}

#[test]
fn guard_validates_all_tools_unknown_tools_and_user_bash() {
    let dir = TestDir::new("bl-pi-guard-tools");
    let worktree = dir.join("work");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join("config")).unwrap();
    fs::write(worktree.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(worktree.join("config/models.json"), "{{}}\n").unwrap();
    let (guard, hook) = write_guard(&dir, &worktree, &worktree);
    let (ro_guard, _) = write_guard_mode(&dir, &worktree, &worktree, true);
    let wt = worktree.to_string_lossy().into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {:?}, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);

const allowed = [
  call("bash", {{ command: "git status" }}),
  call("bash", {{ command: "git diff config/models.json" }}),
  ...["src/main.rs", "@src/main.rs", "file://{wt}/src/main.rs", "config/models.json"]
    .map((path) => call("read", {{ path }})),
  call("grep", {{ pattern: "a..b", path: "src", glob: "*.{{rs,toml}}" }}),
  call("grep", {{ pattern: "a..b", path: "src", glob: "!*.lock" }}),
  call("find", {{ pattern: "**/*.rs", path: "." }}),
  call("ls", {{}}),
  call("ls", {{ path: "src" }}),
  call("edit", {{ path: "src/main.rs", edits: [{{ oldText: "\u1234\u001b", newText: "\b\f" }}] }}),
  call("write", {{ path: "config/models.json", content: "{{\n  \"k\": \"\u001b\b\f\"\n}}" }}),
];

const blocked = [
  ...[
    "curl host-a", "env", "env -0", "printenv", "export", "export -p",
    "declare -p", "declare -g", "typeset -x", "set", "compgen -e", "git status\0",
  ].map((command) => call("bash", {{ command }})),
  ...[
    ".ssh/config", "./.env", "~/.pi/agent/auth.json",
    "roles/actor-t1-c1/pi-agent/models.json", "/proc/self/environ",
    "proc/thread-self/environ", "../secret", "src/\u00a0..", "", "a\0b", 123,
  ].map((path) => call("read", {{ path }})),
  ...[
    "{{foo,.env}}", "../../.ssh/*", "/etc/*", "~/.ssh/*", "@src/*",
    "file:///etc/passwd", "{{a,/etc/*}}", "!/etc/*", "\u00a0/etc/*",
  ].map((glob) => call("grep", {{ pattern: "k", glob }})),
  call("grep", {{ pattern: "k", path: "~/.aws" }}),
  ...[
    ".env*", "../../.ssh/*", ".pi/**", "/etc/*", "~/.ssh/*",
    "@src/*", "file:///etc/passwd", "{{a,/etc/*}}", "\u00a0/etc/*",
  ].map((pattern) => call("find", {{ pattern, path: "." }})),
  call("ls", {{ path: "~/.ssh" }}),
  call("ls", {{ path: ".." }}),
  ...[
    "roles/actor-t1-c1/pi-agent/models.json", ".pi/agent/auth.json",
    ".omp/agent/models.yml", "pi-guard.js", "pi-hook.sh",
    ".git/config", ".git/HEAD", "/tmp/outside.txt", "file://host-a/etc/passwd",
  ].map((path) => call("write", {{ path, content: "x" }})),
  call("edit", {{ path: ".git/config", oldText: "a", newText: "b" }}),
  ...["web_search", "mcp__github__issue", "unknown_tool"].map((t) => call(t, {{}})),
  h.tool_call(null, ctx),
  h.tool_call({{ toolName: "read", input: null }}, ctx),
];

const userBash = h.user_bash({{ command: "ls" }}, ctx);
fs.unlinkSync({:?});
const afterHookDeleted = call("bash", {{ command: "git status" }});
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  allowed, blocked, userBash, afterHookDeleted
}}));"#,
        wt,
        hook.to_string_lossy(),
    );
    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_verdicts(&res);
    assert_eq!(res["userBash"]["result"]["exitCode"], 1);
    assert_eq!(res["userBash"]["result"]["cancelled"], true);
    assert_eq!(res["userBash"]["result"]["truncated"], false);
    assert_eq!(res["afterHookDeleted"]["block"], true);

    let ro_body = format!(
        r#"const ctx = {{ cwd: {:?}, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);
const allowed = [call("read", {{ path: "src/main.rs" }}), call("ls", {{}}), call("bash", {{ command: "git status" }})];
const blocked = [call("edit", {{ path: "src/main.rs", oldText: "a", newText: "b" }}), call("write", {{ path: "src/new.rs", content: "x" }})];
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked }}));"#,
        wt
    );
    let (_, ro_res) = run_loaded_guard(&dir, &ro_guard, &ro_body, &[]);
    assert_verdicts(&ro_res);
}

#[test]
fn guard_handles_symlinked_worktree_trailing_slash_and_escapes() {
    let dir = TestDir::new("bl-pi-guard-symlink");
    let real_wt = dir.join("wt-real");
    let link_wt = dir.join("wt-link");
    let outside = dir.join("wt-real-sibling");
    fs::create_dir_all(real_wt.join("src")).unwrap();
    fs::create_dir_all(real_wt.join("config")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(real_wt.join("src/a.rs"), "fn a() {}\n").unwrap();
    fs::write(outside.join("secret.txt"), "nope\n").unwrap();
    for (src, dst) in [
        (real_wt.clone(), link_wt.clone()),
        (outside.join("secret.txt"), real_wt.join("escape-file")),
        (
            PathBuf::from("/home/alice/.ssh/new_id_rsa"),
            real_wt.join("dangling-secret"),
        ),
        (outside.join("new.txt"), real_wt.join("dangling-outside")),
        (real_wt.join(".git/config"), real_wt.join("dotgit-cfg")),
        (
            real_wt.join(".pi/agent/auth.json"),
            real_wt.join("pi-auth-link"),
        ),
    ] {
        symlink(src, dst).unwrap();
    }

    // Spec without trailing slash vs guard_script with trailing slash (#54 §3.2).
    let link_with_slash = PathBuf::from(format!("{}/", link_wt.display()));
    let (guard, _) = write_guard(&dir, &link_wt, &link_with_slash);
    let body = format!(
        r#"const linkWt = {:?};
const realWt = {:?};
const outFile = {:?};
const call = (toolName, input, cwd = linkWt) => h.tool_call({{ toolName, input }}, {{ cwd }});

const allowed = [
  call("write", {{ path: "src/new/deep.rs", content: "x" }}),
  call("write", {{ path: "config/models.json", content: "{{}}" }}),
  call("edit", {{ path: "src/a.rs", oldText: "a", newText: "b" }}, realWt),
  call("ls", {{}}),
];
const blocked = [
  call("edit", {{ path: "escape-file", oldText: "a", newText: "b" }}),
  call("read", {{ path: "dangling-secret" }}),
  call("write", {{ path: "dangling-secret", content: "x" }}),
  call("write", {{ path: "dangling-outside", content: "x" }}),
  call("read", {{ path: "dotgit-cfg" }}),
  call("write", {{ path: "dotgit-cfg", content: "x" }}),
  call("read", {{ path: "pi-auth-link" }}),
  call("write", {{ path: outFile, content: "x" }}),
];
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked }}));"#,
        link_wt.to_string_lossy(),
        // The real worktree as pi's cwd reports it (getcwd is canonical):
        // under a symlinked TMPDIR (macOS /var, scripts/check-test-tmp.sh)
        // `real_wt` itself is a third alias the guard rightly refuses.
        fs::canonicalize(&real_wt).unwrap().to_string_lossy(),
        outside.join("secret.txt").to_string_lossy(),
    );
    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_verdicts(&res);
}

#[test]
fn guard_allows_native_reads_in_read_roots_and_shields_git_and_secrets() {
    let dir = TestDir::new("bl-pi-guard-read-roots");
    let studio = dir.join("studio");
    let worktree = studio.join("work/t1");
    let role_dir = studio.join("roles/actor-t1-c1");
    let other_role = studio.join("roles/actor-t2-c1");
    let plan = studio.join("plan");
    let integration = studio.join("work/integration");
    let host = dir.join("host-repo");
    let readonly = dir.join("readonly-root");
    let outside = dir.join("outside");
    for d in [
        &worktree,
        &role_dir,
        &other_role,
        &plan,
        &integration,
        &host,
        &readonly,
        &outside,
    ] {
        fs::create_dir_all(d).unwrap();
    }
    let scratch = role_dir.join("scratch");
    let role_tmp = role_dir.join("tmp");
    for d in [&scratch, &role_tmp, &other_role.join("scratch")] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(plan.join("a.md"), "# a\n").unwrap();
    fs::write(plan.join(".env"), "SECRET=1\n").unwrap();
    fs::create_dir_all(host.join(".git")).unwrap();
    fs::write(host.join(".git/config"), "[core]\n").unwrap();
    fs::write(host.join("src.rs"), "fn main() {}\n").unwrap();
    fs::write(readonly.join("baseline.md"), "# b\n").unwrap();
    fs::write(outside.join("x.txt"), "x\n").unwrap();
    let roots = [
        worktree.clone(),
        studio.clone(),
        integration.clone(),
        host.clone(),
        readonly.clone(),
    ];
    let signals = role_dir.join("pi-signals.jsonl");
    let (guard, _) = write_guard_with_roots(&dir, &signals, &worktree, &worktree, false, &roots);
    let p = serde_json::json!({
        "worktree": worktree.to_string_lossy(),
        "plan": plan.to_string_lossy(),
        "integration": integration.to_string_lossy(),
        "host": host.to_string_lossy(),
        "readonly": readonly.to_string_lossy(),
        "outside": outside.to_string_lossy(),
        "scratch": scratch.to_string_lossy(),
        "tmp": role_tmp.to_string_lossy(),
        "other": other_role.join("scratch").to_string_lossy(),
        "dotgit": host.join(".git").to_string_lossy(),
        "secret": plan.join(".env").to_string_lossy(),
        "guard": role_dir.join("pi-guard.js").to_string_lossy(),
        "lsbase": plan.to_string_lossy(),
    });
    let body = format!(
        r#"const P = {p};
const ctx = {{ cwd: P.worktree, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);

const allowed = [
  call("ls", {{ path: P.plan }}),
  call("ls", {{ path: P.integration }}),
  call("ls", {{ path: P.host }}),
  call("ls", {{ path: P.readonly }}),
  call("find", {{ path: P.plan, pattern: "*.md" }}),
  call("grep", {{ path: P.plan, pattern: "x" }}),
  call("write", {{ path: P.scratch + "/ad-1.md", content: "x" }}),
  call("write", {{ path: P.tmp + "/x", content: "x" }}),
  call("edit", {{ path: P.scratch + "/ad-1.md", oldText: "x", newText: "y" }}),
];
const blocked = [
  call("ls", {{ path: P.dotgit }}),
  call("ls", {{ path: P.secret }}),
  call("ls", {{ path: P.outside }}),
  call("find", {{ path: P.plan, pattern: ".env*" }}),
  call("grep", {{ path: P.plan, pattern: "x", glob: ".env*" }}),
  call("write", {{ path: P.guard, content: "x" }}),
  call("write", {{ path: P.other + "/x", content: "x" }}),
  call("write", {{ path: P.dotgit + "/config", content: "x" }}),
  call("write", {{ path: P.secret, content: "x" }}),
  call("write", {{ path: P.outside + "/x", content: "x" }}),
];
const lsResult = h.tool_result(
  {{ toolName: "ls", input: {{ path: P.lsbase }}, isError: false,
     content: [{{ type: "text", text: "a.md\n.env\n.git" }}] }}, ctx);
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked, lsResult }}));"#,
        p = serde_json::to_string(&p).unwrap()
    );
    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_verdicts(&res);
    let text = res["lsResult"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(text.contains("a.md"), "{text}");
    assert!(!text.contains(".env"), "{text}");
    assert!(!text.contains(".git"), "{text}");
}

/// Read roots widen reads only: a producer or writer whose own root is a
/// worktree still cannot write the host repo (a read root here), the
/// studio ledger, or another directory, while its own scratch takes edits.
#[test]
fn fixed_role_read_roots_do_not_widen_writes_to_the_host_repo() {
    let dir = TestDir::new("bl-pi-guard-fixed-writes");
    let studio = dir.join("studio");
    let worktree = studio.join("work/t1");
    let host = dir.join("host-repo");
    let outside = dir.join("outside");
    for d in [&worktree, &host, &outside] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(host.join("src.rs"), "fn main() {}\n").unwrap();
    fs::write(studio.join("events.jsonl"), "{}\n").unwrap();
    let wt = worktree.to_string_lossy().into_owned();
    for role in ["producer", "writer"] {
        let role_dir = studio.join("roles").join(role);
        fs::create_dir_all(role_dir.join("scratch")).unwrap();
        let signals = role_dir.join("pi-signals.jsonl");
        let hook = dir.join(format!("{role}-hook.sh"));
        let allowed = vec!["backlot".to_string()];
        fs::write(
            &hook,
            script(&Spec {
                worktree: &wt,
                signals: &signals,
                allowed: &allowed,
                role,
            }),
        )
        .unwrap();
        let guard = dir.join(format!("{role}-guard.js"));
        let roots = [worktree.clone(), studio.clone(), host.clone()];
        fs::write(&guard, guard_script(&hook, &worktree, &roots)).unwrap();
        let p = serde_json::json!({
            "worktree": wt.as_str(),
            "host": host.to_string_lossy(),
            "events": studio.join("events.jsonl").to_string_lossy(),
            "scratch": role_dir.join("scratch").to_string_lossy(),
            "outside": outside.to_string_lossy(),
        });
        let body = format!(
            r#"const P = {p};
const ctx = {{ cwd: P.worktree, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);
const allowed = [
  call("ls", {{ path: P.host }}),
  call("write", {{ path: P.scratch + "/x", content: "x" }}),
];
const blocked = [
  call("write", {{ path: P.host + "/src.rs", content: "x" }}),
  call("write", {{ path: P.events, content: "x" }}),
  call("write", {{ path: P.outside + "/x", content: "x" }}),
];
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked }}));"#,
            p = serde_json::to_string(&p).unwrap()
        );
        let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
        assert_verdicts(&res);
    }
}

#[test]
fn l01_guard_checks_both_literal_unicode_space_path_and_normalized_path() {
    let dir = TestDir::new("bl-pi-guard-unicode-space");
    let wt = dir.join("work");
    let outside = dir.join("outside");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "top-secret\n").unwrap();
    fs::write(wt.join(".env"), "TOKEN=secret\n").unwrap();
    fs::write(wt.join("ok\u{00A0}file.txt"), "safe\n").unwrap();
    symlink(outside.join("secret.txt"), wt.join("bad\u{00A0}link")).unwrap();
    symlink(wt.join(".env"), wt.join("bad\u{00A0}env")).unwrap();
    symlink(&outside, wt.join("bad\u{00A0}dir")).unwrap();

    let (guard, _) = write_guard(&dir, &wt, &wt);
    let body = format!(
        r#"const ctx = {{ cwd: {:?}, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);
const allowed = [
  call("read", {{ path: "ok\u00a0file.txt" }}),
  call("write", {{ path: "ok\u00a0file.txt", content: "ok" }}),
];
const blocked = [
  call("read", {{ path: "bad\u00a0env" }}),
  call("write", {{ path: "bad\u00a0link", content: "pwn" }}),
  call("edit", {{ path: "bad\u00a0link", oldText: "a", newText: "b" }}),
  call("ls", {{ path: "bad\u00a0dir" }}),
  call("find", {{ path: "bad\u00a0dir", pattern: "*" }}),
  call("grep", {{ path: "bad\u00a0dir", pattern: "secret" }}),
];
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked }}));"#,
        wt.to_string_lossy()
    );
    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_verdicts(&res);
}
