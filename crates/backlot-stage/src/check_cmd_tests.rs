//! CLI tests for `backlot check-run [<name>]`: execution in actor task
//! and director integration work areas, log persistence and rotation,
//! output caps, failure markers, exit codes, and zero ledger events.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use crate::cli::{Env, Fail, maybe_run};
use crate::cli_testkit::*;

fn with_path(mut env: Env) -> Env {
    if let Ok(path) = std::env::var("PATH") {
        env.vars.insert("PATH".into(), path);
    }
    env
}

fn setup_studio(checks_toml: &str) -> (Scratch, Env) {
    let (scratch, env) = scratch();
    let env = with_path(env);
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}\n{checks_toml}"),
    );
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let req = fixture(&scratch, "req.md", "# requirement\nbuild the shop\n");
    ok(
        &env,
        &format!("req revise --file {req} --summary first-cut --as producer"),
    );
    ok(&env, "plan request --as producer");
    let plan = fixture(&scratch, "plan.md", "# plan\n");
    ok(
        &env,
        &format!("plan publish --kind plan --file {plan} --as writer"),
    );
    let acc = fixture(&scratch, "acc.md", "# acceptance\n");
    ok(
        &env,
        &format!("plan publish --kind acceptance --file {acc} --as writer"),
    );
    let disp = fixture(&scratch, "dispatch.md", "director: go\n");
    ok(&env, &format!("dispatch --file {disp} --as producer"));
    ok(
        &env,
        &format!("task new --title cart --kind feature --acceptance-file {acc} --as director"),
    );
    ok(
        &env,
        "cast --task t1 --actor actor-a --reason strongest --as director",
    );
    (scratch, env)
}

fn event_count(scratch: &Scratch) -> usize {
    let sdir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    crate::store::load_events(&sdir).unwrap().0.len()
}

fn check_logs(scratch: &Scratch, role: &str) -> Vec<std::path::PathBuf> {
    let dir = crate::store::studio_dir(&scratch.dir, "acme-shop")
        .join("roles")
        .join(role)
        .join("check-runs");
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();
    files.sort();
    files
}

fn integration_area(scratch: &Scratch) -> std::path::PathBuf {
    let area = crate::store::studio_dir(&scratch.dir, "acme-shop")
        .join("work")
        .join("integration");
    fs::create_dir_all(&area).unwrap();
    area
}

#[test]
fn help_documents_no_ledger_recording_and_no_arbitrary_commands() {
    let (_scratch, env) = scratch();
    let help = ok(&env, "check-run --help");
    assert!(help.contains("events.jsonl"), "missing ledger note: {help}");
    assert!(
        help.contains("nothing") || help.contains("Records nothing"),
        "missing zero-recording statement: {help}"
    );
    assert_eq!(
        maybe_run(&["check-run".into(), "--help".into()]),
        Some(ExitCode::SUCCESS)
    );
}

#[test]
fn rejects_arbitrary_command_separator() {
    let (_scratch, env) = scratch();
    let msg = usage(&env, "check-run -- echo hi");
    assert!(
        msg.contains("arbitrary commands") || msg.contains("declared"),
        "expected refusal for `-- <cmd>`: {msg}"
    );
}

#[test]
fn runs_all_checks_in_declared_order_and_appends_zero_events() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "lint"
run = "printf 'lint line 1\\nlint ok\\n' > check-order.txt && cat check-order.txt && pwd"
timeout_s = 30

[[checks]]
name = "unit"
run = "echo running-after-lint >> check-order.txt && cat check-order.txt"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");
    let before_events = event_count(&scratch);

    let out = ok(&env, "check-run --as actor-t1-c1");

    assert_eq!(
        event_count(&scratch),
        before_events,
        "check-run must record nothing in events.jsonl"
    );

    let lint_pos = out.find("lint").expect("output names lint");
    let unit_pos = out.find("unit").expect("output names unit");
    assert!(
        lint_pos < unit_pos,
        "checks must print in declared order: {out}"
    );

    let order_file = fs::read_to_string(work.join("check-order.txt")).unwrap();
    assert!(
        order_file.contains("lint ok\nrunning-after-lint\n"),
        "lint must execute before unit in the work area: {order_file}"
    );

    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(logs.len(), 2, "expected 2 logs, got {logs:?}");
    let names: Vec<String> = logs
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n.ends_with("-lint.log")), "{names:?}");
    assert!(names.iter().any(|n| n.ends_with("-unit.log")), "{names:?}");
    for log in &logs {
        assert!(
            out.contains(&log.to_string_lossy().into_owned()),
            "output must include full log path {}: {out}",
            log.display()
        );
    }
    let unit_log = fs::read_to_string(
        logs.iter()
            .find(|p| p.to_string_lossy().ends_with("-unit.log"))
            .unwrap(),
    )
    .unwrap();
    assert!(unit_log.contains("running-after-lint"), "{unit_log}");
    let work_canon = fs::canonicalize(&work).unwrap_or_else(|_| work.clone());
    let work_text = work_canon.to_string_lossy().into_owned();
    let lint_log = fs::read_to_string(
        logs.iter()
            .find(|p| p.to_string_lossy().ends_with("-lint.log"))
            .unwrap(),
    )
    .unwrap();
    assert!(
        lint_log.contains(&work_text),
        "the raw log keeps the work area: {lint_log}"
    );
}

#[test]
fn runs_single_named_check_and_refuses_unknown_name() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "lint"
run = "touch lint-ran"
timeout_s = 30

[[checks]]
name = "unit"
run = "echo unit-ok && touch unit-ran"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");
    let before_events = event_count(&scratch);

    let out = ok(&env, "check-run unit --as actor-t1-c1");
    assert!(out.contains("unit"), "{out}");
    assert!(!work.join("lint-ran").exists(), "lint must not run");
    assert!(work.join("unit-ran").exists(), "unit must run");
    assert_eq!(check_logs(&scratch, "actor-t1-c1").len(), 1);

    let err = refused(&env, "check-run nope --as actor-t1-c1");
    assert!(err.contains("nope"), "{err}");
    assert_eq!(event_count(&scratch), before_events);
}

#[test]
fn failing_check_caps_summary_tail_and_total_output_at_6kb_and_exits_nonzero() {
    // Emit 100 failing marker lines + 70 trailing lines + a 10 KiB line so all caps trigger.
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "failing"
run = '''i=1; while [ $i -le 50 ]; do echo "FAILED case-$i"; echo "error case-$i"; i=$((i+1)); done; echo "panicked at main"; echo "Error: boom"; echo "✗ assertion"; echo "failures:"; i=1; while [ $i -le 70 ]; do echo "tail-line-$i"; i=$((i+1)); done; printf 'tail-final-%0*d\n' 10000 1; exit 2'''
timeout_s = 30

[[checks]]
name = "passing"
run = "echo second-check-ok"
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");
    let before_events = event_count(&scratch);

    let err = match run(
        &["check-run".into(), "--as".into(), "actor-t1-c1".into()],
        &env,
    ) {
        Err(Fail::Refused(msg)) => msg,
        other => panic!("expected Fail::Refused on failing check, got {other:?}"),
    };

    assert_eq!(event_count(&scratch), before_events);
    // Both checks must run and be printed: one FAIL block plus one PASS line.
    assert!(err.contains("failing"), "{err}");
    assert!(err.contains("passing"), "{err}");
    assert!(err.contains("exit 2") || err.contains("FAIL"), "{err}");

    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(logs.len(), 2, "{logs:?}");
    let fail_log = logs
        .iter()
        .find(|p| p.to_string_lossy().ends_with("-failing.log"))
        .unwrap();
    let pass_log = logs
        .iter()
        .find(|p| p.to_string_lossy().ends_with("-passing.log"))
        .unwrap();
    assert!(
        err.contains(&fail_log.to_string_lossy().into_owned()),
        "{err}"
    );
    assert!(
        err.contains(&pass_log.to_string_lossy().into_owned()),
        "{err}"
    );

    // Full raw log must contain everything (> 10 KB), un-truncated.
    let raw = fs::read_to_string(fail_log).unwrap();
    assert!(
        raw.len() > 10_000,
        "raw log should keep full output: {}",
        raw.len()
    );
    assert!(raw.contains("FAILED case-1"));
    assert!(raw.contains("FAILED case-50"));

    // Each compact block stays within the FAIL line and byte caps.
    let split_idx = err.find("\ncheck passing").unwrap();
    let first_block = &err[..split_idx];
    let second_block = &err[split_idx + 1..];
    assert!(
        first_block.len() <= 2_048,
        "FAIL block exceeded 2048 bytes: {}",
        first_block.len()
    );
    assert!(
        first_block.lines().count() <= 25,
        "FAIL block exceeded 25 lines: {}",
        first_block.lines().count()
    );
    assert_eq!(
        second_block.trim_end().lines().count(),
        1,
        "PASS block is one line: {second_block}"
    );

    // At most 40 marker lines in the failure excerpt (compact keeps 10).
    let marker_count = first_block
        .lines()
        .filter(|l| l.starts_with("FAILED case-") || l.starts_with("error case-"))
        .count();
    assert!(
        marker_count <= 40,
        "expected <= 40 marker lines, got {marker_count}"
    );
}

#[test]
fn verbose_fail_keeps_the_detailed_6kb_cap_and_the_log_path() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "huge"
run = '''i=1; while [ $i -le 150 ]; do echo "FAILED huge-case-$i with more detail"; i=$((i+1)); done; printf 'tail-%0*d\n' 10000 1; exit 3'''
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");
    let err = refused(&env, "check-run --verbose --as actor-t1-c1");
    assert!(
        err.len() <= 6_144,
        "verbose report exceeded 6 KiB: {}",
        err.len()
    );
    assert!(err.contains("(in "), "verbose header keeps the work area");
    assert!(err.contains("failure summary"), "{err}");
    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(
        err.contains(&logs[0].to_string_lossy().into_owned()),
        "{err}"
    );
    assert!(err.ends_with(&logs[0].to_string_lossy().into_owned()));
}

#[test]
fn failure_summary_includes_all_six_marker_kinds_and_tail_60_lines() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "markers"
run = '''echo 'early FAILED'; echo 'early error'; echo 'early panicked'; echo 'early Error: detail'; echo 'early ✗ red'; echo 'early failures:'; i=1; while [ $i -le 75 ]; do echo "line-$i"; i=$((i+1)); done; exit 1'''
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");

    let err = refused(&env, "check-run --verbose --as actor-t1-c1");
    for marker in [
        "early FAILED",
        "early error",
        "early panicked",
        "early Error: detail",
        "early ✗ red",
        "early failures:",
    ] {
        assert!(
            err.contains(marker),
            "missing failure marker `{marker}`: {err}"
        );
    }
    assert!(err.contains("line-75"), "missing tail end: {err}");
    assert!(
        err.contains("line-16"),
        "tail should keep last 60 lines: {err}"
    );
    assert!(
        !err.contains("line-10\n"),
        "tail must exclude lines older than 60: {err}"
    );
}

#[test]
fn expect_mismatch_and_timeout_exit_nonzero() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "guarded"
run = "echo ran 1 test"
timeout_s = 30
expect = "ran [0-9]+ tests"
min_matches = 2

[[checks]]
name = "slow"
run = "sleep 5"
timeout_s = 1
"#,
    );
    let _work = actor_area(&scratch, "t1");

    let err_expect = refused(&env, "check-run guarded --as actor-t1-c1");
    assert!(
        err_expect.contains("guarded")
            && (err_expect.contains("expect") || err_expect.contains("match")),
        "{err_expect}"
    );

    let err_timeout = refused(&env, "check-run slow --as actor-t1-c1");
    assert!(
        err_timeout.contains("slow") && err_timeout.contains("timed out"),
        "{err_timeout}"
    );
}

#[test]
fn rotates_logs_keeping_newest_twenty_per_role() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "okcheck"
run = "echo ok"
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");
    let log_dir = crate::store::studio_dir(&scratch.dir, "acme-shop")
        .join("roles")
        .join("actor-t1-c1")
        .join("check-runs");
    fs::create_dir_all(&log_dir).unwrap();
    // Seed 22 old logs with low timestamps.
    for i in 1000..1022 {
        fs::write(
            log_dir.join(format!("{i}-okcheck.log")),
            format!("old-{i}\n"),
        )
        .unwrap();
    }

    ok(&env, "check-run --as actor-t1-c1");

    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(
        logs.len(),
        20,
        "expected rotation down to 20 files: {logs:?}"
    );
    let names: Vec<String> = logs
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(!names.contains(&"1000-okcheck.log".to_string()));
    assert!(!names.contains(&"1001-okcheck.log".to_string()));
    assert!(!names.contains(&"1002-okcheck.log".to_string()));
    assert!(names.contains(&"1003-okcheck.log".to_string()));
}

#[test]
fn director_runs_in_integration_work_area_and_check_env_strips_secrets() {
    let (scratch, env) = scratch();
    let mut env = with_path(env);
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!(
            "design_gate = \"off\"\ncheck_env = [\"PUBLIC_FLAG\"]\n{CAST_TOML}\n\
             [[checks]]\nname = \"envcheck\"\nrun = \"pwd && echo pub=${{PUBLIC_FLAG:-unset}} sec=${{SECRET_TOKEN:-unset}}\"\ntimeout_s = 30\n"
        ),
    );
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    env.vars.insert("PUBLIC_FLAG".into(), "visible".into());
    env.vars.insert("SECRET_TOKEN".into(), "leaked".into());
    let integration = integration_area(&scratch);

    let out = ok(&env, "check-run --as director");
    assert_eq!(out.trim_end().lines().count(), 1, "compact PASS: {out}");
    let logs = check_logs(&scratch, "director");
    assert_eq!(logs.len(), 1);
    let raw = fs::read_to_string(&logs[0]).unwrap();
    let integration_canon = fs::canonicalize(&integration).unwrap_or_else(|_| integration.clone());
    assert!(
        raw.contains(&integration_canon.to_string_lossy().into_owned()),
        "director must run inside work/integration: {raw}"
    );
    assert!(raw.contains("pub=visible"), "check_env missing: {raw}");
    assert!(raw.contains("sec=unset"), "non-check env leaked: {raw}");
}

#[test]
fn refuses_outside_a_work_area() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "unit"
run = "echo ok"
timeout_s = 30
"#,
    );
    // Roles without a task/integration work area must be refused.
    for role in ["user", "producer", "writer", "supervisor"] {
        let msg = refused(&env, &format!("check-run --as {role}"));
        assert!(
            msg.contains("work area"),
            "expected work-area refusal for {role}: {msg}"
        );
    }
    // Even actor/director must be refused if their work area directory does not exist yet.
    let msg_actor = refused(&env, "check-run --as actor-t1-c1");
    assert!(msg_actor.contains("work area"), "{msg_actor}");
    let msg_dir = refused(&env, "check-run --as director");
    assert!(msg_dir.contains("work area"), "{msg_dir}");
    let _ = Path::new(&scratch.dir.as_ref());
}

#[test]
fn check_run_subset_quotes_metacharacters_literally() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "echoarg"
run = "printf '[%s]\\n'"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");
    let before_events = event_count(&scratch);

    let out = run(
        &[
            "check-run".into(),
            "echoarg".into(),
            "--verbose".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "a;touch pwned1".into(),
            "b|cat".into(),
            "$(touch pwned2)".into(),
            "it's ok".into(),
            "two words".into(),
        ],
        &env,
    )
    .expect("quoted subset arguments must run cleanly");

    assert_eq!(event_count(&scratch), before_events);
    assert!(!work.join("pwned1").exists(), "shell ; executed");
    assert!(!work.join("pwned2").exists(), "shell $() executed");
    assert!(out.contains("[a;touch pwned1]"), "{out}");
    assert!(out.contains("[b|cat]"), "{out}");
    assert!(out.contains("[$(touch pwned2)]"), "{out}");
    assert!(out.contains("[it's ok]"), "{out}");
    assert!(out.contains("[two words]"), "{out}");
}

#[test]
fn check_run_subset_inserts_before_trailing_dash_and_refuses_rustc_flags() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "passthrough"
run = "echo prefix -- suffix"
timeout_s = 30

[[checks]]
name = "clippylike"
run = "echo clippy -- -D warnings"
timeout_s = 30

[[checks]]
name = "clippylong"
run = "echo clippy -- --deny warnings"
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");

    let out = run(
        &[
            "check-run".into(),
            "passthrough".into(),
            "--verbose".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "my_case".into(),
            "other_case".into(),
        ],
        &env,
    )
    .expect("subset before trailing -- must pass");
    assert!(out.contains("prefix my_case other_case -- suffix"), "{out}");

    let err = match run(
        &[
            "check-run".into(),
            "clippylike".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "pkg".into(),
        ],
        &env,
    ) {
        Err(Fail::Refused(msg)) => msg,
        other => panic!("expected Fail::Refused on trailing -D flags, got {other:?}"),
    };
    assert!(
        err.contains("--") || err.contains("rustc") || err.contains("-D"),
        "{err}"
    );

    let err = run(
        &[
            "check-run".into(),
            "clippylong".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "pkg".into(),
        ],
        &env,
    );
    assert!(matches!(err, Err(Fail::Refused(_))), "{err:?}");

    for lint_cmd in [
        "echo clippy -- --warn clippy::all",
        "echo clippy -- --allow=warnings",
        "echo clippy -- --forbid unsafe_code",
    ] {
        let res = crate::check_subset::build_command(lint_cmd, &["pkg".into()], &scratch.dir);
        assert!(matches!(res, Err(Fail::Refused(_))), "{lint_cmd}: {res:?}");
    }
}

#[test]
fn check_run_subset_rejects_empty_limit_control_bare_and_compound() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "echoarg"
run = "printf '%s\\n'"
timeout_s = 30

[[checks]]
name = "compound"
run = "echo a && echo b"
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");

    // Bare `backlot check-run -- <cmd>` remains refused as a usage error.
    let err = run(
        &[
            "check-run".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "echo".into(),
            "hi".into(),
        ],
        &env,
    );
    assert!(matches!(err, Err(Fail::Usage(_))), "{err:?}");

    // Empty subset after `--` is rejected as a usage error.
    let err = run(
        &[
            "check-run".into(),
            "echoarg".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
        ],
        &env,
    );
    assert!(matches!(err, Err(Fail::Usage(_))), "{err:?}");

    // Unknown check with subset stays refused.
    let err = run(
        &[
            "check-run".into(),
            "nope".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "foo".into(),
        ],
        &env,
    );
    assert!(matches!(err, Err(Fail::Refused(_))), "{err:?}");

    // > 64 subset arguments refused.
    let mut over = vec![
        "check-run".into(),
        "echoarg".into(),
        "--as".into(),
        "actor-t1-c1".into(),
        "--".into(),
    ];
    for i in 0..65 {
        over.push(format!("arg{i}"));
    }
    let err = run(&over, &env);
    assert!(matches!(err, Err(Fail::Refused(_))), "{err:?}");

    // Control characters refused.
    for bad_ctl in ["bad\narg", "bad\rarg", "bad\0arg"] {
        let err = run(
            &[
                "check-run".into(),
                "echoarg".into(),
                "--as".into(),
                "actor-t1-c1".into(),
                "--".into(),
                bad_ctl.into(),
            ],
            &env,
        );
        assert!(matches!(err, Err(Fail::Refused(_))), "{bad_ctl:?}: {err:?}");
    }

    // Compound shell commands with subset refused with a clear message.
    let err = match run(
        &[
            "check-run".into(),
            "compound".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "sub".into(),
        ],
        &env,
    ) {
        Err(Fail::Refused(msg)) => msg,
        other => panic!("expected Fail::Refused on compound check, got {other:?}"),
    };
    assert!(err.contains("compound") && err.contains("subset"), "{err}");
    for cmd in [
        "echo a; echo b",
        "echo a | cat",
        "echo a > out.txt",
        "cat < in.txt",
        "echo `id`",
        "echo $(id)",
    ] {
        let res = crate::check_subset::build_command(cmd, &["sub".into()], &scratch.dir);
        assert!(
            matches!(&res, Err(Fail::Refused(m)) if m.contains("compound") && m.contains("subset")),
            "{cmd}: {res:?}"
        );
    }

    // Defensive guard in check_cmd::run refuses nameless check with subset args.
    let err = crate::check_cmd::run(
        &crate::args::Common {
            role: Some("actor-t1-c1".into()),
            ..Default::default()
        },
        &env,
        &scratch.dir,
        None,
        &["sub".into()],
        false,
    );
    assert!(matches!(err, Err(Fail::Refused(_))), "{err:?}");

    // Relative work_area works via canonical_root and still refuses `..`.
    let rel_ok = crate::check_subset::build_command("echo", &[".".into()], Path::new("."))
        .expect("relative work_area `.` must canonicalize cleanly");
    assert_eq!(rel_ok, "echo '.'");
    let rel_err = crate::check_subset::build_command("echo", &["..".into()], Path::new("."));
    assert!(matches!(rel_err, Err(Fail::Refused(_))), "{rel_err:?}");
}

#[test]
fn check_run_subset_rejects_escape_flags_and_path_escapes_while_allowing_work_area() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "echoarg"
run = "printf '%s\\n'"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");
    fs::create_dir_all(work.join("tests")).unwrap();
    fs::write(work.join("tests/case.rs"), "// test\n").unwrap();

    // Valid in-workarea relative path and normal flags pass.
    let ok_out = run(
        &[
            "check-run".into(),
            "echoarg".into(),
            "--verbose".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
            "tests/case.rs".into(),
            "-Itests".into(),
            "-p".into(),
            "backlot-stage".into(),
            "--test-threads=1".into(),
        ],
        &env,
    )
    .expect("in-workarea relative path must pass");
    assert!(ok_out.contains("tests/case.rs"), "{ok_out}");
    assert!(ok_out.contains("-Itests"), "{ok_out}");

    // Escape flags and attached/equals variants must be refused.
    for bad in [
        vec!["-c", "id"],
        vec!["--command", "id"],
        vec!["--command=id"],
        vec!["--exec", "id"],
        vec!["--exec=id"],
        vec!["-exec", "id"],
        vec!["-exec=id"],
        vec!["--confcutdir=/tmp"],
        vec!["-o", "x"],
        vec!["-ox=1"],
        vec!["--override-ini=x"],
        vec!["--manifest-path=Cargo.toml"],
        vec!["--target-dir=/tmp"],
        vec!["--config=foo"],
        vec!["-Zpanic"],
        vec!["--eval=1"],
        vec!["-cid"],
        vec!["-eid"],
        vec!["/etc/passwd"],
        vec!["../outside"],
        vec!["~/secret"],
        vec!["~"],
        vec!["--rootdir=/tmp"],
        vec!["--rootdir", "/tmp"],
        vec!["--rootdir=../outside"],
        vec!["--rootdir/outside"],
        vec!["-C/outside"],
        vec!["-f/outside/Makefile"],
        vec!["-p../outside"],
        vec!["-r/outside"],
        vec!["-I~/secret"],
        vec!["-I~"],
        vec!["-rf/outside"],
        vec!["-rf~/secret"],
        vec!["-p.."],
        vec!["-rf.."],
        vec!["-α.."],
        vec!["-C/outside=foo"],
        vec!["-p..=foo"],
        vec!["--flag=-C/outside"],
        vec!["--flag=-p.."],
        vec!["--flag=~/secret"],
        vec!["tests/../../outside"],
        vec![".."],
    ] {
        let mut argv = vec![
            "check-run".into(),
            "echoarg".into(),
            "--as".into(),
            "actor-t1-c1".into(),
            "--".into(),
        ];
        argv.extend(bad.iter().map(|s| (*s).to_string()));
        let err = run(&argv, &env);
        assert!(matches!(err, Err(Fail::Refused(_))), "for {bad:?}: {err:?}");
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", work.join("escape_link")).unwrap();
        std::os::unix::fs::symlink("/etc", work.join("-escape_link")).unwrap();
        std::os::unix::fs::symlink("/etc", work.join("--escape_link")).unwrap();
        for tok in [
            "escape_link/passwd",
            "-fescape_link/passwd",
            "-fescape_link",
            "-rfescape_link",
            "-αescape_link",
            "-fescape_link=foo",
            "-escape_link",
            "--escape_link",
            "--flag=-escape_link",
        ] {
            let err = run(
                &[
                    "check-run".into(),
                    "echoarg".into(),
                    "--as".into(),
                    "actor-t1-c1".into(),
                    "--".into(),
                    tok.into(),
                ],
                &env,
            );
            assert!(
                matches!(err, Err(Fail::Refused(_))),
                "symlink escape {tok}: {err:?}"
            );
        }
    }
}

// S7-4b: default output is file-backed and compact; `--verbose` keeps
// the detailed report. RED before the compact renderer lands.

fn actor_area(scratch: &Scratch, task: &str) -> std::path::PathBuf {
    let area = crate::store::studio_dir(&scratch.dir, "acme-shop")
        .join("work")
        .join(task);
    fs::create_dir_all(&area).unwrap();
    area
}

#[test]
fn compact_pass_prints_one_line_and_the_full_log_keeps_the_work_area() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "one"
run = "pwd && echo first-body-line && echo second-body-line"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");

    let out = ok(&env, "check-run one --as actor-t1-c1");
    assert_eq!(
        out.trim_end().lines().count(),
        1,
        "default PASS is one line: {out}"
    );
    assert!(
        out.starts_with("check one: pass (exit 0, "),
        "compact pass header: {out}"
    );
    assert!(out.contains(" — log: "), "log path on the line: {out}");
    assert!(
        !out.contains("first-body-line") && !out.contains("last 3 lines"),
        "raw output must not be inlined: {out}"
    );

    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(
        out.contains(&logs[0].to_string_lossy().into_owned()),
        "the one line names the saved log: {out}"
    );
    let raw = fs::read_to_string(&logs[0]).unwrap();
    let work_canon = fs::canonicalize(&work).unwrap_or_else(|_| work.clone());
    assert!(
        raw.contains(&work_canon.to_string_lossy().into_owned()),
        "the raw log keeps the work area: {raw}"
    );
    assert!(raw.contains("second-body-line"), "{raw}");
}

#[test]
fn compact_fail_caps_multibyte_output_at_25_lines_and_2kb_with_log_last() {
    // > 2 KiB of multibyte output, a long multibyte marker line and an
    // overlong tail so the byte cap and the line cap both trigger.
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "ko"
run = '''i=1; while [ $i -le 40 ]; do echo "FAILED 失敗 case-$i 尾部"; i=$((i+1)); done; printf '✗ '; i=1; while [ $i -le 300 ]; do printf '失敗'; i=$((i+1)); done; printf '\n'; echo 'tail end ✗ 最後'; exit 1'''
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch, "t1");

    let err = refused(&env, "check-run ko --as actor-t1-c1");
    assert!(
        err.lines().count() <= 25,
        "compact FAIL has <= 25 lines, got {}: {err}",
        err.lines().count()
    );
    assert!(
        err.len() <= 2_048,
        "compact FAIL has <= 2048 bytes, got {}: {err}",
        err.len()
    );
    assert!(
        err.lines().last().unwrap_or("").starts_with("log: "),
        "log path is the final line: {err}"
    );

    let logs = check_logs(&scratch, "actor-t1-c1");
    assert_eq!(logs.len(), 1, "{logs:?}");
    let raw = fs::read_to_string(&logs[0]).unwrap();
    assert!(raw.len() > 2_048, "raw log keeps the full output: {raw}");
    assert!(raw.contains("FAILED 失敗 case-40"), "{raw}");
    assert!(raw.contains("tail end ✗ 最後"), "{raw}");
}

#[test]
fn verbose_prints_the_detailed_header_tail_and_work_area() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "one"
run = "pwd && echo first-body-line && echo second-body-line"
timeout_s = 30
"#,
    );
    let work = actor_area(&scratch, "t1");

    let out = ok(&env, "check-run one --verbose --as actor-t1-c1");
    assert!(
        out.contains(&work.to_string_lossy().into_owned()),
        "verbose header keeps the work area: {out}"
    );
    assert!(out.contains("last 3 lines:"), "{out}");
    assert!(out.contains("second-body-line"), "{out}");
    assert!(out.contains("log: "), "{out}");

    // The flag also works before the optional check name.
    let out_before = ok(&env, "check-run --verbose one --as actor-t1-c1");
    assert!(out_before.contains("second-body-line"), "{out_before}");

    // `--verbose` is only a flag before `--`; after it, it is a subset
    // argument passed to the declared check verbatim.
    let (scratch2, env2) = setup_studio(
        r#"
[[checks]]
name = "echoarg"
run = "printf '[%s]\\n'"
timeout_s = 30
"#,
    );
    let _work = actor_area(&scratch2, "t1");
    ok(&env2, "check-run echoarg --as actor-t1-c1 -- --verbose");
    let logs = check_logs(&scratch2, "actor-t1-c1");
    assert_eq!(logs.len(), 1, "{logs:?}");
    let raw = fs::read_to_string(&logs[0]).unwrap();
    assert!(raw.contains("[--verbose]"), "subset arg passed: {raw}");
}

#[test]
fn expect_scans_the_full_raw_output_beyond_the_compact_cap() {
    let (scratch, env) = setup_studio(
        r#"
[[checks]]
name = "long"
run = '''i=1; while [ $i -le 150 ]; do echo "filler line $i 填充"; i=$((i+1)); done; echo 'needle 7 tests' '''
timeout_s = 30
expect = "needle [0-9]+ tests"
min_matches = 1
"#,
    );
    let _work = actor_area(&scratch, "t1");

    let out = ok(&env, "check-run long --as actor-t1-c1");
    assert_eq!(
        out.trim_end().lines().count(),
        1,
        "a match beyond the cap still passes: {out}"
    );
    let logs = check_logs(&scratch, "actor-t1-c1");
    let raw = fs::read_to_string(&logs[0]).unwrap();
    assert!(raw.len() > 2_048, "raw output is long: {raw}");
    assert!(raw.contains("needle 7 tests"), "{raw}");
}
