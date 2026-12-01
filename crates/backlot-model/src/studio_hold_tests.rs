//! Reduce, summary, and role validation tests for `studio.held` and
//! `studio.unheld`.

use std::collections::BTreeMap;

use crate::event::{EventKind, TaskStateChange};
use crate::state::{StudioState, replay};
use crate::summary::{Summary, summary};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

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

fn ready_state() -> StudioState {
    state_with(
        &base_events(),
        vec![("user", task_state("t1", TaskStateChange::Abandoned, "done"))],
    )
}

#[test]
fn hold_and_unhold_toggle_held_without_changing_ready_to_finish() {
    let mut events = base_events();
    events.push(ev(
        4,
        "user",
        task_state("t1", TaskStateChange::Abandoned, "done"),
    ));
    let before = summary_for(replay(&events));
    assert!(before.studios[0].ready_to_finish);
    assert!(!before.studios[0].held);

    events.push(ev(
        5,
        "hollywood",
        EventKind::StudioHeld {
            reason: Some("keep it open for now".into()),
        },
    ));
    let held_state = replay(&events);
    assert!(held_state.held);
    let held_sum = summary_for(held_state);
    assert!(held_sum.studios[0].held);
    assert!(held_sum.studios[0].ready_to_finish);

    events.push(ev(6, "user", EventKind::StudioUnheld {}));
    let unheld_state = replay(&events);
    assert!(!unheld_state.held);
    let unheld_sum = summary_for(unheld_state);
    assert!(!unheld_sum.studios[0].held);
    assert!(unheld_sum.studios[0].ready_to_finish);
}

#[test]
fn new_work_and_reopen_clear_held() {
    let hold = ("hollywood", EventKind::StudioHeld { reason: None });

    // A new task clears `held`, and closing it leaves `ready_to_finish` true cleanly.
    let s_task = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            hold.clone(),
            ("director", task_created("t2", "fix", 1)),
        ],
    );
    assert!(!s_task.held);
    let sum_open = summary_for(s_task);
    assert!(!sum_open.studios[0].held);
    assert!(!sum_open.studios[0].ready_to_finish);

    let s_task_closed = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            hold.clone(),
            ("director", task_created("t2", "fix", 1)),
            ("user", task_state("t2", TaskStateChange::Abandoned, "done")),
        ],
    );
    let sum_back = summary_for(s_task_closed);
    assert!(!sum_back.studios[0].held);
    assert!(sum_back.studios[0].ready_to_finish);

    // A requirement version clears `held` and keeps `ready_to_finish`.
    let s_req = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            hold.clone(),
            (
                "producer",
                EventKind::ReqVersion {
                    version: 2,
                    file: "req/v2.md".into(),
                    summary: "follow-up".into(),
                },
            ),
        ],
    );
    assert!(!s_req.held);
    let sum_req = summary_for(s_req);
    assert!(!sum_req.studios[0].held);
    assert!(sum_req.studios[0].ready_to_finish);

    // Finishing clears `held`, and reopening clears `held` and restores `ready_to_finish`.
    let s_finished = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            hold.clone(),
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    assert!(!s_finished.held);

    let s_reopened = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            hold,
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
            (
                "user",
                EventKind::StudioReopened {
                    reason: "more work".into(),
                    card: None,
                },
            ),
        ],
    );
    assert!(!s_reopened.held);
    let sum_reopen = summary_for(s_reopened);
    assert!(!sum_reopen.studios[0].held);
    assert!(sum_reopen.studios[0].ready_to_finish);
}

#[test]
fn old_ledger_and_old_summary_default_held_to_false() {
    let state = replay(&base_events());
    assert!(!state.held);
    let sum = summary_for(state);
    assert!(!sum.studios[0].held);

    // Wire deserialization recognizes both new event tags instead of falling back to Unknown.
    for kind in [
        EventKind::StudioHeld {
            reason: Some("keep it".into()),
        },
        EventKind::StudioUnheld {},
    ] {
        let ev_rec = ev(9, "hollywood", kind.clone());
        let json_ev = serde_json::to_string(&ev_rec).unwrap();
        let parsed_ev: crate::event::Event = serde_json::from_str(&json_ev).unwrap();
        assert_eq!(parsed_ev.kind, kind);
    }

    let json = serde_json::to_string(&sum).unwrap();
    assert!(
        !json.contains("\"held\""),
        "false held skips serialization: {json}"
    );

    let old_summary = r#"{
        "schema": "backlot/1",
        "updated_ms": 7,
        "studios": [{
            "id": "acme-shop",
            "title": "acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "ready_to_finish": true,
            "roles": []
        }]
    }"#;
    let parsed: Summary = serde_json::from_str(old_summary).unwrap();
    assert!(parsed.studios[0].ready_to_finish);
    assert!(!parsed.studios[0].held);
}

#[test]
fn only_user_and_hollywood_may_hold_or_unhold() {
    let state = ready_state();
    let held = EventKind::StudioHeld {
        reason: Some("keep it".into()),
    };
    let unheld = EventKind::StudioUnheld {};

    for kind in [held.clone(), unheld.clone()] {
        assert_eq!(validate(&state, &new_ev("user", kind.clone())), Ok(()));
        assert_eq!(validate(&state, &new_ev("hollywood", kind.clone())), Ok(()));

        for role in [
            "producer",
            "director",
            "writer",
            "supervisor",
            "actor-t1-c1",
            "stage",
        ] {
            assert_eq!(
                validate(&state, &new_ev(role, kind.clone())),
                Err(Refusal::RoleBound {
                    role: role.into(),
                    who: "the user or hollywood",
                }),
                "role {role} must be refused"
            );
        }
        assert_eq!(
            validate(&state, &new_ev("actor", kind.clone())),
            Err(Refusal::BareActor)
        );
    }

    let finished = state_with(
        &base_events(),
        vec![
            ("user", task_state("t1", TaskStateChange::Abandoned, "done")),
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    assert_eq!(
        validate(&finished, &new_ev("user", held.clone())),
        Err(Refusal::AlreadyFinished)
    );
    assert_eq!(
        validate(&finished, &new_ev("user", unheld)),
        Err(Refusal::AlreadyFinished)
    );
    assert_eq!(
        validate(&StudioState::default(), &new_ev("user", held)),
        Err(Refusal::NoStudio)
    );
}
