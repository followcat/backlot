//! Studio kinds (0.5.0 phase C): `studio.created` may carry one, a
//! later `studio.kind` changes it, and an old ledger without one
//! replays with no kind and no new bytes.

use crate::event::{EventKind, NewEvent, StudioKind};
use crate::state::{apply, replay};
use crate::testkit::{ev, studio_kind};

fn event(kind: Option<StudioKind>) -> EventKind {
    match studio_kind() {
        EventKind::StudioCreated {
            title,
            repo,
            members,
            no_git,
            mode,
            roles,
            candidates,
            rework_cap,
            stall_limit_s,
            nudge_after_s,
            escalate_after_s,
            check_env,
            checks,
            task_budget_s,
            check_timeout_s,
            verify_auto_allow,
            readonly_roots,
            limits,
            compaction,
            park_after_s,
            max_actors,
            push,
            design_gate,
            machine,
            ..
        } => EventKind::StudioCreated {
            title,
            repo,
            members,
            no_git,
            mode,
            studio_kind: kind,
            roles,
            candidates,
            rework_cap,
            stall_limit_s,
            nudge_after_s,
            escalate_after_s,
            check_env,
            checks,
            task_budget_s,
            check_timeout_s,
            verify_auto_allow,
            readonly_roots,
            limits,
            compaction,
            park_after_s,
            max_actors,
            push,
            design_gate,
            machine,
        },
        other => panic!("testkit studio kind changed: {other:?}"),
    }
}

#[test]
fn created_kind_lands_and_a_later_event_changes_it() {
    let fix = ev(1, "user", event(Some(StudioKind::Fix)));
    let changed = ev(
        2,
        "producer",
        EventKind::StudioKindSet {
            studio_kind: StudioKind::Investigate,
            reason: "Binding: #12 the person chose investigate".into(),
        },
    );
    let state = replay(&[fix, changed]);
    assert_eq!(state.kind, Some(StudioKind::Investigate));
}

#[test]
fn a_ledger_without_a_kind_replays_with_none() {
    let absent = ev(1, "user", event(None));
    // What an old ledger holds: no `kind` field at all. The event
    // round-trips, so the field is optional on the wire.
    let new = NewEvent::new(absent.by.clone(), absent.kind.clone());
    let line = serde_json::to_string(&new).unwrap();
    assert!(!line.contains("\"kind\":\"fix\""), "{line}");
    let back: NewEvent = serde_json::from_str(&line).unwrap();
    let state = replay(&[back.stamp(1, 1000)]);
    assert_eq!(state.kind, None);
}

#[test]
fn a_kind_set_stamps_the_reduced_state() {
    let mut state = crate::state::StudioState::default();
    apply(&mut state, &ev(1, "user", event(None)));
    apply(
        &mut state,
        &ev(
            2,
            "user",
            EventKind::StudioKindSet {
                studio_kind: StudioKind::Review,
                reason: "audit this branch".into(),
            },
        ),
    );
    assert_eq!(state.kind, Some(StudioKind::Review));
}
