//! `backlot status` compact default and `--full` at the CLI (S7-4b):
//! a terminal-heavy studio fits one KiB, `--full` restores history, and
//! the `--json` projections stay as they were.

use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, EventKind, PlanKind, TaskStateChange, Verdict};
use backlot_model::testkit::{actor, candidate};
use backlot_model::{EventBy, NewEvent};

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store::{self, Pending};

fn append(dir: &Path, role: &str, kind: EventKind) {
    let name = kind.name();
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap_or_else(|e| panic!("append {role} {name}: {e:?}"));
}

fn cast_identity(name: &str, tag: &str, effort: &str) -> ActorIdentity {
    let mut identity = candidate(name, tag).actor();
    identity.effort = Some(effort.into());
    identity.permission_profile = "worktree".into();
    identity
}

fn started(dir: &Path, role: &str, identity: &ActorIdentity) {
    append(
        dir,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: Some(identity.clone()),
            session_id: Some(format!("s-{role}")),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    );
}

fn accepted(dir: &Path, id: &str, n: u32) {
    append(
        dir,
        "director",
        EventKind::TaskCreated {
            task: id.into(),
            title: format!("task {id}"),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    );
    append(
        dir,
        "director",
        EventKind::TaskCast {
            task: id.into(),
            candidate: "actor-a".into(),
            actor: cast_identity("actor-a", "a", "high"),
            reason: "picked".into(),
            tier_override: false,
            priority: None,
        },
    );
    append(
        dir,
        &format!("actor-{id}-c1"),
        EventKind::TaskDelivered {
            task: id.into(),
            delivery: n,
            actor: cast_identity("actor-a", "a", "high"),
            commits: "a..b".into(),
            report: format!("reports/{id}-d{n}.md"),
            requirement_version: 1,
            checks: Vec::new(),
            usage: None,
        },
    );
    append(
        dir,
        "director",
        EventKind::TaskReviewed {
            task: id.into(),
            delivery: n,
            reviewer: "director".into(),
            verdict: Verdict::Accepted,
            conclusion: "accepted".into(),
            findings: Vec::new(),
            upstream_changes: Vec::new(),
            follow_ups: Vec::new(),
            supervised: false,
        },
    );
}

fn terminal(dir: &Path, id: &str, state: TaskStateChange) {
    append(
        dir,
        "director",
        EventKind::TaskCreated {
            task: id.into(),
            title: format!("task {id}"),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    );
    append(
        dir,
        "director",
        EventKind::TaskState {
            task: id.into(),
            state,
            reason: "fixture".into(),
        },
    );
}

/// A terminal-heavy studio: three accepted tasks, one abandoned, one
/// taken over, one running, one delivered, pending mail, an open
/// permission prompt and one report.
fn heavy_studio() -> (Scratch, Env, PathBuf) {
    let (scratch, env) = scratch();
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}"),
    );
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    append(
        &dir,
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "first cut".into(),
        },
    );
    append(
        &dir,
        "writer",
        EventKind::PlanPublished {
            plan_kind: PlanKind::Plan,
            file: "plan/1-plan.md".into(),
            requirement_version: 1,
        },
    );
    for id in ["t1", "t2", "t3"] {
        accepted(&dir, id, 1);
    }
    terminal(&dir, "t4", TaskStateChange::Abandoned);
    terminal(&dir, "t5", TaskStateChange::TakenOver);
    append(
        &dir,
        "director",
        EventKind::TaskCreated {
            task: "t6".into(),
            title: "still running".into(),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    );
    append(
        &dir,
        "director",
        EventKind::TaskCast {
            task: "t6".into(),
            candidate: "actor-a".into(),
            actor: cast_identity("actor-a", "a", "high"),
            reason: "picked".into(),
            tier_override: false,
            priority: None,
        },
    );
    append(
        &dir,
        "director",
        EventKind::TaskCreated {
            task: "t7".into(),
            title: "waits for review".into(),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    );
    append(
        &dir,
        "director",
        EventKind::TaskCast {
            task: "t7".into(),
            candidate: "actor-b".into(),
            actor: cast_identity("actor-b", "b", "low"),
            reason: "picked".into(),
            tier_override: false,
            priority: None,
        },
    );
    append(
        &dir,
        "actor-t7-c1",
        EventKind::TaskDelivered {
            task: "t7".into(),
            delivery: 1,
            actor: cast_identity("actor-b", "b", "low"),
            commits: "c..d".into(),
            report: "reports/t7-d1.md".into(),
            requirement_version: 1,
            checks: Vec::new(),
            usage: None,
        },
    );
    for to in ["producer", "actor-t6-c1"] {
        append(
            &dir,
            "producer",
            EventKind::MessageQueued {
                to: to.into(),
                file: None,
                purpose: Some("note".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        );
    }
    append(
        &dir,
        "producer",
        EventKind::ReportSent {
            to: "producer".into(),
            node: "integration".into(),
            file: "reports/integration.md".into(),
        },
    );
    append(
        &dir,
        "stage",
        EventKind::AttentionRaised {
            role: "actor-t6-c1".into(),
            reason: "permission prompt".into(),
            detail: "needs the user".into(),
            needs_user: true,
            account: None,
            reset_at_ms: None,
        },
    );
    started(&dir, "producer", &actor("p"));
    started(&dir, "director", &actor("d"));
    started(&dir, "actor-t6-c1", &actor("a"));
    (scratch, env, dir)
}

#[test]
fn compact_status_is_under_one_kib_and_full_restores_history() {
    let (_scratch, env, _dir) = heavy_studio();
    let compact = ok(&env, "status");
    assert!(
        compact.len() < 1_024,
        "compact status must stay under 1 KiB, got {}:\n{compact}",
        compact.len()
    );
    assert!(compact.contains("studio acme-shop"), "{compact}");
    assert!(compact.contains("req v1"), "{compact}");
    assert!(
        compact.contains("tasks (done): 3 accepted, 1 abandoned, 1 taken over (--full to list)"),
        "{compact}"
    );
    assert!(compact.contains("t6"), "active task line: {compact}");
    assert!(compact.contains("messages: 2 queued"), "{compact}");
    assert!(
        compact.contains("latest report: #") && compact.contains("(integration)"),
        "{compact}"
    );
    assert!(
        compact.contains("actor-t6-c1: permission prompt — needs the user"),
        "{compact}"
    );
    assert!(compact.contains("next:"), "{compact}");
    for historical in [
        "repo /home/user/acme-shop",
        "rework cap 2",
        "candidates:",
        "plans:",
        "  reports:",
        "t3",
        "t4",
        "t5",
    ] {
        assert!(
            !compact.contains(historical),
            "compact omitted `{historical}`:\n{compact}"
        );
    }

    let full = ok(&env, "status --full");
    assert!(full.len() > compact.len(), "{full}");
    for restored in [
        "repo /home/user/acme-shop",
        "rework cap 2",
        "candidates:",
        "plans:",
        "reports:",
        "t3",
        "t4",
        "t5",
    ] {
        assert!(full.contains(restored), "missing `{restored}`:\n{full}");
    }
}

#[test]
fn status_all_compact_and_full_both_parse() {
    let (_scratch, env, _dir) = heavy_studio();
    let compact = ok(&env, "status --all");
    assert!(compact.contains("studio acme-shop"), "{compact}");
    assert!(compact.contains("tasks (done):"), "{compact}");
    assert!(!compact.contains("rework cap 2"), "{compact}");
    let full = ok(&env, "status --all --full");
    assert!(full.contains("rework cap 2"), "{full}");
    assert!(full.len() > compact.len(), "{full}");
}

#[test]
fn status_json_default_and_full_stay_unchanged() {
    let (_scratch, env, _dir) = heavy_studio();
    let default: serde_json::Value = serde_json::from_str(&ok(&env, "status --json")).unwrap();
    let full: serde_json::Value = serde_json::from_str(&ok(&env, "status --json --full")).unwrap();
    assert_eq!(default["tasks"]["t1"]["status"], "accepted", "{default}");
    assert_eq!(full["tasks"]["t1"]["status"], "accepted", "{full}");
    assert_eq!(default["tasks"]["t6"]["status"], "running", "{default}");
    assert!(
        default["tasks"]["t4"].get("state_changes").is_none(),
        "default JSON still drops task history: {default}"
    );
    assert!(
        full["tasks"]["t4"].get("state_changes").is_some(),
        "full JSON still carries task history: {full}"
    );
    assert_eq!(
        default["requirement_version"], full["requirement_version"],
        "{default}\n{full}"
    );
}
