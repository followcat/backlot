//! Reduce, validation, wanted, summary and metrics tests for studio parking.

use std::collections::BTreeMap;

use crate::event::EventKind;
use crate::metrics::{MetricsInput, StudioEventsInput, compute_metrics};
use crate::state::{StudioState, replay};
use crate::summary::{Summary, summary};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

fn ready_events() -> Vec<crate::event::Event> {
    // A requirement without an opened plan/dispatch chain owes no role step.
    base_events()[..2].to_vec()
}

fn ready_state() -> StudioState {
    replay(&ready_events())
}

fn parked_events() -> Vec<crate::event::Event> {
    let mut events = ready_events();
    events.push(ev(
        5,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(2_000),
            reason: None,
        },
    ));
    events
}

fn started(role: &str, session: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(format!("bl-acme-shop-{role}")),
        actor: None,
        session_id: Some(session.into()),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

fn closed(role: &str) -> EventKind {
    EventKind::RoleClosed {
        role: role.into(),
        reason: Some(crate::park::PARKED.into()),
    }
}

fn summary_for(state: StudioState) -> Summary {
    summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    )
}

#[test]
fn parked_reduces_episode_summary_and_parked_role_rows() {
    let mut events = parked_events();
    events.push(ev(6, "stage", started("producer", "sess-p")));
    events.push(ev(7, "stage", closed("producer")));
    events.push(ev(8, "stage", started("director", "sess-d")));
    events.push(ev(9, "stage", closed("director")));
    let state = replay(&events);
    let parked = state.parked.as_ref().expect("active parked mark");
    assert_eq!(parked.by, "stage");
    assert_eq!(parked.quiet_since_ms, Some(2_000));
    assert_eq!(state.parks.len(), 1);
    assert!(state.parks[0].unparked_seq.is_none());
    assert_eq!(
        state.roles["producer"].close_reason.as_deref(),
        Some(crate::park::PARKED)
    );

    let sum = summary_for(state);
    let studio = &sum.studios[0];
    let ps = studio.parked.as_ref().expect("summary parked state");
    assert_eq!(ps.mode, "auto");
    assert_eq!(ps.by, "stage");
    for role in ["producer", "director"] {
        let row = studio.roles.iter().find(|r| r.role == role).unwrap();
        assert_eq!(row.state, "parked");
        assert!(row.resumable);
    }
}

#[test]
fn held_and_parked_are_independent() {
    let mut events = parked_events();
    events.push(ev(
        6,
        "hollywood",
        EventKind::StudioHeld {
            reason: Some("keep it".into()),
        },
    ));
    let state = replay(&events);
    assert!(state.held);
    assert!(state.parked.is_some());

    let mut events = events.clone();
    events.push(ev(7, "user", EventKind::StudioUnheld {}));
    let state = replay(&events);
    assert!(!state.held);
    assert!(state.parked.is_some(), "unhold does not unpark");

    events.push(ev(
        8,
        "user",
        EventKind::StudioUnparked {
            cause: "manual".into(),
            reason: None,
        },
    ));
    let state = replay(&events);
    assert!(state.parked.is_none());
    assert!(!state.held);
}

#[test]
fn a_cast_change_alone_neither_parks_nor_unparks() {
    let state = ready_state();
    let mut cast = crate::cast::CastSettings::of(&state).unwrap();
    cast.park_after_s = 0;
    assert_eq!(
        validate(&state, &new_ev("user", cast.event_kind(None))),
        Ok(())
    );

    let mut events = ready_events();
    events.push(ev(5, "user", cast.event_kind(None)));
    let state = replay(&events);
    assert!(state.parked.is_none(), "a cast change never parks");

    let mut events = parked_events();
    events.push(ev(6, "user", cast.event_kind(None)));
    let state = replay(&events);
    assert!(state.parked.is_some(), "a cast change never unparks");
    assert_eq!(state.studio.as_ref().unwrap().park_after_s, 0);
}

#[test]
fn park_validation_permissions_and_ledger_blockers() {
    let state = ready_state();
    let kind = EventKind::StudioParked {
        quiet_since_ms: None,
        reason: Some("offline".into()),
    };
    for role in ["user", "hollywood", "stage"] {
        assert_eq!(
            validate(&state, &new_ev(role, kind.clone())),
            Ok(()),
            "{role}"
        );
    }
    for role in [
        "producer",
        "director",
        "writer",
        "supervisor",
        "actor-t1-c1",
    ] {
        assert!(
            matches!(
                validate(&state, &new_ev(role, kind.clone())),
                Err(Refusal::RoleBound { .. })
            ),
            "{role}"
        );
    }

    // A cast, non-terminal task is ledger-visible work and the refusal names its actor.
    let busy = state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    assert!(matches!(
        validate(&busy, &new_ev("user", kind.clone())),
        Err(Refusal::ParkBlocked(why)) if why.contains("actor-t1-c1")
    ));

    // A user-owned finish step does not block; a role-owned step does.
    assert!(crate::park::ledger_blockers(&state).is_empty());
    let role_step = state_with(&base_events(), vec![]);
    assert!(
        crate::park::ledger_blockers(&role_step)
            .iter()
            .any(|b| b.detail.contains("cast t1"))
    );

    let parked = replay(&parked_events());
    assert_eq!(
        validate(&parked, &new_ev("user", kind)),
        Err(Refusal::AlreadyParked)
    );
    assert_eq!(
        validate(
            &parked,
            &new_ev(
                "user",
                EventKind::StudioUnparked {
                    cause: "manual".into(),
                    reason: None,
                },
            ),
        ),
        Ok(())
    );
    assert_eq!(
        validate(
            &state,
            &new_ev(
                "user",
                EventKind::StudioUnparked {
                    cause: "manual".into(),
                    reason: None,
                },
            ),
        ),
        Err(Refusal::NotParked)
    );
}

fn queued(seq: u64, from: &str, to: &str, purpose: Option<&str>) -> crate::event::Event {
    ev(
        seq,
        from,
        EventKind::MessageQueued {
            to: to.into(),
            file: Some(format!("messages/{seq}.md")),
            purpose: purpose.map(String::from),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

#[test]
fn messages_the_stage_would_not_deliver_now_do_not_block_parking() {
    // A repo-note proposal waits for its card, a decision for a closed
    // writer waits for the writer's next start, and a message for an
    // actor whose task is long gone is never delivered. None of them is
    // work the stage can do now.
    let mut events = ready_events();
    events.push(queued(3, "producer", "producer", Some("repo_note")));
    events.push(queued(4, "producer", "writer", Some("decision")));
    events.push(queued(5, "director", "actor-a", None));
    let state = replay(&events);
    assert!(
        crate::park::ledger_blockers(&state).is_empty(),
        "{:?}",
        crate::park::ledger_blockers(&state)
    );

    // A message the stage will deliver to a seat it keeps up still blocks.
    events.push(queued(6, "user", "director", None));
    let state = replay(&events);
    assert!(
        crate::park::ledger_blockers(&state)
            .iter()
            .any(|b| b.detail.contains("message 6")),
        "{:?}",
        crate::park::ledger_blockers(&state)
    );
}

#[test]
fn a_closed_roles_old_job_progress_does_not_block_parking() {
    let mut events = ready_events();
    events.push(ev(3, "stage", started("actor-t9-c1", "sess-a")));
    events.push(ev(
        4,
        "actor-t9-c1",
        EventKind::RoleProgress {
            role: "actor-t9-c1".into(),
            task: None,
            text: "job: full test run".into(),
            progress_kind: Default::default(),
        },
    ));
    let running = replay(&events);
    assert!(
        crate::park::ledger_blockers(&running)
            .iter()
            .any(|b| b.detail.contains("running work")),
        "{:?}",
        crate::park::ledger_blockers(&running)
    );

    events.push(ev(
        5,
        "stage",
        EventKind::RoleClosed {
            role: "actor-t9-c1".into(),
            reason: Some("no longer desired".into()),
        },
    ));
    let closed = replay(&events);
    assert!(
        crate::park::ledger_blockers(&closed).is_empty(),
        "{:?}",
        crate::park::ledger_blockers(&closed)
    );
}

#[test]
fn unpark_finish_and_reopen_close_episodes() {
    let mut events = parked_events();
    events.push(ev(
        6,
        "stage",
        EventKind::StudioUnparked {
            cause: "next step".into(),
            reason: None,
        },
    ));
    let state = replay(&events);
    assert!(state.parked.is_none());
    assert_eq!(state.parks[0].unparked_cause.as_deref(), Some("next step"));

    let mut events = parked_events();
    events.push(ev(
        6,
        "user",
        EventKind::StudioFinished {
            reason: "done".into(),
        },
    ));
    let state = replay(&events);
    assert!(state.parked.is_none());
    assert_eq!(
        state.parks[0].unparked_cause.as_deref(),
        Some("studio.finished")
    );

    events.push(ev(
        7,
        "user",
        EventKind::StudioReopened {
            reason: "more".into(),
            card: None,
        },
    ));
    let state = replay(&events);
    assert!(state.parked.is_none());
    assert_eq!(
        state.parks.len(),
        1,
        "reopen starts unparked without a new episode"
    );
}

#[test]
fn parked_wakes_only_the_addressed_fixed_seat_for_any_message() {
    let mut events = parked_events();
    events.push(ev(6, "stage", started("producer", "sess-p")));
    events.push(ev(7, "stage", closed("producer")));
    events.push(ev(8, "stage", started("director", "sess-d")));
    events.push(ev(9, "stage", closed("director")));
    events.push(ev(
        10,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/10.md".into()),
            purpose: Some("repo_note".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    let state = replay(&events);
    let wanted = crate::wanted::wanted_roles(&state);
    assert!(wanted.iter().any(|w| w.role == "director"), "{wanted:?}");
    assert!(!wanted.iter().any(|w| w.role == "producer"), "{wanted:?}");
}

#[test]
fn a_message_delivered_before_the_park_does_not_wake_its_seat() {
    // The producer read a notice and wrote nothing after it; the studio
    // then went quiet and parked. That old delivery is not a wake.
    let mut events = ready_events();
    events.push(ev(
        3,
        "user",
        EventKind::MessageQueued {
            to: "producer".into(),
            file: Some("messages/3.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    events.push(ev(4, "stage", EventKind::MessageDelivered { target: 3 }));
    events.push(ev(
        5,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(4_000),
            reason: None,
        },
    ));
    events.push(ev(6, "stage", started("producer", "sess-p")));
    events.push(ev(7, "stage", closed("producer")));
    let state = replay(&events);
    assert!(!crate::wanted::park_message_holds(&state, "producer"));
    let wanted = crate::wanted::wanted_roles(&state);
    assert!(!wanted.iter().any(|w| w.role == "producer"), "{wanted:?}");
}

#[test]
fn park_events_round_trip_and_old_created_events_default_idle_config() {
    for kind in [
        EventKind::StudioParked {
            quiet_since_ms: Some(7),
            reason: Some("manual".into()),
        },
        EventKind::StudioUnparked {
            cause: "manual".into(),
            reason: None,
        },
    ] {
        let event = ev(9, "user", kind.clone());
        let wire = serde_json::to_string(&event).unwrap();
        let parsed: crate::event::Event = serde_json::from_str(&wire).unwrap();
        assert_eq!(parsed.kind, kind);
    }

    // A pre-park `studio.created` line has no field; serde fills the default
    // rather than treating the event as unknown.
    let event = ev(1, "user", studio_kind());
    let mut value = serde_json::to_value(&event).unwrap();
    value.as_object_mut().unwrap().remove("park_after_s");
    let parsed: crate::event::Event = serde_json::from_value(value).unwrap();
    let state = replay(&[parsed]);
    assert_eq!(
        state.studio.as_ref().unwrap().park_after_s,
        crate::park::DEFAULT_PARK_AFTER_S
    );
    assert!(state.parked.is_none());
    assert!(state.parks.is_empty());
}

#[test]
fn metrics_count_studio_parked_time_and_wake_on_tell_only() {
    let mut events = ready_events();
    // seq-derived timestamps: park at 5s, wake director at 8s, unpark at 12s.
    events.push(ev(
        5,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(1_000),
            reason: None,
        },
    ));
    events.push(ev(
        8,
        "stage",
        EventKind::RoleResumed {
            role: "director".into(),
            terminal: Some("t8".into()),
            actor: None,
            session_id: Some("sess-d".into()),
            reason: Some(crate::park::PARKED.into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    ));
    events.push(ev(
        12,
        "stage",
        EventKind::StudioUnparked {
            cause: "next step".into(),
            reason: None,
        },
    ));
    // The fixed seats' ordinary restart after unpark is not a park wake.
    events.push(ev(
        13,
        "stage",
        EventKind::RoleResumed {
            role: "producer".into(),
            terminal: Some("t13".into()),
            actor: None,
            session_id: Some("sess-p".into()),
            reason: Some(crate::park::PARKED.into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    ));
    let report = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events,
            signals: Some(Vec::new()),
            usage: None,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 20_000,
    });
    let m = &report.studios[0];
    assert_eq!(m.parked_ms, 7_000);
    assert_eq!(m.park_wakes, 1);
    assert_eq!(report.all.parked_ms, 7_000);
    assert_eq!(report.all.park_wakes, 1);
}
