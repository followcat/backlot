//! `--remote <host>` read forwarding against a scripted core endpoint:
//! no ssh, no real host, and no local state directory fallback.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use backlot_model::event::EventKind;
use backlot_model::hollywood::{HollywoodKind, NewHollywoodEvent};
use backlot_model::req_wire::{MAX_RESULT_BYTES, RES_DOC_NAME};
use backlot_model::{EventBy, NewEvent};

use crate::cli::Env;
use crate::daemon::Stage;
use crate::doc_req::Consumer;
use crate::doc_req_fake_core::FakeCore;
use crate::doc_req_verbs_seed::{env_for, fake_id, make_fake_runner, seed_full_world};
use crate::remote_doc_cli::{MappedCmd, execute_client, map_cmd};
use crate::remote_test_core::RemoteCore;
use crate::server_fake_core::base_env;
use crate::store;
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

struct ServerWorld {
    _dir: TestDir,
    rt: tokio::runtime::Runtime,
    env: Env,
    base: PathBuf,
    core: FakeCore,
    stage: Stage,
    consumer: Consumer,
}

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

fn server_world(prefix: &str) -> ServerWorld {
    let dir = TestDir::new(prefix);
    let rt = crate::link::runtime().unwrap();
    let fake_bin = make_fake_runner(&dir);
    let env = env_for(&dir, &fake_bin);
    let base = PathBuf::from(env.get("BACKLOT_STATE_DIR").unwrap());
    seed_full_world(&base, &env);
    let (core, stage) = rt.block_on(async {
        let core = FakeCore::spawn(dir.join("hc.sock")).await;
        let mut stage = Stage::for_test(core.client().await);
        stage.base = base.clone();
        stage.env_vars = env.vars.clone();
        (core, stage)
    });
    let consumer = Consumer::load(&stage.base, crate::live::now_ms());
    ServerWorld {
        _dir: dir,
        rt,
        env,
        base,
        core,
        stage,
        consumer,
    }
}

fn run_server_line(
    rt: &tokio::runtime::Runtime,
    core: &FakeCore,
    stage: &Stage,
    consumer: &mut Consumer,
    env: &Env,
    line: &str,
) -> String {
    let (common, cmd) = crate::args::parse(&words(line)).unwrap();
    let action = match map_cmd(&common, &cmd, env, None).unwrap() {
        MappedCmd::Action(action) => action,
        MappedCmd::NeedsStudio(make) => make("acme-shop".into()),
        MappedCmd::Unsupported => panic!("server-mode read is unsupported: {line}"),
    };
    rt.block_on(async {
        let client = core.client().await;
        let endpoint = core.endpoint();
        let fut = tokio::spawn(async move {
            execute_client(&client, Some(&endpoint), &action, Duration::from_secs(2)).await
        });
        loop {
            if fut.is_finished() {
                break fut.await.unwrap().unwrap();
            }
            consumer
                .process(stage, crate::live::now_ms())
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
}

fn append_hollywood_report(base: &std::path::Path, headline: &str, body: &str) -> u64 {
    let hdir = store::hollywood_dir(base);
    fs::create_dir_all(hdir.join("reports")).unwrap();
    fs::write(hdir.join("reports/viewer.md"), body).unwrap();
    store::append_hollywood(&hdir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::HPending {
            event: NewHollywoodEvent::new(
                backlot_model::EventBy::role("hollywood"),
                HollywoodKind::Reported {
                    headline: headline.into(),
                    body: Some("reports/viewer.md".into()),
                    ask: false,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn seeded_viewer_world(prefix: &str) -> (ServerWorld, u64) {
    let world = server_world(prefix);
    let sdir = store::studio_dir(&world.base, "acme-shop");
    for (rel, text) in [
        ("reports/x.md", "report body\n"),
        ("design/v1.md", "# Design v1\n"),
        ("plan/1-plan.md", "# Plan one\n"),
    ] {
        let path = sdir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let seq = append_hollywood_report(&world.base, "hollywood headline", "hollywood body\n");
    (world, seq)
}

#[test]
fn server_mode_readers_round_trip_and_append_no_ledger_events() {
    let (mut world, report_seq) = seeded_viewer_world("blsrv-readers");
    let sdir = store::studio_dir(&world.base, "acme-shop");
    let hdir = store::hollywood_dir(&world.base);
    let studio_events = store::load_events(&sdir).unwrap().0.len();
    let hollywood_events = store::load_hevents(&hdir).unwrap().0.len();

    for (line, want) in [
        (
            format!("hollywood show {report_seq}"),
            "hollywood headline\n\nhollywood body".to_string(),
        ),
        (
            "report show --studio acme-shop --file reports/x.md".into(),
            "report body\n".into(),
        ),
        (
            "report show --studio acme-shop --file design/v1.md".into(),
            "# Design v1\n".into(),
        ),
        (
            "report show --studio acme-shop --file plan/1-plan.md".into(),
            "# Plan one\n".into(),
        ),
        (
            "records --studio acme-shop".into(),
            "no deliveries recorded in any studio\n".into(),
        ),
        ("records --all --json".into(), "[]".into()),
    ] {
        let got = run_server_line(
            &world.rt,
            &world.core,
            &world.stage,
            &mut world.consumer,
            &world.env,
            &line,
        );
        assert_eq!(got, want, "{line}");
    }

    assert_eq!(store::load_events(&sdir).unwrap().0.len(), studio_events);
    assert_eq!(
        store::load_hevents(&hdir).unwrap().0.len(),
        hollywood_events
    );
}

#[test]
fn server_mode_reader_mapping_boundaries_and_person_gate() {
    let dir = TestDir::new("blsrv-map");
    let env = Env {
        vars: std::collections::BTreeMap::from([(
            "XDG_CONFIG_HOME".into(),
            dir.to_string_lossy().into_owned(),
        )]),
    };
    let action_for = |line: &str| {
        let (common, cmd) = crate::args::parse(&words(line)).unwrap();
        match map_cmd(&common, &cmd, &env, None).unwrap() {
            MappedCmd::Action(action) => action,
            MappedCmd::NeedsStudio(make) => make("acme-shop".into()),
            MappedCmd::Unsupported => panic!("unsupported server-mode read: {line}"),
        }
    };
    for (line, kind) in [
        ("hollywood show 7", "hollywood-show"),
        (
            "report show --studio acme-shop --file reports/x.md",
            "report-show",
        ),
        ("records --studio acme-shop", "records"),
        ("records --all --json", "records"),
    ] {
        let wire = serde_json::to_value(action_for(line)).unwrap();
        assert_eq!(wire["kind"], kind, "{line}");
    }
    let all = serde_json::to_value(action_for("records --all --json")).unwrap();
    assert!(all.get("studio").is_none() || all["studio"].is_null());
    assert_eq!(all["json"], true);
    assert_eq!(all["all"], true);
    let filtered =
        serde_json::to_value(action_for("records --studio acme-shop --kind feature")).unwrap();
    assert_eq!(filtered["studio"], "acme-shop");
    assert_eq!(filtered["task_kind"], "feature");

    for line in ["msg show 1", "design show --studio acme-shop"] {
        let (common, cmd) = crate::args::parse(&words(line)).unwrap();
        assert!(matches!(
            map_cmd(&common, &cmd, &env, None).unwrap(),
            MappedCmd::Unsupported
        ));
    }
    for line in [
        "hollywood show 7 --as producer",
        "report show --studio acme-shop --file reports/x.md --as producer",
        "records --studio acme-shop --as producer",
    ] {
        let (common, cmd) = crate::args::parse(&words(line)).unwrap();
        let err = match map_cmd(&common, &cmd, &env, None) {
            Err(err) => err,
            Ok(_) => panic!("non-user server-mode read was not refused: {line}"),
        };
        assert!(err.message().contains("expected user"), "{line}");
    }
}

#[test]
fn server_mode_reader_dispatch_refuses_containment_escapes() {
    let world = server_world("blsrv-contains");
    let sdir = store::studio_dir(&world.base, "acme-shop");
    fs::create_dir_all(sdir.join("reports")).unwrap();
    let secret = world.base.join("secret.txt");
    fs::write(&secret, "do not read\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, sdir.join("reports/link.md")).unwrap();
    let hdir = store::hollywood_dir(&world.base);
    fs::create_dir_all(hdir.join("reports")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, hdir.join("reports/link.md")).unwrap();
    let hostile_seq = store::append_hollywood(&hdir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::HPending {
            event: NewHollywoodEvent::new(
                backlot_model::EventBy::role("hollywood"),
                HollywoodKind::Reported {
                    headline: "hostile".into(),
                    body: Some("reports/link.md".into()),
                    ask: false,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq;

    for action in [
        serde_json::json!({"kind":"report-show","studio":"acme-shop","file":"../secret.txt"}),
        serde_json::json!({"kind":"report-show","studio":"acme-shop","file":"reports/../secret.txt"}),
        serde_json::json!({"kind":"report-show","studio":"acme-shop","file":"reports/nul\0.md"}),
        serde_json::json!({"kind":"report-show","studio":"acme-shop","file":"/home/user/secret.txt"}),
        serde_json::json!({"kind":"report-show","studio":"acme-shop","file":"reports/link.md"}),
        serde_json::json!({"kind":"report-show","studio":"bad$name","file":"reports/x.md"}),
        serde_json::json!({"kind":"records","studio":"bad$name"}),
        serde_json::json!({"kind":"records","studio":"acme-shop","all":true}),
        serde_json::json!({"kind":"hollywood-show","seq":hostile_seq}),
    ] {
        let parsed = backlot_model::req_wire::parse_action_value(&action)
            .unwrap_or_else(|e| panic!("wire action refused before dispatch: {e}"));
        let err =
            crate::doc_dispatch::dispatch_action(&world.base, &world.env, parsed).unwrap_err();
        assert!(
            !err.message().contains("do not read"),
            "leaked secret for {action}: {}",
            err.message()
        );
    }
}

#[test]
fn server_mode_report_show_truncates_escape_heavy_utf8_within_result_cap() {
    let (mut world, _) = seeded_viewer_world("blsrv-truncate");
    let sdir = store::studio_dir(&world.base, "acme-shop");
    let big = "雪\\\" report line\n".repeat(5000);
    fs::write(sdir.join("reports/big.md"), big).unwrap();

    let out = run_server_line(
        &world.rt,
        &world.core,
        &world.stage,
        &mut world.consumer,
        &world.env,
        "report show --studio acme-shop --file reports/big.md",
    );
    assert!(out.contains("[truncated at 64 KiB for server transport]"));
    assert!(out.contains('雪'));

    let (_, res) = world.core.doc(RES_DOC_NAME).unwrap();
    let ack = res["acks"].as_array().unwrap().last().unwrap();
    let result = ack["result"].clone();
    assert_eq!(result["truncated"], true);
    assert!(serde_json::to_vec(&result).unwrap().len() <= MAX_RESULT_BYTES);
}

fn append_studio_event(dir: &std::path::Path, role: String, kind: EventKind) {
    store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn seed_oversized_records(sdir: &std::path::Path) {
    for i in 0..12 {
        let task = format!("tbig{i}");
        let kind = format!("kind-{i}-{}", "x".repeat(6_000));
        append_studio_event(
            sdir,
            "director".into(),
            EventKind::TaskCreated {
                task: task.clone(),
                title: format!("Big record {i}"),
                task_kind: kind,
                requirement_version: 1,
                acceptance: "plan/t1.md".into(),
                dependencies: Vec::new(),
            },
        );
        append_studio_event(
            sdir,
            "director".into(),
            EventKind::TaskCast {
                task: task.clone(),
                candidate: "actor-a".into(),
                actor: fake_id("model-f"),
                reason: "picked".into(),
                tier_override: false,
                priority: None,
            },
        );
        append_studio_event(
            sdir,
            format!("actor-{task}-c1"),
            EventKind::TaskDelivered {
                task: task.clone(),
                delivery: 1,
                actor: fake_id("model-f"),
                commits: "a..b".into(),
                report: format!("reports/{task}.md"),
                requirement_version: 1,
                checks: Vec::new(),
                usage: None,
            },
        );
    }
}

#[test]
fn server_mode_records_json_truncates_to_valid_json_within_result_cap() {
    let (mut world, _) = seeded_viewer_world("blsrv-jsoncap");
    let sdir = store::studio_dir(&world.base, "acme-shop");
    seed_oversized_records(&sdir);

    let out = run_server_line(
        &world.rt,
        &world.core,
        &world.stage,
        &mut world.consumer,
        &world.env,
        "records --all --json",
    );
    let rows: Vec<serde_json::Value> = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("truncated records json must parse: {e}\n{out}"));
    assert!(rows.len() < 12, "trailing rows were not dropped");

    let (_, res) = world.core.doc(RES_DOC_NAME).unwrap();
    let ack = res["acks"].as_array().unwrap().last().unwrap();
    let result = ack["result"].clone();
    assert_eq!(result["truncated"], true);
    assert!(serde_json::to_vec(&result).unwrap().len() <= MAX_RESULT_BYTES);
}
