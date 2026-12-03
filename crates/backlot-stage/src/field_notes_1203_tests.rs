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

/// §21: a `Switch Model` menu left open on a role's screen must hold
/// deliveries (`Blocked`, so the stage never types into it) while raising
/// neither a `question` nor a `permission prompt`. The work read is
/// `Blocked`, but both episodes skip the picker, and the stall rule never
/// counts a `Blocked` role.
#[test]
fn a_model_picker_holds_deliveries_without_a_question_or_prompt() {
    assert_eq!(
        runners::work_state("agy", AGY_MODEL_PICKER),
        Work::Blocked,
        "a Switch Model menu must hold deliveries (Blocked)"
    );
    assert!(
        !question::in_episode("agy", Work::Blocked, None, AGY_MODEL_PICKER, None),
        "a Switch Model menu must not enter the question episode"
    );
    assert!(!permit::in_episode(Work::Blocked, AGY_MODEL_PICKER));
    assert!(runners::work::settings_picker(AGY_MODEL_PICKER));
    // A blocked role is never stall-eligible, so a picker left open
    // never escalates as a needs-you item.
    assert!(!crate::stall::eligible("producer", None, Work::Blocked));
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

    // The empty-composer override is agy only: an unrecognised prompt on
    // another runner keeps its blocked report and is never masked as idle.
    assert!(!runners::work::no_prompt_on_screen(
        "claude",
        AGY_EMPTY_AFTER_TURN
    ));
    assert_eq!(
        crate::signin::effective_structured("claude", &term, AGY_EMPTY_AFTER_TURN),
        Some(Work::Blocked),
        "a non-agy runner keeps its blocked report over an empty box"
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

/// §20: one account with a limited model group and a healthy one shows
/// both — `agy:default/gemini STALLED`, `agy:default/claude ok` — so a
/// person or Hollywood never reads the whole account as unusable when
/// its Claude roles run normally.
#[test]
fn one_account_with_two_model_groups_shows_both_quota_states() {
    use backlot_model::summary::{AccountRoleSummary, AccountSummary, QuotaWindow};
    let role = |studio: &str, role: &str, model: &str, stalled: bool| AccountRoleSummary {
        studio: studio.into(),
        role: role.into(),
        model: model.into(),
        active: true,
        working: false,
        held: false,
        stalled,
    };
    let t0 = 1_000_000_000_000u64;
    let reset = t0 + 5 * 3_600_000;
    let acct = AccountSummary {
        id: "agy:default".into(),
        runner: "agy".into(),
        source: String::new(),
        active: 3,
        working: 1,
        max_active: None,
        room: None,
        queued: 0,
        stalled: true,
        last_stall_ms: Some(t0),
        reset_at_ms: Some(reset),
        window: Some(QuotaWindow::Long),
        roles: vec![
            role("acme-shop", "producer", "gemini-4-hydrogen-xhigh", true),
            // The same account's Claude roles work normally.
            role("acme-shop", "director", "claude-opus-5-5-high", false),
            role("acme-shop", "actor-t1-c1", "claude-opus-5-5-high", false),
        ],
    };

    // The account's own quota view splits by group.
    let groups = acct.quota_groups();
    assert_eq!(groups.len(), 2, "{groups:?}");
    let gemini = groups.iter().find(|g| g.group == "gemini").unwrap();
    let claude = groups.iter().find(|g| g.group == "claude").unwrap();
    assert!(gemini.stalled);
    assert!(!claude.stalled);

    // Single-studio `backlot status`'s account footer shows both groups.
    let footer = crate::hrender_accounts::studio_accounts_footer(
        "acme-shop",
        std::slice::from_ref(&acct),
        t0,
    );
    assert!(footer.contains("agy:default/gemini STALLED"), "{footer}");
    assert!(footer.contains("agy:default/claude ok"), "{footer}");

    // `status --all`'s accounts block shows both too.
    let block = crate::hrender_accounts::accounts_block(&[acct], t0);
    assert!(block.contains("agy:default/gemini STALLED"), "{block}");
    assert!(block.contains("agy:default/claude ok"), "{block}");
}

/// An account whose roles share one model group keeps the plain
/// one-line account state — the split appears only when it is meaningful.
#[test]
fn one_group_account_keeps_its_single_line() {
    use backlot_model::summary::{AccountRoleSummary, AccountSummary};
    let acct = AccountSummary {
        id: "claude:default".into(),
        runner: "claude".into(),
        source: String::new(),
        active: 1,
        working: 0,
        max_active: None,
        room: None,
        queued: 0,
        stalled: false,
        last_stall_ms: None,
        reset_at_ms: None,
        window: None,
        roles: vec![AccountRoleSummary {
            studio: "acme-shop".into(),
            role: "producer".into(),
            model: "claude-opus-5-5".into(),
            active: true,
            working: false,
            held: false,
            stalled: false,
        }],
    };
    assert_eq!(acct.quota_groups().len(), 1);
    let footer = crate::hrender_accounts::studio_accounts_footer("acme-shop", &[acct], 0);
    assert!(footer.contains("claude:default: ok"), "{footer}");
    assert!(!footer.contains("/claude "), "{footer}");
}
