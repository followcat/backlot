//! `backlot scorecard` end to end, and the scorecard `studio finish`
//! writes (and the archive keeps). Neutral data only.

use std::fs;
use std::path::PathBuf;

use backlot_model::event::{ApprovalDecision, EventKind, RefusalDisposition, Usage, Verdict};
use backlot_model::testkit::actor;
use serde_json::Value;

use crate::cli_testkit::{CAST_TOML, Scratch, fixture, git, ok, scratch};
use crate::metrics_cli_tests::{evt, studio_ev, write_events};
use crate::store;

/// A studio on a real one-commit repo, so a later `studio delete` can
/// archive it.
fn make_studio(scratch: &Scratch, env: &crate::cli::Env) -> PathBuf {
    let repo = scratch.files.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    let cast = fixture(scratch, "cast.toml", CAST_TOML);
    ok(
        env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            repo.display()
        ),
    );
    repo
}

/// A small non-trivial ledger: one task accepted first time with
/// usage, one ask, one person approval, one refusal.
fn ledger() -> Vec<backlot_model::Event> {
    vec![
        studio_ev(1, 1_000, "acme-shop", "/home/user/acme-shop", vec![]),
        evt(
            2,
            2_000,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "ask".into(),
            },
        ),
        evt(
            3,
            3_000,
            "producer",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/3.md".into()),
                purpose: Some("dispatch".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        evt(
            4,
            4_000,
            "director",
            EventKind::TaskCreated {
                task: "t1".into(),
                title: "engine".into(),
                task_kind: "feature".into(),
                requirement_version: 1,
                acceptance: "tasks/t1/acceptance.md".into(),
                dependencies: vec![],
                follow_up_for: None,
            },
        ),
        evt(
            5,
            5_000,
            "director",
            EventKind::TaskCast {
                task: "t1".into(),
                candidate: "actor-a".into(),
                actor: actor("a"),
                reason: "picked".into(),
                tier_override: false,
                priority: None,
            },
        ),
        evt(
            6,
            6_000,
            "actor-t1-c1",
            EventKind::TaskDelivered {
                task: "t1".into(),
                delivery: 1,
                actor: actor("a"),
                commits: "a..b".into(),
                report: "reports/t1.md".into(),
                requirement_version: 1,
                checks: vec![],
                usage: Some(Usage {
                    input_tokens: Some(100),
                    output_tokens: Some(50),
                    cache_read_tokens: None,
                    cost_micros_usd: Some(300),
                }),
            },
        ),
        evt(
            7,
            7_000,
            "director",
            EventKind::TaskReviewed {
                task: "t1".into(),
                delivery: 1,
                reviewer: "director".into(),
                verdict: Verdict::Accepted,
                conclusion: "ok".into(),
                findings: vec![],
                upstream_changes: vec![],
                follow_ups: vec![],
                supervised: false,
            },
        ),
        evt(
            8,
            8_000,
            "user",
            EventKind::RoleApproval {
                role: "director".into(),
                decision: ApprovalDecision::Allow,
            },
        ),
        evt(
            9,
            9_000,
            "producer",
            EventKind::MessageQueued {
                to: "user".into(),
                file: Some("messages/9.md".into()),
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        evt(
            10,
            10_000,
            "actor-t1-c1",
            EventKind::RoleRefused {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                command: "git push".into(),
                cwd: "/home/user/acme-shop".into(),
                argv: vec!["git".into(), "push".into()],
                rule: Some("outward".into()),
                disposition: RefusalDisposition::Refused,
                hosts: Vec::new(),
            },
        ),
    ]
}

#[test]
fn scorecard_renders_a_table_and_a_stable_json_document() {
    let (scratch, env) = scratch();
    make_studio(&scratch, &env);
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    write_events(&dir, &ledger(), None);

    let json = ok(&env, "scorecard --json");
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["schema_version"], 1, "{json}");
    assert_eq!(v["studio"], "acme-shop");
    assert_eq!(v["first_pass"]["delivered_tasks"], 1, "{json}");
    assert_eq!(v["first_pass"]["first_delivery_accepted"], 1);
    assert_eq!(v["first_pass"]["first_pass_accept_rate"], 1.0);
    assert_eq!(v["interventions"]["asks_to_user"], 1, "{json}");
    assert_eq!(v["interventions"]["person_approvals"], 1);
    assert_eq!(v["refusals_and_prompts"]["guard_refusals"], 1);
    assert_eq!(v["refusals_and_prompts"]["permission_prompts"], 0);
    assert_eq!(v["cost"]["deliveries_with_usage"], 1);
    assert_eq!(v["cost"]["total_tokens"], 150);
    assert_eq!(v["cost"]["cost_micros_usd"], 300);

    let table = ok(&env, "scorecard");
    assert!(table.contains("backlot scorecard (acme-shop)"), "{table}");
    for want in [
        "first pass & rework",
        "person interventions",
        "time to first evidence",
        "refusals & prompts",
        "defects after accept",
    ] {
        assert!(table.contains(want), "table lacks {want}:\n{table}");
    }
    for line in table.lines() {
        assert!(line.chars().count() <= 100, "line over 100 cols: {line}");
    }
}

/// A finish with no retro report still succeeds, writes both scorecard
/// files, and names them in its output.
#[test]
fn finish_writes_the_scorecard_without_a_retro() {
    let (scratch, env) = scratch();
    make_studio(&scratch, &env);

    let out = ok(&env, "studio finish --reason done --force --as user");
    assert!(out.contains("studio.finished"), "{out}");
    assert!(out.contains("scorecard.json"), "{out}");
    assert!(out.contains("scorecard.md"), "{out}");

    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    let json_text = fs::read_to_string(dir.join("scorecard.json")).unwrap();
    let v: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["studio"], "acme-shop");
    // No usage recorded: the cost measure is null, the table shows `-`.
    assert_eq!(v["cost"]["cost_micros_usd"], Value::Null);
    assert!(dir.join("scorecard.md").is_file());

    let state = store::load_state(&dir).unwrap();
    assert!(state.finished.is_some());
}

#[test]
fn the_archive_keeps_the_scorecard() {
    let (scratch, env) = scratch();
    make_studio(&scratch, &env);
    ok(&env, "studio finish --reason done --force --as user");
    ok(&env, "studio delete acme-shop --json --as user");

    let archived = store::archived_studios(&scratch.dir).unwrap();
    assert_eq!(archived.len(), 1, "{archived:?}");
    let dir = &archived[0].1;
    assert!(dir.join("scorecard.json").is_file(), "{dir:?}");
    assert!(dir.join("scorecard.md").is_file(), "{dir:?}");
}
