//! S1-d output slimming: `status --json`'s default projection and
//! `guide`'s outline. The default JSON drops pure bookkeeping history
//! and keeps the studio's current shape; `--full` restores every field.
//! The guide prints a bounded outline for a large topic and the whole
//! file with `--full`.

use std::fs;
use std::path::Path;

use backlot_model::EventKind;
use backlot_model::testkit as tk;

use crate::cli_testkit::{ok, scratch};
use crate::store::studio_dir;

/// A neutral studio with `tasks` tasks, each with a delivery, an
/// accepted review and a task finding, plus `pairs` closed/open
/// attention entries and queued/delivered messages — the growing
/// history the slim view drops. No git, no real names.
fn boundary_studio(scratch: &crate::cli_testkit::Scratch, tasks: usize, pairs: usize) {
    let dir = studio_dir(&scratch.dir, "acme-shop");
    fs::create_dir_all(&dir).unwrap();
    let mut log = vec![
        tk::ev(1, "user", tk::studio_kind()),
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "neutral requirement".into(),
            },
        ),
    ];
    let mut seq = 2u64;
    let mut next = |log: &mut Vec<backlot_model::Event>, role: &str, kind: EventKind| {
        seq += 1;
        log.push(tk::ev(seq, role, kind));
        seq
    };
    for t in 0..tasks {
        let id = format!("t{t}");
        next(&mut log, "director", tk::task_created(&id, "feature", 1));
        next(&mut log, "director", tk::cast(&id, "actor-a", "a"));
        next(&mut log, "actor-t1-c1", tk::delivered(&id, 1, "a", 1));
        next(
            &mut log,
            "director",
            tk::reviewed(&id, 1, backlot_model::event::Verdict::Accepted, Vec::new()),
        );
        next(
            &mut log,
            "producer",
            tk::task_finding(
                &id,
                1,
                vec![tk::finding("D1", backlot_model::event::Cause::Unattributed)],
            ),
        );
        next(
            &mut log,
            "actor-t1-c1",
            EventKind::TaskState {
                task: id.clone(),
                state: backlot_model::event::TaskStateChange::Paused,
                reason: "neutral pause".into(),
            },
        );
        next(
            &mut log,
            "actor-t1-c1",
            EventKind::TaskState {
                task: id.clone(),
                state: backlot_model::event::TaskStateChange::Resumed,
                reason: "neutral resume".into(),
            },
        );
        // A real actor lifecycle: started with a terminal, actor and
        // prompt hash, five progress notes (the newest-note trail the
        // slim view drops), then closed. Closed roles keep their trail in
        // the reduced state, so this is the many-role shape the default
        // bound must hold for.
        let role = format!("actor-t{t}-c1");
        next(
            &mut log,
            "stage",
            EventKind::RoleStarted {
                role: role.clone(),
                terminal: Some(format!("term-{t}")),
                actor: Some(tk::actor("a")),
                session_id: Some(format!("session-{t}")),
                reason: None,
                prompt_hash: Some(format!("{t:064x}")),
                prompt_bytes: None,
                compact_tokens: None,
            },
        );
        for n in 0..5 {
            next(
                &mut log,
                &role,
                EventKind::RoleProgress {
                    role: role.clone(),
                    task: Some(id.clone()),
                    text: format!("neutral progress {n} on {id}"),
                    progress_kind: backlot_model::progress::ProgressKind::Note,
                },
            );
        }
        next(
            &mut log,
            "stage",
            EventKind::RoleClosed {
                role,
                reason: Some("neutral close".into()),
            },
        );
    }
    for p in 0..pairs {
        let role = format!("actor-t{}-c1", p % tasks.max(1));
        let raised = next(
            &mut log,
            &role,
            EventKind::AttentionRaised {
                role: role.clone(),
                reason: "stalled".into(),
                detail: format!("neutral stall {p}"),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        );
        // Every other episode is closed; the open ones keep attention.
        if p % 2 == 0 {
            next(
                &mut log,
                "stage",
                EventKind::AttentionCleared {
                    target: raised,
                    reason: Some("recovered".into()),
                },
            );
        }
        // A queued message, delivered on the odd episodes.
        let m = next(
            &mut log,
            "director",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some(format!("messages/{p}-neutral.md")),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        );
        if p % 2 == 1 {
            next(
                &mut log,
                "producer",
                EventKind::MessageDelivered { target: m },
            );
        }
    }
    write_log(&dir, &log);
}

fn write_log(dir: &Path, log: &[backlot_model::Event]) {
    let mut text = String::new();
    for e in log {
        text.push_str(&serde_json::to_string(e).unwrap());
        text.push('\n');
    }
    fs::write(dir.join("events.jsonl"), text).unwrap();
}

fn parse(env: &crate::cli::Env, args: &str) -> serde_json::Value {
    serde_json::from_str(&ok(env, args)).expect("status --json is JSON")
}

/// Every bookkeeping field the default view drops is absent by default
/// and present with `--full` — no field is removed without a flag path.
#[test]
fn dropped_fields_are_absent_by_default_and_present_with_full() {
    let (scratch, env) = scratch();
    boundary_studio(&scratch, 4, 6);

    let default = parse(&env, "status --json");
    let full = parse(&env, "status --json --full");

    // Top-level bookkeeping history is gone by default, back under --full.
    for key in [
        "targets",
        "approvals",
        "ask_answers",
        "recasts",
        "restarts",
        "corrections",
        "halts",
        "last_by_role",
        "role_stage_touch_seq",
        "outward_requests",
        "outward_completions",
        "design_history",
        "member_additions",
        "converted_from",
    ] {
        assert!(default.get(key).is_none(), "default kept {key}: {default}");
    }
    // The ones this fixture writes are non-empty under --full.
    assert!(full["targets"].is_object(), "full lost targets: {full}");
    assert!(full["approvals"].is_array(), "full lost approvals");

    // Per-task history is gone by default, present under --full.
    for (id, task) in default["tasks"].as_object().unwrap() {
        for key in [
            "state_changes",
            "supervision_events",
            "audit_verdicts",
            "finding_reports",
            "disputed_audits",
        ] {
            assert!(
                task.get(key).is_none(),
                "default task {id} kept {key}: {task}"
            );
        }
        // The task's current shape stays.
        assert!(
            task.get("status").is_some(),
            "default task {id} lost status"
        );
        assert!(
            task.get("deliveries").is_some(),
            "default task {id} lost deliveries"
        );
        assert!(
            task.get("reviews").is_some(),
            "default task {id} lost reviews"
        );
        assert!(task.get("cast").is_some(), "default task {id} lost cast");
    }
    // The dropped per-task history is non-empty under --full.
    let full_t0 = &full["tasks"]["t0"];
    assert!(
        full_t0["state_changes"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "full lost state_changes: {full_t0}"
    );
    assert!(
        full_t0["finding_reports"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "full lost finding_reports"
    );

    // Attention is narrowed to the open episodes by default; closed ones
    // return under --full. The fixture closes half.
    let default_attention = default["attention"].as_array().unwrap();
    assert!(
        default_attention
            .iter()
            .all(|a| a["open"].as_bool() == Some(true)),
        "default carries a closed attention: {default_attention:?}"
    );
    assert!(
        full["attention"].as_array().unwrap().len() > default_attention.len(),
        "the fixture should have closed attention under --full"
    );

    // Messages narrow to the undelivered ones by default.
    let default_msgs = default["messages"].as_array().unwrap();
    assert!(
        default_msgs
            .iter()
            .all(|m| m["delivered"].as_bool() != Some(true)),
        "default carries a delivered message"
    );
    assert!(
        full["messages"].as_array().unwrap().len() > default_msgs.len(),
        "the fixture should have delivered messages under --full"
    );

    // Stable field names that remain keep their spelling and types.
    assert_eq!(default["requirement_version"], 1);
    assert_eq!(default["studio"]["repo"], "/home/user/acme-shop");
    assert!(default["roles"].is_object());

    // The role's multi-note trail and crash history are gone by default;
    // its latest `progress` note and current shape stay.
    let default_roles = default["roles"].as_object().unwrap();
    assert!(!default_roles.is_empty(), "fixture should create roles");
    for (key, role) in default_roles {
        assert!(
            role.get("recent_progress").is_none(),
            "default role {key} kept recent_progress: {role}"
        );
        assert!(
            role.get("losses").is_none(),
            "default role {key} kept losses"
        );
        assert!(
            role.get("restarts").is_none(),
            "default role {key} kept restarts"
        );
        assert!(role.get("live").is_some(), "default role {key} lost live");
        assert!(
            role.get("progress").is_some(),
            "default role {key} lost its latest progress note"
        );
    }
    let full_role = &full["roles"]["actor-t0-c1"];
    assert!(
        full_role["recent_progress"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "full lost the role trail: {full_role}"
    );
}

/// The default JSON is valid JSON and parses back into the same
/// `StudioState` a ledger reader expects — every dropped key is
/// `#[serde(default)]`, so the projection round-trips.
#[test]
fn default_json_deserializes_back_into_a_studio_state() {
    let (scratch, env) = scratch();
    boundary_studio(&scratch, 3, 4);
    let text = ok(&env, "status --json");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let state: backlot_model::state::StudioState = serde_json::from_value(value).unwrap();
    assert_eq!(state.tasks.len(), 3);
    assert_eq!(state.requirement_version, 1);
}

/// A larger studio (60 tasks, 60 closed actor roles with full progress
/// trails) stays under the stated default bound; the full view is
/// larger. The bound is 192 KiB — well under the design baseline
/// (`status --json` 270–677 KB).
#[test]
fn status_json_default_is_under_the_byte_bound() {
    let (scratch, env) = scratch();
    boundary_studio(&scratch, 60, 80);
    let default = ok(&env, "status --json");
    let full = ok(&env, "status --json --full");
    let default_v: serde_json::Value = serde_json::from_str(&default).unwrap();
    assert_eq!(
        default_v["roles"].as_object().unwrap().len(),
        60,
        "the boundary fixture must carry many real roles"
    );
    assert!(
        default_v["roles"]["actor-t0-c1"]
            .get("recent_progress")
            .is_none(),
        "default must drop the role trail"
    );
    const BOUND: usize = 192 * 1024;
    assert!(
        default.len() < BOUND,
        "default status --json is {} bytes (full {}), over the {BOUND}-byte bound",
        default.len(),
        full.len()
    );
    assert!(
        full.len() > default.len(),
        "full ({}) should exceed default ({})",
        full.len(),
        default.len()
    );
}

/// Review findings stay only where they are still worked on: the newest
/// review of an open task. Settled reviews keep their verdict and a
/// `findings_count`, superseded ones lose their conclusion, old
/// deliveries' check runs go; `--full` keeps everything, and the default
/// still reads back as a state.
#[test]
fn settled_review_findings_are_counted_not_repeated() {
    use backlot_model::event::{Cause, Verdict};
    let (scratch, env) = scratch();
    let dir = studio_dir(&scratch.dir, "acme-shop");
    fs::create_dir_all(&dir).unwrap();
    let f = |id: &str| tk::finding(id, Cause::Unattributed);
    let kinds = vec![
        ("user", tk::studio_kind()),
        ("director", tk::task_created("t1", "feature", 1)),
        ("director", tk::cast("t1", "actor-a", "a")),
        ("actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
        (
            "director",
            tk::reviewed("t1", 1, Verdict::ChangesRequested, vec![f("D1"), f("D2")]),
        ),
        ("actor-t1-c1", tk::delivered("t1", 2, "a", 1)),
        (
            "director",
            tk::reviewed("t1", 2, Verdict::Accepted, vec![f("D3")]),
        ),
        ("director", tk::task_created("t2", "feature", 1)),
        ("director", tk::cast("t2", "actor-a", "a")),
        ("actor-t2-c1", tk::delivered("t2", 1, "a", 1)),
        (
            "director",
            tk::reviewed("t2", 1, Verdict::ChangesRequested, vec![f("D4")]),
        ),
        ("actor-t2-c1", tk::delivered("t2", 2, "a", 1)),
        (
            "director",
            tk::reviewed("t2", 2, Verdict::ChangesRequested, vec![f("D5"), f("D6")]),
        ),
    ];
    let log: Vec<_> = kinds
        .into_iter()
        .enumerate()
        .map(|(i, (role, kind))| tk::ev(i as u64 + 1, role, kind))
        .collect();
    write_log(&dir, &log);

    let slim = parse(&env, "status --json");
    let reviews =
        |v: &serde_json::Value, t: &str| v["tasks"][t]["reviews"].as_array().unwrap().clone();
    let counts = |rs: &[serde_json::Value]| -> Vec<(Option<usize>, Option<u64>)> {
        rs.iter()
            .map(|r| {
                (
                    r.get("findings").and_then(|f| f.as_array()).map(Vec::len),
                    r["findings_count"].as_u64(),
                )
            })
            .collect()
    };
    let t1 = reviews(&slim, "t1");
    assert_eq!(
        counts(&t1),
        [(None, Some(2)), (None, Some(1))],
        "accepted task: all counted"
    );
    assert_eq!(t1[1]["verdict"], "accepted");
    assert!(
        t1[0].get("conclusion").is_none(),
        "superseded review: no conclusion"
    );
    assert!(
        t1[1]["conclusion"].is_string(),
        "newest review keeps its conclusion"
    );
    let t2 = reviews(&slim, "t2");
    assert_eq!(
        counts(&t2),
        [(None, Some(1)), (Some(2), None)],
        "open task keeps its newest findings"
    );

    let full = parse(&env, "status --json --full");
    assert!(reviews(&full, "t1")[0]["conclusion"].is_string());
    assert_eq!(
        counts(&reviews(&full, "t1")),
        [(Some(2), None), (Some(1), None)]
    );
    assert_eq!(
        counts(&reviews(&full, "t2")),
        [(Some(1), None), (Some(2), None)]
    );

    let state: backlot_model::state::StudioState = serde_json::from_value(slim).unwrap();
    assert_eq!(state.tasks.len(), 2);
}

/// `--full` without `--json` prints the historical human view (S7-4b).
#[test]
fn full_without_json_prints_the_historical_view() {
    let (scratch, env) = scratch();
    boundary_studio(&scratch, 1, 0);
    let out = ok(&env, "status --full");
    assert!(out.contains("repo "), "{out}");
    assert!(out.contains("rework cap"), "{out}");
    assert!(out.contains("t0"), "{out}");
}

/// The guide prints a bounded outline for a large topic by default and
/// the whole file with `--full`; nothing is unreachable.
#[test]
fn guide_outline_is_bounded_and_full_prints_everything() {
    let (_scratch, env) = scratch();
    let outline = ok(&env, "guide guide");
    let whole = ok(&env, "guide guide --full");

    // The outline keeps every real heading (outside a code fence) but not
    // the prose.
    let mut in_code = false;
    let mut headings = Vec::new();
    for line in whole.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if !in_code && line.starts_with('#') {
            headings.push(line);
        }
    }
    assert!(!headings.is_empty());
    for h in &headings {
        assert!(
            outline.lines().any(|l| l == *h),
            "outline missed heading {h:?}"
        );
    }
    assert!(
        outline.len() < whole.len() / 4,
        "outline ({}) is not materially smaller than the whole ({})",
        outline.len(),
        whole.len()
    );
    assert!(
        outline.len() < 8 * 1024,
        "outline is {} bytes, over the 8 KiB bound",
        outline.len()
    );
    assert!(
        outline.contains("--full"),
        "outline never names --full:\n{outline}"
    );
}

/// A small topic prints whole by default — the outline threshold only
/// applies to large files.
#[test]
fn a_small_topic_prints_whole() {
    let (_scratch, env) = scratch();
    let out = ok(&env, "guide plan");
    assert!(out.starts_with("# Studio plan"), "{out}");
    assert!(!out.contains("outline only"), "a small topic was outlined");
}

/// The listed `--help` names `--full`, and the listing still names every
/// topic once.
#[test]
fn guide_help_names_full_and_lists_topics() {
    let (_scratch, env) = scratch();
    let help = ok(&env, "guide --help");
    assert!(help.contains("--full"), "{help}");
    let listing = ok(&env, "guide");
    assert!(listing.lines().any(|l| l.trim_start().starts_with("guide")));
}
