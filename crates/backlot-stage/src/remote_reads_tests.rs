//! `--remote <host>` read forwarding against a scripted core endpoint:
//! no ssh, no real host, and no local state directory fallback.

use crate::cli::Env;
use crate::remote_test_core::RemoteCore;
use crate::server_fake_core::base_env;
use crate::test_support::TestDir;

fn args(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_string()).collect()
}

fn setup(prefix: &str) -> (TestDir, RemoteCore, Env) {
    let dir = TestDir::new(prefix);
    let core = RemoteCore::spawn(dir.join("hc.sock"), "core-b");
    let mut vars = base_env(&dir);
    vars.insert(
        "BACKLOT_TEST_REMOTE_SOCKET".into(),
        core.socket.to_string_lossy().into_owned(),
    );
    (dir, core, Env { vars })
}

fn assert_run_shape(run: &hc_proto::terminal::RunParams) {
    assert!(run.wait, "the remote command is waited");
    assert!(
        !run.rm,
        "terminal.run leaves the output readable; explicit rm cleans up"
    );
    assert!(run.no_parent);
    assert!(run.no_notify);
    assert_eq!(run.timeout, Some(30.0));
    let line = run.line.as_deref().expect("a shell line");
    assert!(line.contains("command -v backlot"), "{line}");
    assert!(line.contains("backlot is not installed"), "{line}");
    assert!(line.contains("'host-b'"), "{line}");
}

#[test]
fn remote_studio_list_forwards_plain_json_and_archived() {
    let (_dir, core, env) = setup("blrr-list");

    for (extra, output) in [
        (&[][..], "plain-list"),
        (&["--json"][..], "json-list"),
        (&["--archived"][..], "archived-list"),
    ] {
        core.script_run(output, 0);
        let mut argv = vec!["--remote", "host-b", "studio", "list"];
        argv.extend(extra);
        let out = crate::cli_testkit::run_no_role_ancestor(&args(&argv), &env)
            .expect("remote studio list");
        assert_eq!(out, output);
    }

    let runs = core.runs();
    assert_eq!(runs.len(), 3);
    for run in &runs {
        assert_run_shape(run);
        let line = run.line.as_deref().unwrap();
        assert!(line.contains("'studio' 'list'"), "{line}");
        assert!(line.contains("'--session' 'default'"), "{line}");
        assert!(!line.contains("'--remote'"), "{line}");
        assert!(!line.contains("'--as'"), "{line}");
        assert!(!line.contains("'--via'"), "{line}");
        assert!(!line.contains("'--server'"), "{line}");
    }
    assert!(runs[1].line.as_deref().unwrap().contains("'--json'"));
    assert!(runs[2].line.as_deref().unwrap().contains("'--archived'"));
    assert_eq!(core.rms(), ["t1", "t2", "t3"]);
}

#[test]
fn remote_status_records_and_msg_show_forward_with_the_remote_session() {
    let (_dir, core, env) = setup("blrr-reads");

    core.script_run("status-json", 0);
    let out = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "--remote",
            "host-b",
            "--session",
            "work",
            "--studio",
            "acme-shop",
            "--as",
            "user",
            "--via",
            "agent-a",
            "status",
            "--json",
        ]),
        &env,
    )
    .expect("remote status");
    assert_eq!(out, "status-json");

    core.script_run("records-json", 0);
    let out = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "records",
            "--studio=acme-shop",
            "--json",
            "--remote=host-b",
            "--session=work",
            "--as=user",
            "--via=agent-a",
        ]),
        &env,
    )
    .expect("remote records");
    assert_eq!(out, "records-json");

    core.script_run("message-seven", 0);
    let out = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "msg",
            "show",
            "7",
            "--json",
            "--studio",
            "acme-shop",
            "--remote",
            "host-b",
            "--session",
            "work",
        ]),
        &env,
    )
    .expect("remote msg show");
    assert_eq!(out, "message-seven");

    core.script_run("remote status refusal", 2);
    let err = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "status",
            "--studio",
            "acme-shop",
            "--remote",
            "host-b",
            "--session",
            "work",
        ]),
        &env,
    )
    .expect_err("a remote refusal keeps its text");
    assert_eq!(err.message(), "remote status refusal");

    let runs = core.runs();
    assert_eq!(runs.len(), 4);
    for run in &runs {
        assert_run_shape(run);
    }
    let status_line = runs[0].line.as_deref().unwrap();
    assert!(status_line.contains("'status' '--json'"), "{status_line}");
    assert!(
        status_line.contains("'--studio' 'acme-shop'"),
        "{status_line}"
    );
    assert!(status_line.contains("'--session' 'work'"), "{status_line}");
    assert!(!status_line.contains("'--remote'"), "{status_line}");
    assert!(!status_line.contains("'--as'"), "{status_line}");
    assert!(!status_line.contains("'--via'"), "{status_line}");
    assert!(!status_line.contains("'--server'"), "{status_line}");

    let records_line = runs[1].line.as_deref().unwrap();
    assert!(records_line.contains("'records'"), "{records_line}");
    assert!(records_line.contains("'--json'"), "{records_line}");
    assert!(records_line.contains("'--session=work'"), "{records_line}");
    assert!(!records_line.contains("'--as'"), "{records_line}");
    assert!(!records_line.contains("'--via'"), "{records_line}");

    let msg_line = runs[2].line.as_deref().unwrap();
    assert!(msg_line.contains("'msg' 'show' '7'"), "{msg_line}");
    assert!(msg_line.contains("'--json'"), "{msg_line}");
    assert_eq!(core.rms(), ["t1", "t2", "t3", "t4"]);
}

#[test]
fn remote_studio_cast_show_forwards() {
    let (_dir, core, env) = setup("blrr-cast");
    core.script_run("effective-cast", 0);

    let out = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "studio",
            "cast",
            "show",
            "--studio",
            "acme-shop",
            "--remote",
            "host-b",
            "--session",
            "work",
        ]),
        &env,
    )
    .expect("remote studio cast show");
    assert_eq!(out, "effective-cast");

    let runs = core.runs();
    assert_eq!(runs.len(), 1);
    assert_run_shape(&runs[0]);
    let line = runs[0].line.as_deref().unwrap();
    assert!(line.contains("'studio' 'cast' 'show'"), "{line}");
    assert!(line.contains("'--studio' 'acme-shop'"), "{line}");
    assert!(line.contains("'--session' 'work'"), "{line}");
    assert!(!line.contains("'--remote'"), "{line}");
    assert_eq!(core.rms(), ["t1"]);
}

#[test]
fn remote_timeout_kills_and_removes_the_terminal() {
    let (_dir, core, env) = setup("blrr-timeout");
    core.script_timeout();

    let err = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "status",
            "--studio",
            "acme-shop",
            "--remote",
            "host-b",
            "--session",
            "work",
        ]),
        &env,
    )
    .expect_err("a wait timeout is a refusal");
    assert_eq!(err.message(), "remote status timed out");
    assert_eq!(core.kills(), ["t1"]);
    assert_eq!(core.rms(), ["t1"]);
}

#[test]
fn remote_result_error_cleans_the_started_terminal() {
    let (_dir, core, env) = setup("blrr-runerr");
    core.script_error();

    let err = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "status",
            "--studio",
            "acme-shop",
            "--remote",
            "host-b",
            "--session",
            "work",
        ]),
        &env,
    )
    .expect_err("the run error is returned");
    assert!(
        err.message()
            .starts_with("remote status failed: unavailable"),
        "{}",
        err.message()
    );
    assert_eq!(core.rms(), ["t1"]);
}

#[test]
fn remote_studio_delete_returns_output_and_failure_text() {
    let (_dir, core, env) = setup("blrr-delete");

    core.script_run("delete-report", 0);
    let out = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "--remote",
            "host-b",
            "--session",
            "work",
            "studio",
            "delete",
            "acme-shop",
            "--json",
        ]),
        &env,
    )
    .expect("remote studio delete");
    assert_eq!(out, "delete-report");

    core.script_run("delete failure text", 2);
    let err = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "--remote",
            "host-b",
            "--session",
            "work",
            "studio",
            "delete",
            "acme-shop",
            "--json",
        ]),
        &env,
    )
    .expect_err("remote delete failure");
    assert_eq!(err.message(), "delete failure text");

    let runs = core.runs();
    assert_eq!(runs.len(), 2);
    for run in &runs {
        assert_run_shape(run);
        let line = run.line.as_deref().unwrap();
        assert!(line.contains("'studio' 'delete' 'acme-shop'"), "{line}");
        assert!(line.contains("'--session' 'work'"), "{line}");
        assert!(line.contains("'--as' 'user'"), "{line}");
        assert!(line.contains("'--json'"), "{line}");
    }
    assert_eq!(core.rms(), ["t1", "t2"]);
}

#[test]
fn remote_tell_refuses_as_unsupported_without_a_remote_run() {
    let (_dir, core, env) = setup("blrr-tell");

    let err = crate::cli_testkit::run_no_role_ancestor(
        &args(&[
            "--remote",
            "host-b",
            "--studio",
            "acme-shop",
            "tell",
            "producer",
            "--text",
            "hello",
        ]),
        &env,
    )
    .expect_err("tell is not a forwarded read");
    assert_eq!(
        err.message(),
        "`--remote` is not supported for `tell`; run it on host-b, or use `--server`"
    );
    assert!(core.runs().is_empty());
}
