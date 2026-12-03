//! Fail-first and regression tests for field-notes-1203 fixes.

use crate::permit;
use crate::question;
use crate::runners::{self, dialog};
use backlot_model::summary::Work;

const AGY_MODEL_PICKER: &str = include_str!("../tests/fixtures/agy/model-picker.txt");
const AGY_EMPTY_AFTER_TURN: &str = include_str!("../tests/fixtures/agy/empty-input-after-turn.txt");
const AGY_PERM_COMMAND: &str = include_str!("../tests/fixtures/agy/perm-command.txt");
const AGY_PLAN_QUESTION: &str = include_str!("../tests/fixtures/agy/plan-question.txt");
const AGY_IDLE_LAUNCH: &str = include_str!("../tests/fixtures/agy/idle-launch.txt");

/// §21: a `Switch Model` menu left open on a role's screen is the
/// person's own choice, not a `question`. Neither the work read nor the
/// question episode may call it blocked/util, and it must not raise
/// `question: Orchestrator; needs the user`.
#[test]
fn a_model_picker_is_neither_a_question_nor_a_prompt() {
    assert_eq!(
        runners::work_state("agy", AGY_MODEL_PICKER),
        Work::Waiting,
        "a Switch Model menu must read idle, not blocked"
    );
    assert!(
        !question::in_episode("agy", Work::Blocked, None, AGY_MODEL_PICKER, None),
        "a Switch Model menu must not enter the question episode"
    );
    assert!(!permit::in_episode(Work::Blocked, AGY_MODEL_PICKER));
    assert!(runners::work::settings_picker(AGY_MODEL_PICKER));
    // The old guess read its cursor line as the question.
    assert_ne!(
        dialog::question_summary(AGY_MODEL_PICKER).as_deref(),
        Some("Orchestrator (Neon)")
    );
}

/// §21: an agy role that finished its turn and sits at an empty input
/// box, its last report above, is idle — not a `permission prompt`.
#[test]
fn an_empty_input_after_a_turn_is_idle_not_a_prompt() {
    assert_eq!(
        runners::work_state("agy", AGY_EMPTY_AFTER_TURN),
        Work::Waiting,
        "an empty input box after a turn must read idle"
    );
    assert!(
        !runners::work::recognized_permission("agy", AGY_EMPTY_AFTER_TURN),
        "an empty input box is no permission prompt"
    );
    assert!(!question::in_episode(
        "agy",
        Work::Waiting,
        None,
        AGY_EMPTY_AFTER_TURN,
        None
    ));
    // The idle read is what keeps the permission pass from opening an
    // episode at all — it only ever sees the sampled work.
    let idle = runners::work_state("agy", AGY_EMPTY_AFTER_TURN);
    assert!(!permit::in_episode(idle, AGY_EMPTY_AFTER_TURN));

    // A core that wrongly reports `blocked` over the empty input box is
    // corrected to waiting — the sampled work the passes see.
    let term = crate::reconcile::LiveTerminal {
        status: Some(hc_proto::terminal::Status {
            state: "blocked".into(),
            kind: Some("permission".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        crate::signin::effective_structured("agy", &term, AGY_EMPTY_AFTER_TURN),
        Some(Work::Waiting),
        "a blocked report over an empty input box must read idle"
    );
    // A real picker over the same core report still reads blocked.
    let picker = crate::reconcile::LiveTerminal {
        status: Some(hc_proto::terminal::Status {
            state: "blocked".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        crate::signin::effective_structured("agy", &picker, AGY_PERM_COMMAND),
        Some(Work::Blocked)
    );
}

/// The real prompt fixtures still classify as prompts: an approval
/// control on screen (Yes/No tied to a command or a plan question).
#[test]
fn the_agy_prompt_fixtures_still_block() {
    for screen in [AGY_PERM_COMMAND, AGY_PLAN_QUESTION] {
        assert_eq!(runners::work_state("agy", screen), Work::Blocked);
    }
    assert!(runners::work::recognized_permission(
        "agy",
        AGY_PERM_COMMAND
    ));
    assert!(question::in_episode(
        "agy",
        Work::Blocked,
        None,
        AGY_PLAN_QUESTION,
        None
    ));
}

/// A permission prompt needs approval controls on screen: an Allow/Deny
/// or Yes/No choice. A `blocked` screen with no such control is not a
/// prompt (and not the user's).
#[test]
fn a_permission_prompt_needs_approval_controls() {
    // The fixture's picker carries Yes/No options tied to a command — a
    // prompt.
    assert!(permit::in_episode(Work::Blocked, AGY_PERM_COMMAND));
    // A bare blocked terminal with neither a picker nor an ask is not a
    // prompt episode; the empty-input-after-turn screen is the case.
    assert_eq!(runners::work_state("agy", AGY_IDLE_LAUNCH), Work::Waiting);
}
