//! v9-2: the supervision audit prompt must carry an executable four-step
//! template and a call/step budget, in the raw template and in the prompt a
//! live audit role actually reads.

use std::fs;

use backlot_model::event::{ActorIdentity, Priority};
use backlot_model::state::{AuditTarget, StudioState, Task, TaskStatus};

use crate::reconcile::{RoleKind, Start};
use crate::test_support::TestDir;

/// The exact budget sentence the audit prompt has to state.
const BUDGET: [&str; 2] = [
    "target `<= 18` tool calls (`p50 <= 15`, hard ceiling `25`)",
    "`<= 6` LLM steps (hard ceiling `8`)",
];

/// The four-step template: one acceptance read, one evidence batch, one
/// review batch, and the verdict.
const TEMPLATE: [&str; 16] = [
    "Execution template & call budget",
    "Step 1 — acceptance only",
    "Step 2 — evidence batch (one parallel call)",
    "Step 3 — review batch (one parallel call)",
    "Step 4 — verdict",
    "git log --format=fuller <base..tip>",
    "git diff <base..tip>",
    "wc -l",
    "Never `read_file` a full passing `checks/*.log`",
    "tail -n 15",
    "targeted `rg`",
    "100%",
    ">= 2",
    ">= 5",
    "privacy/hygiene scan",
    "stdin heredoc",
];

/// Every substring the pre-existing `prompts_tests.rs` suite pins. v9-2 may
/// reword the rest of the file but these stay.
const PINNED: [&str; 19] = [
    "Audit evidence and sampling rule",
    "task.checked",
    "checks/*.log",
    "Targeted read-only runs",
    "100%",
    ">= 5",
    ">= 2",
    "prior supervision audit",
    "first supervision audit",
    "full delivery commit range",
    "Stage-verified evidence (factual)",
    "backlot check-run <name> -- <subset>",
    "verify_auto_allow = true",
    "$ROLE_SCRATCH_DIR",
    "Allowed alternatives:",
    "STOP: refused 3 times",
    "--follow-ups <file>",
    "hidden from this brief",
    "never inspect or reconstruct",
];

fn readonly_actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "readonly".into(),
    }
}

fn audit_state() -> StudioState {
    let mut state = StudioState {
        requirement_version: 2,
        ..StudioState::default()
    };
    state.tasks.insert(
        "t2".into(),
        Task {
            id: "t2".into(),
            title: "Supervise t1 d1".into(),
            task_kind: "audit".into(),
            requirement_version: 2,
            acceptance: "plan/10-t2-acceptance.md".into(),
            dependencies: Vec::new(),
            status: TaskStatus::Running,
            paused_from: None,
            rework_rounds: 0,
            priority: Priority::Normal,
            tier: None,
            cast: None,
            casts: Vec::new(),
            deliveries: Vec::new(),
            checked: Vec::new(),
            reviews: Vec::new(),
            finding_reports: Vec::new(),
            state_changes: Vec::new(),
            created_seq: 9,
            created_ts_ms: 0,
            created_by: "director".into(),
            last_ts_ms: 0,
            closed_ts_ms: None,
            closed_seq: None,
            actor_started_ms: None,
            supervised: false,
            audit_for: Some(AuditTarget {
                task: "t1".into(),
                delivery: 1,
                review_seq: 5,
            }),
            follow_up_for: None,
            pending_supervision: None,
            latest_supervision: None,
            supervision_events: Vec::new(),
            disputed_audits: Default::default(),
            audit_verdicts: Vec::new(),
            protect_paths: Vec::new(),
            evidence_policy: backlot_model::event::EvidencePolicy::None,
            preflight_check: None,
            required_artifacts: Vec::new(),
        },
    );
    state
}

fn audit_start() -> Start {
    Start {
        role: "actor-t2-c1".into(),
        kind: RoleKind::Actor,
        task: Some("t2".into()),
        terminal: "bl-acme-shop-actor-t2-c1".into(),
        actor: readonly_actor(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

/// Render the audit prompt a live audit role would read.
fn rendered_audit() -> String {
    let dir = TestDir::new("backlot-prompt-audit-test");
    let state = audit_state();
    let start = audit_start();
    let path = super::prepare(&dir, "acme-shop", &start, &state).expect("render audit prompt");
    fs::read_to_string(path).expect("read audit prompt")
}

fn assert_has(doc: &str, name: &str, wants: &[&str]) {
    for want in wants {
        assert!(doc.contains(want), "{name} misses `{want}`:\n{doc}");
    }
}

fn assert_forbidden(doc: &str, name: &str) {
    for forbidden in ["BACKLOT_SCRATCH_DIR", "check-run --"] {
        assert!(
            !doc.contains(forbidden),
            "{name} contains forbidden `{forbidden}`"
        );
    }
}

#[test]
fn raw_audit_template_states_the_four_steps_and_budget() {
    assert_has(super::SUPERVISOR_AUDIT, "supervisor_audit.md", &BUDGET);
    assert_has(super::SUPERVISOR_AUDIT, "supervisor_audit.md", &TEMPLATE);
    assert_has(
        super::SUPERVISOR_AUDIT,
        "supervisor_audit.md",
        &[
            "Do not open `{req_file}`, `design/`, or `decisions/` in full",
            "one path-scoped `git diff <base..tip> -- <production files>`",
            "Never diff the same file twice",
            "A full `checks/*.log` read is out of budget",
        ],
    );
    assert!(
        !super::SUPERVISOR_AUDIT.contains("inspect `checks/*.log` and read the diff's test hunks"),
        "the old full-log encouragement survived"
    );
    assert_forbidden(super::SUPERVISOR_AUDIT, "supervisor_audit.md");
}

#[test]
fn rendered_audit_prompt_keeps_the_template_and_pinned_rules() {
    let rendered = rendered_audit();
    assert_has(&rendered, "rendered audit prompt", &BUDGET);
    assert_has(&rendered, "rendered audit prompt", &TEMPLATE);
    assert_has(&rendered, "rendered audit prompt", &PINNED);
    assert_forbidden(&rendered, "rendered audit prompt");
    assert!(
        rendered.contains("plan/10-t2-acceptance.md"),
        "rendered audit prompt misses its acceptance brief path"
    );
    assert!(
        rendered.contains("backlot verdict --verdict pass")
            && !rendered.contains("backlot deliver --report"),
        "rendered audit prompt must ask for a verdict, not a delivery"
    );
    for placeholder in ["{acceptance}", "{req_file}", "{permission_profile}"] {
        assert!(
            !rendered.contains(placeholder),
            "rendered audit prompt left `{placeholder}` unfilled"
        );
    }
}

#[test]
fn raw_and_rendered_audit_prompts_keep_every_pinned_substring() {
    let rendered = rendered_audit();
    for (name, doc) in [
        ("raw supervisor_audit.md", super::SUPERVISOR_AUDIT),
        ("rendered audit prompt", rendered.as_str()),
    ] {
        assert_has(doc, name, &PINNED);
        assert_forbidden(doc, name);
    }
}
