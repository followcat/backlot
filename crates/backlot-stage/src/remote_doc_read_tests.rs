//! The reader's views over the server queue (`read`): a person on a TUI
//! or CLI connected to a server reads Hollywood entries, studio files,
//! status and records — the local command's own text — a page at a time,
//! even past the ack's size cap.

use std::fs;

use backlot_model::req_wire::{MAX_RESULT_BYTES, ReadView, ReqAction};
use serde_json::Value;

use crate::args;
use crate::cli_testkit::{CAST_TOML, fixture, ok, scratch, shared_repo};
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
    let (scratch, env) = scratch();
    let repo = shared_repo(&scratch);
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            repo.display()
        ),
    );
    let design = store::studio_dir(&scratch.dir, "acme-shop").join("design");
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
