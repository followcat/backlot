//! Integration tests for `pi_guard` loop-breaker handling (`tool_execution_end`,
//! `agent_settled`, OSC 7501 scrub/output, and turn reset).

use std::fs;

use super::pi_guard_tests::{run_loaded_guard, write_guard};
use crate::test_support::TestDir;

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("bad b64 byte: {c}"),
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.as_bytes().as_chunks::<4>().0 {
        let (x, y) = (val(c[0]), val(c[1]));
        out.push((x << 2) | (y >> 4));
        if c[2] != b'=' {
            out.push((y << 4) | (val(c[2]) >> 2));
        }
        if c[3] != b'=' {
            out.push((val(c[2]) << 6) | val(c[3]));
        }
    }
    out
}

#[test]
fn guard_loop_breaker_aborts_resets_and_emits_scrubbed_osc_7501() {
    let dir = TestDir::new("bl-pi-guard-loop9368");
    let worktree = dir.join("work");
    fs::create_dir_all(&worktree).unwrap();
    let (guard, _) = write_guard(&dir, &worktree, &worktree);
    let body = format!(
        r#"let aborted = 0;
const ctx = {{ cwd: {:?}, abort() {{ aborted += 1; }} }};
const fail = (t) => h.tool_execution_end({{ toolName: "bash", isError: true, result: {{ content: [{{ type: "text", text: t }}] }} }}, ctx);
const ok = () => h.tool_execution_end({{ toolName: "bash", isError: false, result: {{ content: [{{ type: "text", text: "ok" }}] }} }}, ctx);
for (let i = 0; i < 4; i++) fail("err1");
ok();
for (let i = 0; i < 4; i++) fail("err1");
h.input({{}}, ctx);
for (let i = 0; i < 4; i++) fail("err1");
const abortedBeforeFifth = aborted;
const dirtyErr = "boom\x1b[31m\x7f\u0085\u009b-" + "é".repeat(150);
for (let i = 0; i < 5; i++) fail(dirtyErr);
const abortedOnFifth = aborted;
const racingCall = h.tool_call({{ toolName: "bash", input: {{ command: "git status" }} }}, ctx);
let syncWrites = 0, counting = false;
const origWrite = process.stdout.write.bind(process.stdout);
process.stdout.write = (...a) => ((syncWrites += counting ? 1 : 0), origWrite(...a));
counting = true;
h.agent_settled({{}}, ctx);
counting = false;
const syncBeforeImmediate = syncWrites;
await new Promise((r) => setImmediate(r));
h.agent_settled({{}}, ctx);
await new Promise((r) => setImmediate(r));
const postSettledCall = h.tool_call({{ toolName: "bash", input: {{ command: "git status" }} }}, ctx);
h.input({{}}, ctx);
const afterResetCall = h.tool_call({{ toolName: "bash", input: {{ command: "git status" }} }}, ctx);
fs.writeFileSync(process.env.DRIVER_OUT, JSON.stringify({{
  abortedBeforeFifth, abortedOnFifth, racingCall, syncBeforeImmediate, postSettledCall, afterResetCall
}}));"#,
        worktree.to_string_lossy(),
    );
    let (stdout_no_env, res_no_env) = run_loaded_guard(&dir, &guard, &body, &[]);
    assert!(stdout_no_env.is_empty(), "must stay quiet without env");
    assert!(res_no_env["postSettledCall"].is_null());

    let (stdout, res) = run_loaded_guard(&dir, &guard, &body, &[("PI_PROGRAM_STATUS", "1")]);
    assert_eq!(res["abortedBeforeFifth"], 0);
    assert_eq!(res["abortedOnFifth"], 1);
    assert_eq!(res["racingCall"]["block"], true);
    assert_eq!(res["syncBeforeImmediate"], 0);
    assert!(res["postSettledCall"].is_null());
    assert!(res["afterResetCall"].is_null());

    let out_str = String::from_utf8(stdout).unwrap();
    let prefix = "\x1b]7501;state=error:app=pi:msg=";
    let suffix = "\x1b\\";
    assert_eq!(out_str.matches(prefix).count(), 1, "dup frame: {out_str:?}");
    assert!(out_str.starts_with(prefix), "bad osc frame: {out_str:?}");
    assert!(out_str.ends_with(suffix), "bad osc frame: {out_str:?}");
    let b64 = &out_str[prefix.len()..out_str.len() - suffix.len()];
    let decoded = String::from_utf8(b64_decode(b64)).unwrap();
    assert!(decoded.len() <= 2048, "msg too long: {}", decoded.len());
    assert!(
        !decoded
            .chars()
            .any(|c| ('\u{0000}'..='\u{001f}').contains(&c)
                || ('\u{007f}'..='\u{009f}').contains(&c)),
        "control char survived scrub: {decoded:?}"
    );
}
