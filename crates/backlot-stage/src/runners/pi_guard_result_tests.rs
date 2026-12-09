//! Fail-first regression tests for `pi_guard` t9 audit findings: literal
//! `tool_result` resolution (`@`/`~`/Unicode space symlinks & literal files),
//! single-file `grep` inner splits, benign multi-file `grep` lines, footer
//! notice count oracle, and `?`/`[[:...:]]`/`~`/`role_dir` `tool_call` probes.

use std::fs;
use std::os::unix::fs::symlink;

use super::pi_guard_tests::{assert_verdicts, run_loaded_guard, write_guard};
use crate::test_support::TestDir;

#[test]
fn guard_blocks_tilde_role_dir_and_extra_glob_probes() {
    let dir = TestDir::new("bl-pi-guard-t9-call");
    let worktree = dir.join("work");
    let studio = dir.join("studio");
    let fake_home = dir.join("home/user");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join(".git")).unwrap();
    fs::create_dir_all(worktree.join("roles/actor-t1-c1/pi-agent")).unwrap();
    fs::create_dir_all(studio.join("roles/actor-t1-c1")).unwrap();
    fs::create_dir_all(fake_home.join(".ssh")).unwrap();
    fs::create_dir_all(fake_home.join("sub")).unwrap();
    fs::write(worktree.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        worktree.join("roles/actor-t1-c1/pi-agent/auth.json"),
        "tok\n",
    )
    .unwrap();
    fs::write(studio.join("roles/actor-t1-c1/plan.md"), "plan\n").unwrap();
    fs::write(fake_home.join(".ssh/id_rsa"), "key\n").unwrap();
    fs::write(fake_home.join("sub/note.txt"), "note\n").unwrap();

    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let wt = worktree.to_string_lossy().into_owned();
    let role_dir = studio
        .join("roles/actor-t1-c1")
        .to_string_lossy()
        .into_owned();
    let role_dir_slash = format!("{role_dir}/");
    let home_str = fake_home.to_string_lossy().into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {wt:?}, abort() {{}} }};
const call = (toolName, input) => h.tool_call({{ toolName, input }}, ctx);

const allowed = [
  call("find", {{ pattern: "a?b.rs", path: "." }}),
  call("find", {{ pattern: "[a-z].rs", path: "." }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "a?b.rs" }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "[a-z].rs" }}),
  call("grep", {{ pattern: "fn", path: ".", glob: "config/*.json" }}),
];

const blocked = [
  call("ls", {{ path: "~" }}),
  call("ls", {{ path: "~/" }}),
  call("ls", {{ path: "~/sub" }}),
  call("ls", {{ path: "~/.ssh" }}),
  call("find", {{ pattern: "*", path: "~" }}),
  call("find", {{ pattern: "*", path: "~/" }}),
  call("find", {{ pattern: "*", path: "~/sub" }}),
  call("find", {{ pattern: "*", path: "~/.ssh" }}),
  call("grep", {{ pattern: "k", path: "~" }}),
  call("grep", {{ pattern: "k", path: "~/" }}),
  call("grep", {{ pattern: "k", path: "~/sub" }}),
  call("grep", {{ pattern: "k", path: "~/.ssh/id_rsa" }}),
  call("ls", {{ path: {role_dir:?} }}),
  call("ls", {{ path: {role_dir_slash:?} }}),
  call("find", {{ pattern: "*", path: {role_dir:?} }}),
  call("grep", {{ pattern: "k", path: {role_dir:?} }}),
  call("ls", {{ path: "roles/actor-t1-c1/pi-agent" }}),
  call("find", {{ pattern: "*", path: "roles/actor-t1-c1/pi-agent" }}),
  call("grep", {{ pattern: "k", path: "roles/actor-t1-c1/pi-agent" }}),
  ...["?env", "?git/*", "[[:punct:]]env", "src/?env", "**/?git/*"]
    .flatMap((g) => [
      call("find", {{ pattern: g, path: "." }}),
      call("grep", {{ pattern: "k", path: ".", glob: g }}),
    ]),
];

fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{ allowed, blocked }}));"#
    );

    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[("HOME", &home_str)]);
    assert_verdicts(&res);
}

#[test]
fn guard_tool_result_literal_resolution_and_symlinks() {
    let dir = TestDir::new("bl-pi-guard-t9-literal");
    let worktree = dir.join("work");
    let outside = dir.join("outside");
    let fake_home = dir.join("home/user");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join(".git")).unwrap();
    fs::create_dir_all(worktree.join(".pi/agent")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&fake_home).unwrap();
    fs::write(worktree.join("src/ok.rs"), "pub fn ok() {}\n").unwrap();
    fs::write(worktree.join("@"), "literal at\n").unwrap();
    fs::write(worktree.join("~notes.txt"), "tilde literal\n").unwrap();
    fs::write(worktree.join(".env"), "SECRET=1\n").unwrap();
    fs::write(worktree.join(".git/config"), "[core]\n").unwrap();
    fs::write(worktree.join(".pi/agent/auth.json"), "tok\n").unwrap();
    fs::write(outside.join("secret.txt"), "outside\n").unwrap();
    symlink(outside.join("secret.txt"), worktree.join("@escape")).unwrap();
    symlink(worktree.join(".env"), worktree.join("@envlink")).unwrap();
    symlink(worktree.join(".git/config"), worktree.join("@gitcfg")).unwrap();
    symlink(
        worktree.join(".pi/agent/auth.json"),
        worktree.join("@piauth"),
    )
    .unwrap();
    symlink(outside.join("secret.txt"), worktree.join("sp\u{00a0}link")).unwrap();

    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let wt = worktree.to_string_lossy().into_owned();
    let home_str = fake_home.to_string_lossy().into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {wt:?}, abort() {{}} }};
const res = (toolName, input, text) =>
  h.tool_result({{ toolName, input, content: [{{ type: "text", text }}], isError: false }}, ctx);

const entries = [
  "src/ok.rs",
  "@",
  "~notes.txt",
  "@escape",
  "@envlink",
  "@gitcfg",
  "@piauth",
  "sp\u00a0link",
];
const lsEntries = [
  "src/",
  "@",
  "~notes.txt",
  "@escape",
  "@envlink",
  "@gitcfg",
  "@piauth",
  "sp\u00a0link",
];

const grepMixed = res("grep", {{ pattern: "x", path: "." }}, entries.map((e, i) => `${{e}}:${{i + 1}}: hit`).join("\n"));
const findMixed = res("find", {{ pattern: "*", path: "." }}, entries.join("\n"));
const lsMixed = res("ls", {{ path: "." }}, lsEntries.join("\n"));

const grepOnlyEscape = res("grep", {{ pattern: "x", path: "." }}, "@escape:1: out");
const findOnlyEscape = res("find", {{ pattern: "*", path: "." }}, "@escape\nsp\u00a0link");
const lsOnlyEscape = res("ls", {{ path: "." }}, "@escape\n@envlink");

fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  grepMixed, findMixed, lsMixed, grepOnlyEscape, findOnlyEscape, lsOnlyEscape
}}));"#
    );

    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[("HOME", &home_str)]);
    assert_eq!(
        res["grepMixed"]["content"][0]["text"],
        "src/ok.rs:1: hit\n@:2: hit\n~notes.txt:3: hit"
    );
    assert_eq!(
        res["findMixed"]["content"][0]["text"],
        "src/ok.rs\n@\n~notes.txt"
    );
    assert_eq!(res["lsMixed"]["content"][0]["text"], "src/\n@\n~notes.txt");
    assert_eq!(
        res["grepOnlyEscape"]["content"][0]["text"],
        "No matches found"
    );
    assert_eq!(
        res["findOnlyEscape"]["content"][0]["text"],
        "No files found matching pattern"
    );
    assert_eq!(
        res["lsOnlyEscape"]["content"][0]["text"],
        "(empty directory)"
    );
}

#[test]
fn guard_tool_result_single_grep_inner_split_benign_multiline_and_notice_oracle() {
    let dir = TestDir::new("bl-pi-guard-t9-splits-oracle");
    let worktree = dir.join("work");
    let studio = dir.join("studio");
    fs::create_dir_all(worktree.join("src")).unwrap();
    fs::create_dir_all(worktree.join(".git")).unwrap();
    fs::create_dir_all(studio.join("messages")).unwrap();
    fs::write(worktree.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(worktree.join("src/url.rs"), "// http://host:80: ok\n").unwrap();
    fs::write(worktree.join(".env"), "SECRET=1\n").unwrap();
    fs::write(studio.join("messages/m1.md"), "note\n").unwrap();

    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let wt = worktree.to_string_lossy().into_owned();
    let msg_file = studio.join("messages/m1.md").to_string_lossy().into_owned();

    let body = format!(
        r#"const ctx = {{ cwd: {wt:?}, abort() {{}} }};
const res = (toolName, input, text) =>
  h.tool_result({{ toolName, input, content: [{{ type: "text", text }}], isError: false }}, ctx);

const singleInnerSplit = res("grep", {{ pattern: "SECRET", path: {msg_file:?} }}, [
  ".env:1: m1.md:2: SECRET=1",
  ".env:1: forged",
  "m1.md:2: discusses .env:5: ok",
  "m1.md:3: safe line",
].join("\n"));

const singleInnerAllBad = res("grep", {{ pattern: "SECRET", path: {msg_file:?} }},
  ".env:1: m1.md:2: SECRET=1"
);

const benignGrepText = [
  "src/main.rs:2:     // see http://host:80: ok",
  "src/main.rs:3:     // note:2: important comment",
  "src/main.rs:5: \tlet tab = \"x:4: y\";",
  "src/url.rs:1: http://host:80: ok",
].join("\n");
const benignGrep = res("grep", {{ pattern: "x", path: "." }}, benignGrepText);

const grepNoticeOracleDroppedSecret = res("grep", {{ pattern: "x", path: "." }},
  "src/main.rs:1: ok\n.env:1: SECRET\n\n[50 matches limit reached. Use limit=100 for more, or refine pattern]"
);
const grepNoticeOracleDroppedUnparseable = res("grep", {{ pattern: "x", path: "." }},
  "src/main.rs:1: ok\nbanner noise\n\n[Some lines truncated to 500 chars. Use read tool to see full lines]"
);
const grepNoticeTruncPreservedClean = res("grep", {{ pattern: "x", path: "." }},
  "src/main.rs:1: ok\n\n[Some lines truncated to 500 chars. Use read tool to see full lines]"
);
const grepNoticePreservedWhenClean = res("grep", {{ pattern: "x", path: "." }},
  "src/main.rs:1: ok\n\n[50 matches limit reached. Use limit=100 for more, or refine pattern]"
);
const findNoticeOracleDropped = res("find", {{ pattern: "*", path: "." }},
  "src/main.rs\n.env\n\n[50 results limit reached. Use limit=100 for more, or refine pattern]"
);
const findNoticeKbDropped = res("find", {{ pattern: "*", path: "." }},
  "src/main.rs\n.env\n\n[50KB limit reached]"
);
const findNoticePreservedClean = res("find", {{ pattern: "*", path: "." }},
  "src/main.rs\n\n[50 results limit reached. Use limit=100 for more, or refine pattern]"
);
const lsNoticeOracleDropped = res("ls", {{ path: "." }},
  "src/\n.git/\n\n[10 entries limit reached. Use limit=20 for more]"
);
const lsNoticePreservedClean = res("ls", {{ path: "." }},
  "src/\n\n[10 entries limit reached. Use limit=20 for more]"
);

const multiBlockOracle = h.tool_result({{
  toolName: "grep",
  input: {{ pattern: "x", path: "." }},
  content: [
    {{ type: "text", text: "src/main.rs:1: a\n.env:1: b\n\n[50 matches limit reached]" }},
    {{ type: "text", text: "src/url.rs:1: c\n\n[10 matches limit reached]" }},
  ],
  isError: false,
}}, ctx);

fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  singleInnerSplit,
  singleInnerAllBad,
  benignGrep: benignGrep === undefined ? null : benignGrep,
  grepNoticeOracleDroppedSecret,
  grepNoticeOracleDroppedUnparseable,
  grepNoticeTruncPreservedClean: grepNoticeTruncPreservedClean === undefined ? null : grepNoticeTruncPreservedClean,
  grepNoticePreservedWhenClean: grepNoticePreservedWhenClean === undefined ? null : grepNoticePreservedWhenClean,
  findNoticeOracleDropped,
  findNoticeKbDropped,
  findNoticePreservedClean: findNoticePreservedClean === undefined ? null : findNoticePreservedClean,
  lsNoticeOracleDropped,
  lsNoticePreservedClean: lsNoticePreservedClean === undefined ? null : lsNoticePreservedClean,
  multiBlockOracle,
}}));"#
    );

    let (_, res) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert_eq!(
        res["singleInnerSplit"]["content"][0]["text"],
        "m1.md:2: discusses .env:5: ok\nm1.md:3: safe line"
    );
    assert_eq!(
        res["singleInnerAllBad"]["content"][0]["text"],
        "No matches found"
    );
    assert!(
        res["benignGrep"].is_null(),
        "benign grep lines with // or \\t and :N: should stay unmodified: {}",
        res["benignGrep"]
    );
    assert_eq!(
        res["grepNoticeOracleDroppedSecret"]["content"][0]["text"],
        "src/main.rs:1: ok"
    );
    assert!(res["grepNoticeOracleDroppedSecret"]["details"].is_null());
    assert_eq!(
        res["grepNoticeOracleDroppedUnparseable"]["content"][0]["text"],
        "src/main.rs:1: ok"
    );
    assert!(res["grepNoticeTruncPreservedClean"].is_null());
    assert!(res["grepNoticePreservedWhenClean"].is_null());
    assert_eq!(
        res["findNoticeOracleDropped"]["content"][0]["text"],
        "src/main.rs"
    );
    assert!(res["findNoticeOracleDropped"]["details"].is_null());
    assert_eq!(
        res["findNoticeKbDropped"]["content"][0]["text"],
        "src/main.rs"
    );
    assert!(res["findNoticePreservedClean"].is_null());
    assert_eq!(res["lsNoticeOracleDropped"]["content"][0]["text"], "src/");
    assert!(res["lsNoticeOracleDropped"]["details"].is_null());
    assert!(res["lsNoticePreservedClean"].is_null());
    assert_eq!(
        res["multiBlockOracle"]["content"][0]["text"],
        "src/main.rs:1: a"
    );
    assert_eq!(
        res["multiBlockOracle"]["content"][1]["text"],
        "src/url.rs:1: c\n\n[10 matches limit reached]"
    );
}
