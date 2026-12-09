//! Fail-first tests for `pi_guard` F1 fixes: `grep`/`find`/`ls` worktree & `.git`
//! boundaries, glob segment hardening, and defense-in-depth `tool_result` filter.

use std::fs;
use std::os::unix::fs::symlink;

use super::pi_guard_tests::{assert_verdicts, run_loaded_guard, write_guard};
use crate::test_support::TestDir;

#[test]
fn guard_blocks_grep_find_ls_escapes_dotgit_and_glob_probes() {
    let dir = TestDir::new("bl-pi-guard-f1-call");
    let worktree = dir.join("work");
    let studio = dir.join("studio");
    let outside = dir.join("outside");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join("config")).unwrap();
    fs::create_dir_all(worktree.join(".git/objects")).unwrap();
    fs::create_dir_all(studio.join("messages")).unwrap();
    fs::create_dir_all(studio.join("checks")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(worktree.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(worktree.join("config/models.json"), "{}\n").unwrap();
    fs::write(worktree.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(worktree.join(".git/config"), "[core]\n").unwrap();
    fs::write(studio.join("messages/m1.md"), "hello note\n").unwrap();
    fs::write(studio.join("checks/fmt.log"), "ok\n").unwrap();
    fs::write(outside.join("secret.txt"), "top-secret\n").unwrap();
    symlink(&outside, worktree.join("link-out-dir")).unwrap();
    symlink(worktree.join(".git"), worktree.join("dotgit-dir")).unwrap();
    symlink(worktree.join(".git/config"), worktree.join("dotgit-cfg")).unwrap();

    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let wt = worktree.to_string_lossy().into_owned();
    let msg_file = studio.join("messages/m1.md").to_string_lossy().into_owned();
    let log_file = studio.join("checks/fmt.log").to_string_lossy().into_owned();
    let out_dir = outside.to_string_lossy().into_owned();
    let out_missing = outside
        .join("does-not-exist.txt")
        .to_string_lossy()
        .into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {wt:?}, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);

const allowed = [
  call("ls", {{}}),
  call("ls", {{ path: "src" }}),
  call("ls", {{ path: "config" }}),
  call("find", {{ pattern: "**/*.rs" }}),
  call("find", {{ pattern: "config/*.json", path: "." }}),
  call("find", {{ pattern: "*.{{rs,toml}}", path: "src" }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "*.{{rs,toml}}" }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "**/*.rs" }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "!*.lock" }}),
  call("grep", {{ pattern: "k", path: "config/*.json".includes("x") ? "." : "config/models.json" }}),
  call("grep", {{ pattern: "k", path: "config" }}),
  call("grep", {{ pattern: "hello", path: {msg_file:?} }}),
  call("grep", {{ pattern: "ok", path: {log_file:?} }}),
  call("grep", {{ pattern: "x", path: "src/missing.rs" }}),
];

const blocked = [
  call("ls", {{ path: "" }}),
  call("ls", {{ path: ".git" }}),
  call("ls", {{ path: ".git/" }}),
  call("ls", {{ path: "./.git/objects" }}),
  call("ls", {{ path: "dotgit-dir" }}),
  call("ls", {{ path: {out_dir:?} }}),
  call("ls", {{ path: "/etc" }}),
  call("ls", {{ path: "link-out-dir" }}),
  call("find", {{ pattern: "*", path: "" }}),
  call("find", {{ pattern: "*", path: ".git" }}),
  call("find", {{ pattern: "*", path: "dotgit-dir" }}),
  call("find", {{ pattern: "*", path: {out_dir:?} }}),
  call("find", {{ pattern: "*", path: "link-out-dir" }}),
  call("grep", {{ pattern: "k", path: "" }}),
  call("grep", {{ pattern: "k", path: ".git" }}),
  call("grep", {{ pattern: "k", path: ".git/HEAD" }}),
  call("grep", {{ pattern: "k", path: "dotgit-cfg" }}),
  call("grep", {{ pattern: "k", path: {out_dir:?} }}),
  call("grep", {{ pattern: "k", path: "link-out-dir" }}),
  call("grep", {{ pattern: "k", path: {out_missing:?} }}),
  call("grep", {{ pattern: "k", path: "/proc/self/environ" }}),
  ...[".e*", ".en?", "[.]env", ".p*/**", ".git/*", "**/.git/**", ".{{env,git}}", "{{.e*,src}}", "\\.git", "\\.env*"]
    .flatMap((g) => [
      call("find", {{ pattern: g, path: "." }}),
      call("grep", {{ pattern: "k", path: ".", glob: g }}),
    ]),
];

fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  allowed, blocked, hasToolResult: typeof h.tool_result === "function"
}}));"#
    );

    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_eq!(res["hasToolResult"], true, "tool_result hook must register");
    assert_verdicts(&res);
}

#[test]
fn guard_tool_result_filters_secrets_dotgit_symlinks_and_fails_closed() {
    let dir = TestDir::new("bl-pi-guard-f1-result");
    let worktree = dir.join("work");
    let studio = dir.join("studio");
    let outside = dir.join("outside");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join("config")).unwrap();
    fs::create_dir_all(worktree.join(".git")).unwrap();
    fs::create_dir_all(worktree.join(".pi/agent")).unwrap();
    fs::create_dir_all(worktree.join("roles/actor-t1-c1/pi-agent")).unwrap();
    fs::create_dir_all(studio.join("messages")).unwrap();
    fs::write(worktree.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(worktree.join("config/models.json"), "{}\n").unwrap();
    fs::write(worktree.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(worktree.join(".git/config"), "[core]\n").unwrap();
    fs::write(worktree.join(".pi/agent/auth.json"), "secret\n").unwrap();
    fs::write(worktree.join(".env"), "SECRET=1\n").unwrap();
    fs::write(studio.join("messages/m1.md"), "note\n").unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "outside\n").unwrap();
    symlink(outside.join("secret.txt"), worktree.join("escape-file")).unwrap();
    symlink(worktree.join(".git/config"), worktree.join("dotgit-cfg")).unwrap();
    symlink(
        worktree.join(".pi/agent/auth.json"),
        worktree.join("pi-auth-link"),
    )
    .unwrap();

    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let wt = worktree.to_string_lossy().into_owned();
    let msg_file = studio.join("messages/m1.md").to_string_lossy().into_owned();
    let git_cfg = worktree.join(".git/config").to_string_lossy().into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {wt:?}, abort() {{}} }};
const res = (toolName, input, content, isError = false) =>
  h.tool_result({{ toolName, input, content, isError }}, ctx);
const txt = (text) => [{{ type: "text", text }}];

const grepMixed = res("grep", {{ pattern: "x", path: "." }}, [
  {{ type: "text", text: [
    "src/main.rs:1: fn main() {{}}",
    "src/main.rs-2- // context",
    "config/models.json:1: {{}}",
    ".env:1: SECRET=1",
    ".git/HEAD:1: ref: refs/heads/main",
    ".git/config:1: [core]",
    "dotgit-cfg:1: [core]",
    "pi-auth-link:1: secret",
    "escape-file:1: outside",
    "roles/actor-t1-c1/pi-agent/models.json:1: tok",
    ".env:1: src/main.rs:2: spoofed",
    "evil:1: .env:2: spoofed",
    "foo-1- .env:2: spoofed",
    "src/main.rs:1: log(\"x:2: y\")",
    "unparseable banner line",
  ].join("\n") }},
  {{ type: "image", data: "YWJj", mimeType: "image/png" }},
]);

const grepAllSecretWithNotice = res("grep", {{ pattern: "x" }}, txt(
  ".env:1: SECRET\n\n[50 matches limit reached. Use limit=100 for more, or refine pattern]"
));

const grepWithNoticeKept = res("grep", {{ pattern: "x" }}, txt(
  "src/main.rs:1: ok\n\n[50 matches limit reached. Use limit=100 for more, or refine pattern]"
));

const grepCleanNoRewrite = res("grep", {{ pattern: "x" }}, txt("src/main.rs:1: ok"));
const grepEmptyUnmodified = res("grep", {{ pattern: "x" }}, txt("No matches found"));
const grepOutsideDir = res("grep", {{ pattern: "x", path: "/etc" }}, txt("passwd:1: root"));
const grepSingleFile = res("grep", {{ pattern: "x", path: {msg_file:?} }}, txt(
  "m1.md:1: note\nm1.md:2: discusses .env:5: ok\n.env:1: forged"
));
const grepSingleGit = res("grep", {{ pattern: "x", path: {git_cfg:?} }}, txt("config:1: [core]"));

const findMany = Array.from({{ length: 30 }}, (_, i) => `src/f_${{i}}.rs`);
const findBatchClean = res("find", {{ pattern: "*" }}, txt(findMany.join("\n")));
const findBatchMixed = res("find", {{ pattern: "*" }}, txt([
  ...findMany,
  ".git/HEAD",
  ".env",
  "dotgit-cfg",
  "escape-file",
  "config/models.json",
].join("\n")));
const findAllSecret = res("find", {{ pattern: "*" }}, txt(
  ".git/\n.env\n\n[50 results limit reached. Use limit=100 for more, or refine pattern]"
));

const lsMixed = res("ls", {{ path: "." }}, txt(
  "src/\nconfig/\n.git/\n.pi/\n.env\npi-guard.js\npi-hook.sh\ndotgit-cfg\nescape-file\nbad/nested"
));
const lsAllSecret = res("ls", {{ path: "." }}, txt(".git/\n.env"));

const passError = res("grep", {{ pattern: "x" }}, txt(".env:1: error detail"), true);
const passRead = res("read", {{ path: "src/main.rs" }}, txt(".env:1: inside read"));

const failClosed = h.tool_result({{
  toolName: "grep",
  input: {{ pattern: "x" }},
  get content() {{ throw new Error("boom"); }},
  isError: false,
}}, ctx);

fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  grepMixed,
  grepMixedHasStruct: grepMixed && ("structuredContent" in grepMixed),
  grepAllSecretWithNotice,
  grepWithNoticeKept: grepWithNoticeKept === undefined ? null : grepWithNoticeKept,
  grepCleanNoRewrite: grepCleanNoRewrite === undefined ? null : grepCleanNoRewrite,
  grepEmptyUnmodified: grepEmptyUnmodified === undefined ? null : grepEmptyUnmodified,
  grepOutsideDir,
  grepSingleFile,
  grepSingleGit,
  findBatchClean: findBatchClean === undefined ? null : findBatchClean,
  findBatchMixed,
  findAllSecret,
  lsMixed,
  lsAllSecret,
  passError: passError === undefined ? null : passError,
  passRead: passRead === undefined ? null : passRead,
  failClosed,
}}));"#
    );

    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);

    assert_eq!(res["grepMixedHasStruct"], false);
    assert!(res["grepMixed"]["details"].is_null());
    let gm_text = res["grepMixed"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        gm_text,
        "src/main.rs:1: fn main() {}\nsrc/main.rs-2- // context\nconfig/models.json:1: {}\nsrc/main.rs:1: log(\"x:2: y\")"
    );
    assert!(!gm_text.contains("redacted"));

    assert_eq!(
        res["grepAllSecretWithNotice"]["content"][0]["text"],
        "No matches found"
    );
    assert!(res["grepAllSecretWithNotice"]["details"].is_null());
    assert!(res["grepWithNoticeKept"].is_null());
    assert!(res["grepCleanNoRewrite"].is_null());
    assert!(res["grepEmptyUnmodified"].is_null());
    assert_eq!(
        res["grepOutsideDir"]["content"][0]["text"],
        "No matches found"
    );
    assert_eq!(
        res["grepSingleFile"]["content"][0]["text"],
        "m1.md:1: note\nm1.md:2: discusses .env:5: ok"
    );
    assert_eq!(
        res["grepSingleGit"]["content"][0]["text"],
        "No matches found"
    );
    assert!(res["findBatchClean"].is_null());
    let fm_text = res["findBatchMixed"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(fm_text.contains("src/f_0.rs"));
    assert!(fm_text.contains("config/models.json"));
    assert!(!fm_text.contains(".git"));
    assert!(!fm_text.contains(".env"));
    assert!(!fm_text.contains("escape-file"));
    assert_eq!(
        res["findAllSecret"]["content"][0]["text"],
        "No files found matching pattern"
    );
    assert_eq!(res["lsMixed"]["content"][0]["text"], "src/\nconfig/");
    assert_eq!(
        res["lsAllSecret"]["content"][0]["text"],
        "(empty directory)"
    );
    assert!(res["passError"].is_null());
    assert!(res["passRead"].is_null());
    assert_eq!(res["failClosed"]["isError"], true);
    assert!(res["failClosed"]["details"].is_null());
    assert_eq!(
        res["failClosed"]["content"][0]["text"],
        "backlot: tool output redacted by pi-guard"
    );
}
