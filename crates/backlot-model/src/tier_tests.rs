//! Tier model and cast-rule tests (AD-4/AD-5). Neutral data only.

use crate::event::*;
use crate::state::{TaskStatus, replay};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

fn studio_with_candidate_tier(tier: Option<Tier>) -> Vec<Event> {
    let mut events = base_events();
    let EventKind::StudioCreated { candidates, .. } = &mut events[0].kind else {
        unreachable!()
    };
    candidates[0].tier = tier;
    events
}

fn state_with_tiers(
    candidate_tier: Option<Tier>,
    task_tier_value: Option<Tier>,
) -> crate::StudioState {
    let mut events = studio_with_candidate_tier(candidate_tier);
    if let Some(tier) = task_tier_value {
        events.push(ev(4, "director", task_tier("t1", tier)));
    }
    replay(&events)
}

fn cast_with(task: &str, name: &str, tag: &str, reason: &str, tier_override: bool) -> EventKind {
    let mut kind = cast(task, name, tag);
    let EventKind::TaskCast {
        reason: r,
        tier_override: o,
        ..
    } = &mut kind
    else {
        unreachable!()
    };
    *r = reason.into();
    *o = tier_override;
    kind
}

#[test]
fn tier_serializes_in_snake_case_and_rejects_every_other_value() {
    for (tier, wire) in [(Tier::Lead, "lead"), (Tier::Support, "support")] {
        assert_eq!(serde_json::to_string(&tier).unwrap(), format!("\"{wire}\""));
        assert_eq!(
            serde_json::from_str::<Tier>(&format!("\"{wire}\"")).unwrap(),
            tier
        );
        assert_eq!(tier.as_str(), wire);
    }
    for bad in ["\"Lead\"", "\"high\"", "\"\"", "null", "true", "1"] {
        assert!(serde_json::from_str::<Tier>(bad).is_err(), "{bad}");
    }
}

#[test]
fn candidate_tier_round_trips_in_studio_events_and_stays_absent_on_old_json() {
    let mut lead = candidate("actor-a", "a");
    lead.tier = Some(Tier::Lead);
    let json = serde_json::to_string(&lead).unwrap();
    assert!(json.contains("\"tier\":\"lead\""), "{json}");
    assert_eq!(serde_json::from_str::<Candidate>(&json).unwrap(), lead);

    let old: Candidate = serde_json::from_str(
        r#"{"name":"legacy","runner":"fake","model":"m","permission_profile":"standard"}"#,
    )
    .unwrap();
    assert_eq!(old.tier, None);
    assert!(!serde_json::to_string(&old).unwrap().contains("\"tier\""));

    let events = studio_with_candidate_tier(Some(Tier::Support));
    let state = replay(&events);
    assert_eq!(
        state.studio.as_ref().unwrap().candidates[0].tier,
        Some(Tier::Support)
    );
}

#[test]
fn task_tier_deserializes_reduces_corrects_and_replays() {
    let line = r#"{"seq":4,"ts_ms":4000,"by":{"role":"director"},"kind":"task.tier","task":"t1","tier":"lead"}"#;
    let event: Event = serde_json::from_str(line).unwrap();
    assert!(matches!(
        event.kind,
        EventKind::TaskTier {
            tier: Tier::Lead,
            ..
        }
    ));
    assert_eq!(event.kind.name(), "task.tier");
    assert!(EventKind::is_known_tag("task.tier"));

    let mut events = base_events();
    events.push(ev(4, "director", task_tier("t1", Tier::Lead)));
    events.push(ev(5, "director", task_tier("t1", Tier::Support)));
    let state = replay(&events);
    assert_eq!(state.tasks["t1"].tier, Some(Tier::Support));
    assert_eq!(state.tasks["t1"].status, TaskStatus::Created);
}

#[test]
fn task_tier_is_refused_missing_post_cast_and_post_terminal() {
    let state = replay(&base_events());
    assert_eq!(
        validate(&state, &new_ev("director", task_tier("t9", Tier::Lead))),
        Err(Refusal::NoTask("t9".into()))
    );

    let casted = state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    assert_eq!(
        validate(&casted, &new_ev("director", task_tier("t1", Tier::Support))),
        Err(Refusal::TierLocked { task: "t1".into() })
    );

    let closed = state_with(
        &base_events(),
        vec![("user", task_state("t1", TaskStateChange::Abandoned, "cut"))],
    );
    assert_eq!(
        validate(&closed, &new_ev("director", task_tier("t1", Tier::Support))),
        Err(Refusal::Terminal {
            task: "t1".into(),
            status: TaskStatus::Abandoned,
        })
    );
}

#[test]
fn support_candidate_on_lead_task_is_refused_with_the_override_path() {
    let state = state_with_tiers(Some(Tier::Support), Some(Tier::Lead));
    let err = validate(&state, &new_ev("director", cast("t1", "actor-a", "a"))).unwrap_err();
    assert_eq!(
        err,
        Refusal::TierMismatch {
            task: "t1".into(),
            candidate: "actor-a".into(),
        }
    );
    assert_eq!(
        err.to_string(),
        "task 't1' is lead-tier; candidate 'actor-a' is support-tier (record a tier override reason to cast anyway)"
    );
}

#[test]
fn an_override_cast_preserves_the_flag_and_reason_in_history() {
    let state = state_with_tiers(Some(Tier::Support), Some(Tier::Lead));
    let kind = cast_with("t1", "actor-a", "a", "deadline needs this pairing", true);
    assert_eq!(validate(&state, &new_ev("director", kind.clone())), Ok(()));
    let mut events = studio_with_candidate_tier(Some(Tier::Support));
    events.push(ev(4, "director", task_tier("t1", Tier::Lead)));
    events.push(ev(5, "director", kind));
    let replayed = replay(&events);
    let record = replayed.tasks["t1"].cast.as_ref().unwrap();
    assert!(record.tier_override);
    assert_eq!(record.reason, "deadline needs this pairing");
    assert_eq!(replayed.tasks["t1"].casts.len(), 1);
}

#[test]
fn tier_override_requires_a_non_whitespace_reason() {
    let state = state_with_tiers(Some(Tier::Support), Some(Tier::Lead));
    for reason in ["", " \t\n"] {
        assert_eq!(
            validate(
                &state,
                &new_ev("director", cast_with("t1", "actor-a", "a", reason, true)),
            ),
            Err(Refusal::TierOverrideReasonEmpty { task: "t1".into() }),
            "{reason:?}"
        );
    }
}

#[test]
fn every_other_tier_combination_casts_exactly_as_before() {
    for (candidate_tier, task_tier) in [
        (Some(Tier::Lead), Some(Tier::Lead)),
        (Some(Tier::Support), Some(Tier::Support)),
        (Some(Tier::Support), None),
        (None, Some(Tier::Lead)),
        (None, None),
    ] {
        let state = state_with_tiers(candidate_tier, task_tier);
        assert_eq!(
            validate(&state, &new_ev("director", cast("t1", "actor-a", "a"))),
            Ok(()),
            "candidate {candidate_tier:?}, task {task_tier:?}"
        );
    }
}

#[test]
fn old_task_cast_json_without_tier_override_deserializes_and_replays_false() {
    let line = r#"{"seq":4,"ts_ms":4000,"by":{"role":"director"},"kind":"task.cast","task":"t1","candidate":"actor-a","actor":{"runner":"runner-a","model":"model-a","effort":"high","permission_profile":"standard"},"reason":"picked"}"#;
    let event: Event = serde_json::from_str(line).unwrap();
    match &event.kind {
        EventKind::TaskCast { tier_override, .. } => assert!(!tier_override),
        other => panic!("wrong event: {other:?}"),
    }
    assert!(
        !serde_json::to_string(&event.kind)
            .unwrap()
            .contains("tier_override")
    );

    let mut events = base_events();
    events.push(event);
    let state = replay(&events);
    assert!(!state.tasks["t1"].cast.as_ref().unwrap().tier_override);
}

#[test]
fn an_old_no_tier_ledger_replays_unchanged() {
    let state = state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    assert_eq!(state.studio.as_ref().unwrap().candidates[0].tier, None);
    assert_eq!(state.tasks["t1"].tier, None);
    assert!(!state.tasks["t1"].cast.as_ref().unwrap().tier_override);
    assert_eq!(state.tasks["t1"].status, TaskStatus::Running);
}

#[test]
fn task_tier_role_matrix_matches_task_creation_and_casting() {
    let state = replay(&base_events());
    for role in ["user", "producer", "director"] {
        assert_eq!(
            validate(&state, &new_ev(role, task_tier("t1", Tier::Lead))),
            Ok(()),
            "{role}"
        );
    }
    for role in ["writer", "stage", "actor-t1-c1"] {
        assert_eq!(
            validate(&state, &new_ev(role, task_tier("t1", Tier::Lead))),
            Err(Refusal::RoleBound {
                role: role.into(),
                who: "the user, the producer or the director",
            }),
            "{role}"
        );
    }
}
