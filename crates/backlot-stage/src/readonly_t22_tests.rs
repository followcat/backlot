//! Fail-first regression and live probe tests for `t22` (`AD-12`):
//! 1. `tree` attached short-option values (`NoAttachedValue`).
//! 2. `ps -e` silent BSD-fallback environment leak allowlist.
//! 3. `tail` obsolete `+`-prefixed token refusal before `--`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::Env;
use crate::hook::run_io_env;
#[cfg(target_os = "linux")]
use crate::readonly_cmd::check_command;

use super::readonly_t15_t16_tests::{allow, deny, setup};

fn pi_hook_cancel(work: &Path, home: &Path, cmd: &str) -> bool {
    let wt_s = work.to_string_lossy().into_owned();
    let argv: Vec<String> = ["pi", "--worktree", &wt_s]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut vars = BTreeMap::new();
    vars.insert("HOME".into(), home.to_string_lossy().into_owned());
    let env = Env { vars };
    let payload = json!({
        "cwd": work,
        "tool_call": { "name": "run_commands", "input": { "commands": [cmd] } },
    })
    .to_string();
    let mut inp = payload.as_bytes();
    let mut out = Vec::new();
    let code = run_io_env(
        &argv,
        &env,
        work,
        Duration::from_millis(1500),
        &mut inp,
        &mut out,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let text = String::from_utf8(out).unwrap();
    let val: Value = serde_json::from_str(text.trim())
        .unwrap_or_else(|e| panic!("pi hook emitted invalid JSON `{text}`: {e}"));
    val["cancel"]
        .as_bool()
        .unwrap_or_else(|| panic!("missing bool `cancel` in `{val}`"))
}

#[test]
fn t22_1_tree_short_cluster_attached_values() {
    let fx = setup();
    fs::create_dir_all(fx.work.join("sub")).unwrap();
    fs::write(fx.outside.join("marker.txt"), "OUTSIDE_MARKER\n").unwrap();
    let out_marker = fx.outside.join("marker.txt").to_string_lossy().into_owned();

    let denied = [
        "tree -Lo 1 out.txt".to_string(),
        "tree -L1o out.txt".to_string(),
        "tree -Po x out.txt".to_string(),
        "tree -Io x out.txt".to_string(),
        "tree -Ho . out.txt".to_string(),
        "tree -To t out.txt".to_string(),
        "tree -Pa -- -o out.txt".to_string(),
        "tree -H . -LR 1".to_string(),
        "tree -L 1 -HR .".to_string(),
        "tree -H . -L 1 -PR '*'".to_string(),
        "tree -H . -L 1 -IR none".to_string(),
        "tree -H . -L 1 -TR title".to_string(),
        format!("tree -Ha -- --hintro={out_marker}"),
        format!("tree -Ha -- --houtro={out_marker}"),
        format!("tree -Ia -- --hintro={out_marker} -H ."),
        format!("tree -Pa -- --hintro={out_marker} -H ."),
        format!("tree -Ta -- --hintro={out_marker} -H ."),
    ];
    for cmd in &denied {
        deny(&fx, cmd);
        assert!(
            pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:true for `{cmd}`"
        );
    }

    for cmd in ["tree -L 2 sub", "tree -H . sub", "tree -aH . sub"] {
        allow(&fx, cmd);
        assert!(
            !pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:false for `{cmd}`"
        );
    }
}

#[test]
fn t22_2_ps_dash_e_bsd_fallback_narrowed() {
    let fx = setup();

    // 20 reproduced `t21` BSD-fallback forms plus conflicting/duplicate `-e` shapes.
    let denied = [
        "ps -e -f -o args",
        "ps -ef -o args",
        "ps -efo args",
        "ps -efO pid",
        "ps -e -f --format=args",
        "ps -e -f --format args",
        "ps -e -c -o args",
        "ps -eco args",
        "ps -e -c -O pid",
        "ps -e -c --format=args",
        "ps -e -M -o args",
        "ps -eMo args",
        "ps -e -M -O pid",
        "ps -e -M --format=args",
        "ps -e -H -m",
        "ps -eHm",
        "ps -e -H -T",
        "ps -eHT",
        "ps -e --forest -m",
        "ps -e --forest -T",
        "ps -e -O pid",
        "ps -eO pid",
        "ps -e e",
        "ps -e ax",
        "ps -e 1",
        "ps -e -e",
        "ps -ee",
        "ps -ef -f",
        "ps -eff",
        "ps -e -f -F",
        "ps -e -f -l",
        "ps -e -m -T",
        "ps -eo pid -o comm",
        "ps -eo pid --format=comm",
        "ps -eo pid -c",
        "ps -eo pid -M",
        "ps -e --sort=-e",
        "ps -eo pid --sort -e",
        "ps -e -A",
        "ps -e -a",
        "ps -e -p 1",
        "ps -e --pid 1",
    ];
    for cmd in denied {
        deny(&fx, cmd);
        assert!(
            pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:true for `{cmd}`"
        );
    }

    for cmd in [
        "ps -e",
        "ps -ef",
        "ps -efww",
        "ps -eo pid,comm",
        "ps -e -o pid,comm",
        "ps -e --format=pid,comm",
        "ps --sort -pid -eo pid,comm",
        "ps -p 1 -g 0 -o pid,comm",
        "ps k -pid -o pid,comm",
        "ps -A -f",
        "ps -A -o pid,comm",
    ] {
        allow(&fx, cmd);
        assert!(
            !pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:false for `{cmd}`"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn t22_2_ps_e_live_combinatorial_probe() {
    use std::process::{Child, Command, Stdio};

    struct SleepGuard(Child);
    impl Drop for SleepGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    if !Path::new("/bin/sleep").exists() {
        return;
    }
    let Ok(ver) = Command::new("ps").arg("--version").output() else {
        return;
    };
    if !String::from_utf8_lossy(&ver.stdout).contains("procps-ng") {
        return;
    }

    let fx = setup();
    let token = format!("SYNTH_TEST_VAL_T22_{}", std::process::id());
    let mut child = Command::new("/bin/sleep")
        .arg("60")
        .env_clear()
        .env("SYNTH_TEST_KEY", &token)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn isolated sleep process");
    assert!(child.try_wait().unwrap().is_none(), "sleep must stay live");
    let env_path = format!("/proc/{}/environ", child.id());
    let mut env_len = 0usize;
    let mut env_ready = false;
    for _ in 0..20 {
        let proc_env = fs::read(&env_path).expect("read child environ");
        env_len = proc_env.len();
        if proc_env.windows(token.len()).any(|w| w == token.as_bytes()) {
            env_ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        env_ready,
        "child process missing synthetic env var (environ bytes={env_len})"
    );
    let mut guard = SleepGuard(child);

    let singles: Vec<&str> = [
        "",
        "-e|-A|-a|-d|-N|-f|-F|-l|-j|-M|-c|-y|-P|-L|-H|--forest|-m|-T|-w|-ww|-www",
        "--headers|--no-headers|--cols 120|--columns=120|--width 120|--lines 40|--rows=40",
        "--sort=-pid|--sort=+pid|--sort=-e|--sort bogus|-o args|-o pid,comm",
        "--format=args|--format=pid,comm|--format pid,comm|-O pid",
    ]
    .into_iter()
    .flat_map(|s| s.split('|'))
    .collect();
    let mut cmds: std::collections::BTreeSet<String> = [
        "ps -ee|ps -ef|ps -eff|ps -efw|ps -efww|ps -efwww|ps -efo args|ps -efO pid",
        "ps -e -f -o args|ps -ef -o args|ps -eco args|ps -eMo args|ps -eHm|ps -eHT",
        "ps -eF|ps -el|ps -ej|ps -ew|ps -ef --forest|ps -efww -H|ps -ef --sort=-pid",
        "ps -e -ww -o args|ps -e -ww -o args --forest --sort=-pid",
        "ps -e -f -ww --forest --sort=-pid --no-headers|ps -e --forest -o pid,comm --sort=-pid",
        "ps -e -ww -o pid,comm --no-headers --sort=-pid|ps -e -f --forest --sort=-pid",
        "ps -e -F -ww --forest --sort=-pid|ps -e -l -ww --forest --sort=-pid",
        "ps -e -j -ww --forest --sort=-pid|ps -e --cols 120 --lines 40 -o args --sort bogus",
        "ps -e -w --sort -pid|ps -e -ww --sort=-f",
    ]
    .into_iter()
    .flat_map(|s| s.split('|'))
    .map(str::to_string)
    .collect();
    for &a in &singles {
        for &b in &singles {
            let mut parts = vec!["ps -e"];
            if !a.is_empty() {
                parts.push(a);
            }
            if !b.is_empty() {
                parts.push(b);
            }
            cmds.insert(parts.join(" "));
        }
    }

    let needle_key = b"SYNTH_TEST_KEY";
    let needle_val = token.as_bytes();
    let mut tested_allowed = 0usize;
    let mut leaked = Vec::new();
    for cmd in cmds {
        if check_command(&cmd, &fx.work, &fx.roots, Some(&fx.home)).is_err() {
            continue;
        }
        tested_allowed += 1;
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        let out = Command::new("ps")
            .args(&parts[1..])
            .output()
            .expect("run ps probe");
        let has_leak = out
            .stdout
            .windows(needle_key.len())
            .any(|w| w == needle_key)
            || out
                .stdout
                .windows(needle_val.len())
                .any(|w| w == needle_val);
        drop(out);
        if has_leak {
            leaked.push(cmd);
        }
    }
    assert!(
        guard.0.try_wait().unwrap().is_none(),
        "sleep exited early during probe"
    );
    assert!(
        tested_allowed >= 50,
        "expected broad allowed ps -e probe coverage, tested only {tested_allowed}"
    );
    assert!(
        leaked.is_empty(),
        "allowed `ps -e` command(s) leaked synthetic env: {leaked:?}"
    );
}

#[test]
fn t22_3_tail_plus_obsolete_tokens() {
    let fx = setup();
    fs::write(fx.work.join("in.txt"), "1\n2\n3\n").unwrap();
    fs::write(fx.work.join("+foo"), "plus\n").unwrap();

    let denied = [
        "tail +1f in.txt",
        "tail +f in.txt",
        "tail +0f in.txt",
        "tail +cf in.txt",
        "tail +lf in.txt",
        "tail +bf in.txt",
        "tail +1cf in.txt",
        "tail +1lf in.txt",
        "tail +1bf in.txt",
        "tail +1F in.txt",
        "tail +5 in.txt",
    ];
    for cmd in denied {
        deny(&fx, cmd);
        assert!(
            pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:true for `{cmd}`"
        );
    }

    for cmd in [
        "tail -- +foo",
        "tail ./+foo",
        "tail -n +5 in.txt",
        "tail -n 10 in.txt",
    ] {
        allow(&fx, cmd);
        assert!(
            !pi_hook_cancel(&fx.work, &fx.home, cmd),
            "pi hook must return cancel:false for `{cmd}`"
        );
    }
}
