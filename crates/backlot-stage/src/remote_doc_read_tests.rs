//! The reader's views over the server queue (`read`): a person on a TUI
//! or CLI connected to a server reads Hollywood entries, studio files,
//! status and records — the local command's own text — a page at a time,
//! even past the ack's size cap.

use std::fs;

use backlot_model::EventBy;
use backlot_model::hollywood::{HollywoodKind, NewHollywoodEvent};
use backlot_model::req_wire::{MAX_RESULT_BYTES, ReadView, ReqAction, parse_action_value};
use serde_json::Value;

use crate::args;
use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, ok, scratch, shared_repo};
use crate::doc_dispatch::dispatch_action;
use crate::hwood_tests::argv_ok;
use crate::remote_doc_cli::{MappedCmd, map_cmd};
use crate::remote_doc_studio_tests::Harness;
use crate::store;

fn read(view: ReadView) -> ReqAction {
    ReqAction::Read { view, offset: 0 }
}

#[test]
fn the_readers_commands_map_to_read_views() {
    let (_scratch, env) = scratch();
    let acme = || "acme-shop".to_string();
    for (line, want) in [
        ("hollywood show 12", ReadView::HollywoodShow { seq: 12 }),
        (
            "report show --file design/v6-final.md",
            ReadView::ReportShow {
                studio: acme(),
                file: "design/v6-final.md".into(),
            },
        ),
        (
            "msg show 3 --json",
            ReadView::MsgShow {
                studio: acme(),
                seq: 3,
                json: true,
            },
        ),
        (
            "status --json",
            ReadView::Status {
                studio: acme(),
                json: true,
                full: false,
            },
        ),
        (
            "records --json",
            ReadView::Records {
                studio: acme(),
                json: true,
                kind: None,
            },
        ),
        (
            "studio list --json",
            ReadView::StudioList {
                json: true,
                archived: false,
            },
        ),
        (
            "studio list --archived --json",
            ReadView::StudioList {
                json: true,
                archived: true,
            },
        ),
    ] {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let (common, cmd) = args::parse(&words).unwrap();
        let got = match map_cmd(&common, &cmd, &env, None).unwrap() {
            MappedCmd::Action(a) => a,
            MappedCmd::NeedsStudio(make) => make(acme()),
            MappedCmd::Unsupported => panic!("{line}: not available through the server"),
        };
        assert_eq!(got, read(want), "{line}");
    }
}

#[test]
fn a_design_discussion_past_the_ack_cap_reads_whole_over_the_server() {
    let (scratch, env, sdir) = setup_acme();
    let design = sdir.join("design");
    fs::create_dir_all(&design).unwrap();
    let body: String = (0..4000)
        .map(|i| format!("- 设计 point {i}: \"quoted\" detail\n"))
        .collect();
    assert!(body.len() > 2 * MAX_RESULT_BYTES);
    fs::write(design.join("v1-final.md"), &body).unwrap();

    let mut harness = Harness::start(&env);
    let out = harness
        .run(
            &read(ReadView::ReportShow {
                studio: "acme-shop".into(),
                file: "design/v1-final.md".into(),
            }),
            false,
        )
        .unwrap();
    assert_eq!(out, body, "every page, stitched in order");

    // Pages are answered again on a replay, never kept in the dedupe log.
    let kept = fs::read_to_string(scratch.dir.join("processed-reqs.jsonl")).unwrap_or_default();
    assert!(!kept.contains("point 3999"), "a read page was logged");

    // The studio's own path guard still answers through the queue.
    let err = harness
        .run(
            &read(ReadView::ReportShow {
                studio: "acme-shop".into(),
                file: "../../hollywood/events.jsonl".into(),
            }),
            false,
        )
        .unwrap_err();
    assert!(err.message().contains(".."), "{}", err.message());
}

#[test]
fn status_records_and_hollywood_entries_read_as_they_do_locally() {
    let (scratch, env) = scratch();
    let body = fixture(&scratch, "report.md", "## Summary\n- studio-a green\n");
    argv_ok(
        &env,
        &[
            "hollywood",
            "report",
            "two studios checked",
            "--body",
            &body,
            "--as",
            "hollywood",
        ],
    );
    let repo = shared_repo(&scratch);
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            repo.display()
        ),
    );

    let mut harness = Harness::start(&env);
    let entry = harness
        .run(&read(ReadView::HollywoodShow { seq: 1 }), false)
        .unwrap();
    assert_eq!(
        entry,
        argv_ok(&env, &["hollywood", "show", "1", "--as", "user"])
    );

    let status = harness
        .run(
            &read(ReadView::Status {
                studio: "acme-shop".into(),
                json: true,
                full: false,
            }),
            true,
        )
        .unwrap();
    let remote: Value = serde_json::from_str(&status).unwrap();
    let local: Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
    assert_eq!(remote["tasks"], local["tasks"]);
    assert_eq!(remote["requirement_version"], local["requirement_version"]);

    let records = harness
        .run(
            &read(ReadView::Records {
                studio: "acme-shop".into(),
                json: true,
                kind: None,
            }),
            true,
        )
        .unwrap();
    assert_eq!(records, ok(&env, "records --json"));
}

/// `studio list` over the server answers the hub's own listing — live
/// and finished studios, and the archive — with the same rows the local
/// command prints, so a client's machines tree shows the hub's finished
/// and archived rows.
#[test]
fn studio_list_reads_the_hubs_listing_as_it_does_locally() {
    let (scratch, env, _sdir) = setup_acme();
    let names = |text: &str, key: &str| -> Vec<(String, String)> {
        let v: Value = serde_json::from_str(text).unwrap();
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["name"].as_str().unwrap_or_default().to_string(),
                    r["state"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    };
    ok(&env, "studio finish --force --reason done --as user");
    let mut harness = Harness::start(&env);
    let listed = harness
        .run(
            &read(ReadView::StudioList {
                json: true,
                archived: false,
            }),
            true,
        )
        .unwrap();
    let local = ok(&env, "studio list --json");
    assert_eq!(names(&listed, "studios"), names(&local, "studios"));
    assert_eq!(
        names(&listed, "studios"),
        vec![("acme-shop".to_string(), "finished".to_string())]
    );

    ok(&env, "studio delete acme-shop --json --as user");
    let archived = harness
        .run(
            &read(ReadView::StudioList {
                json: true,
                archived: true,
            }),
            true,
        )
        .unwrap();
    let local = ok(&env, "studio list --archived --json");
    assert_eq!(names(&archived, "archived"), names(&local, "archived"));
    assert_eq!(names(&archived, "archived").len(), 1, "{archived}");
    assert!(scratch.dir.join("archive").is_dir());
}

#[test]
fn reader_mapping_boundaries_and_caller_gate_refuse_non_user_and_all() {
    let (_scratch, env) = scratch();
    let parse_map = |line: &str| {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let (common, cmd) = args::parse(&words).unwrap();
        map_cmd(&common, &cmd, &env, None)
    };

    for line in [
        "records --all",
        "records --all --json",
        "status --all",
        "design show --studio acme-shop",
    ] {
        assert!(
            matches!(parse_map(line).unwrap(), MappedCmd::Unsupported),
            "{line} must stay MappedCmd::Unsupported"
        );
    }

    for line in [
        "hollywood show 7 --as producer",
        "report show --studio acme-shop --file reports/x.md --as producer",
        "msg show 1 --studio acme-shop --as producer",
        "status --studio acme-shop --as producer",
        "records --studio acme-shop --as producer",
    ] {
        let err = match parse_map(line) {
            Err(err) => err,
            Ok(_) => panic!("non-user read was not refused: {line}"),
        };
        assert!(
            err.message().contains("expected user"),
            "{line}: {}",
            err.message()
        );
    }
}

fn setup_acme() -> (Scratch, Env, std::path::PathBuf) {
    let (scratch, env) = scratch();
    let repo = shared_repo(&scratch);
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    let cmd = format!(
        "studio new --title Shop --repo {} --cast {cast}",
        repo.display()
    );
    ok(&env, &cmd);
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    (scratch, env, sdir)
}

fn append_hw_report(hdir: &std::path::Path, headline: &str, rel: &str) -> u64 {
    store::append_hollywood(hdir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::HPending {
            event: NewHollywoodEvent::new(
                EventBy::role("hollywood"),
                HollywoodKind::Reported {
                    headline: headline.into(),
                    body: Some(rel.into()),
                    ask: false,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn report_view(studio: &str, file: &str) -> ReadView {
    ReadView::ReportShow {
        studio: studio.into(),
        file: file.into(),
    }
}

fn msg_view(studio: &str, seq: u64) -> ReadView {
    ReadView::MsgShow {
        studio: studio.into(),
        seq,
        json: false,
    }
}

fn status_view(studio: &str) -> ReadView {
    ReadView::Status {
        studio: studio.into(),
        json: false,
        full: false,
    }
}

fn records_view(studio: &str) -> ReadView {
    ReadView::Records {
        studio: studio.into(),
        json: false,
        kind: None,
    }
}

#[test]
fn server_mode_readers_append_no_ledger_events() {
    let (scratch, env, sdir) = setup_acme();
    for (rel, text) in [
        ("reports/x.md", "report body\n"),
        ("design/v6-final.md", "# Design v6\n"),
        ("plan/1-plan.md", "# Plan one\n"),
    ] {
        let path = sdir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    ok(
        &env,
        "tell producer --studio acme-shop --text check-delivery --as user",
    );
    let evs = store::load_events(&sdir).unwrap().0;
    let (msg_seq, studio_events) = (evs.last().unwrap().seq, evs.len());
    let hdir = store::hollywood_dir(&scratch.dir);
    fs::create_dir_all(hdir.join("reports")).unwrap();
    fs::write(hdir.join("reports/viewer.md"), "hollywood body\n").unwrap();
    let hw_seq = append_hw_report(&hdir, "hollywood headline", "reports/viewer.md");
    let hw_events = store::load_hevents(&hdir).unwrap().0.len();

    let mut harness = Harness::start(&env);
    let hw_want = argv_ok(
        &env,
        &["hollywood", "show", &hw_seq.to_string(), "--as", "user"],
    );
    for (view, want) in [
        (ReadView::HollywoodShow { seq: hw_seq }, hw_want),
        (
            report_view("acme-shop", "reports/x.md"),
            "report body\n".into(),
        ),
        (
            report_view("acme-shop", "design/v6-final.md"),
            "# Design v6\n".into(),
        ),
        (
            report_view("acme-shop", "plan/1-plan.md"),
            "# Plan one\n".into(),
        ),
        (
            msg_view("acme-shop", msg_seq),
            ok(&env, &format!("msg show {msg_seq}")),
        ),
        (status_view("acme-shop"), ok(&env, "status")),
        (records_view("acme-shop"), ok(&env, "records")),
    ] {
        let got = harness.run(&read(view.clone()), false).unwrap();
        assert_eq!(got, want, "{view:?}");
    }

    assert_eq!(store::load_events(&sdir).unwrap().0.len(), studio_events);
    assert_eq!(store::load_hevents(&hdir).unwrap().0.len(), hw_events);
}

#[test]
fn server_mode_reader_dispatch_refuses_containment_escapes() {
    let (scratch, env, sdir) = setup_acme();
    fs::create_dir_all(sdir.join("reports")).unwrap();
    let secret = scratch.dir.join("secret.txt");
    fs::write(&secret, "do not read\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, sdir.join("reports/link.md")).unwrap();

    let hdir = store::hollywood_dir(&scratch.dir);
    fs::create_dir_all(hdir.join("reports")).unwrap();
    #[cfg(unix)]
    let hostile_seq = {
        std::os::unix::fs::symlink(&secret, hdir.join("reports/link.md")).unwrap();
        append_hw_report(&hdir, "hostile", "reports/link.md")
    };

    let mut cases = vec![
        report_view("acme-shop", "../secret.txt"),
        report_view("acme-shop", "reports/../secret.txt"),
        report_view("acme-shop", "reports/nul\0.md"),
        report_view("acme-shop", "/home/user/secret.txt"),
        report_view("bad$name", "reports/x.md"),
        msg_view("bad$name", 1),
        status_view("bad$name"),
        records_view("bad$name"),
    ];
    #[cfg(unix)]
    cases.extend([
        report_view("acme-shop", "reports/link.md"),
        ReadView::HollywoodShow { seq: hostile_seq },
    ]);

    for view in &cases {
        let wire = serde_json::to_value(read(view.clone())).unwrap();
        let parsed = parse_action_value(&wire)
            .unwrap_or_else(|e| panic!("wire read rejected before dispatch: {e}"));
        let err = dispatch_action(&scratch.dir, &env, parsed).unwrap_err();
        assert!(
            !err.message().contains("do not read"),
            "leaked secret for {view:?}: {}",
            err.message()
        );
    }

    #[cfg(unix)]
    {
        let mut harness = Harness::start(&env);
        let err = harness
            .run(&read(report_view("acme-shop", "reports/link.md")), false)
            .unwrap_err();
        assert!(!err.message().contains("do not read"), "{}", err.message());
    }
}
