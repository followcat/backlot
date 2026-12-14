//! Every model-side attention reason and its class, plus the rule for
//! an unknown reason and the escalation flag.

use super::AttentionClass;

/// `(reason, class)` for the reasons defined in `event.rs` (and the
/// `folder-trust` dialog a `stage.answered` names).
#[test]
fn every_model_reason_has_its_class() {
    let cases = [
        (crate::event::PERMISSION_PROMPT, AttentionClass::Stuck),
        (crate::event::QUESTION, AttentionClass::Stuck),
        (crate::event::STALLED, AttentionClass::Stuck),
        (crate::event::LOOPING, AttentionClass::Stuck),
        (crate::event::NO_PROGRESS, AttentionClass::Info),
        (crate::event::CANNOT_RESUME, AttentionClass::NeedsYou),
        (crate::event::FOLDER_TRUST, AttentionClass::NeedsYou),
    ];
    for (reason, want) in cases {
        assert_eq!(AttentionClass::of(reason, false), want, "{reason}");
    }
    assert_eq!(
        AttentionClass::of(crate::event::PERMISSION_PROMPT, true),
        AttentionClass::NeedsYou
    );
    assert_eq!(
        AttentionClass::of(crate::event::QUESTION, true),
        AttentionClass::NeedsYou
    );
}

/// A stage-side reason that escalates the episode flips it out of
/// `stuck`; an unrecognised reason is never hidden.
#[test]
fn escalation_and_unknown_reasons_are_the_users() {
    assert_eq!(
        AttentionClass::of("rate limited", false),
        AttentionClass::Stuck
    );
    assert_eq!(
        AttentionClass::of("rate limited", true),
        AttentionClass::NeedsYou
    );
    assert_eq!(
        AttentionClass::of("something new", false),
        AttentionClass::NeedsYou
    );
}

/// M-21 regression: `is_prompt_reason` recognises summary attention labels
/// carrying the `" — needs the user"` suffix.
#[test]
fn is_prompt_reason_strips_needs_the_user_suffix() {
    use super::is_prompt_reason;

    for reason in [
        "permission prompt",
        "permission prompt — needs the user",
        "question",
        "question — needs the user",
        "folder-trust",
        "folder-trust — needs the user",
        "folder trust refused — needs the user",
        "confirm dialog — needs the user",
    ] {
        assert!(is_prompt_reason(reason), "expected prompt reason: {reason}");
    }
    for reason in [
        "stalled",
        "stalled — needs the user",
        "owed — needs the user",
        "cannot resume — needs the user",
    ] {
        assert!(!is_prompt_reason(reason), "unexpected prompt reason: {reason}");
    }
}
