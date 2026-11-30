//! B4 slice 3: the machine base a machine studio records on its hub
//! ledger. `studio.worker` carries the absolute path once; a replay reads
//! it back and never calls the machine again. A hub studio has none, and
//! the stage alone records it.

use crate::event::EventKind;
use crate::state::{StudioState, replay};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

fn machine_state() -> StudioState {
    replay(&[ev(1, "user", studio_on_machine("host-b"))])
}

fn worker(path: &str) -> EventKind {
    EventKind::StudioWorker { path: path.into() }
}

#[test]
fn a_studio_worker_records_the_base_and_replays_it() {
    let state = machine_state();
    assert_eq!(
        validate(&state, &new_ev("stage", worker("/home/user/state"))),
        Ok(())
    );

    let mut events = vec![ev(1, "user", studio_on_machine("host-b"))];
    events.push(ev(
        2,
        "stage",
        worker("/home/user/state/backlot/remote/acme"),
    ));
    let replayed = replay(&events);
    assert_eq!(
        replayed.studio.as_ref().unwrap().worker_dir.as_deref(),
        Some("/home/user/state/backlot/remote/acme"),
        "a replay reads the base back without the machine"
    );
}

#[test]
fn a_newer_worker_wins_on_replay() {
    let events = vec![
        ev(1, "user", studio_on_machine("host-b")),
        ev(2, "stage", worker("/home/user/old")),
        ev(3, "stage", worker("/home/user/new")),
    ];
    let state = replay(&events);
    assert_eq!(
        state.studio.as_ref().unwrap().worker_dir.as_deref(),
        Some("/home/user/new")
    );
}

#[test]
fn a_hub_studio_starts_with_no_worker_base() {
    let state = base_state();
    assert_eq!(state.studio.as_ref().unwrap().worker_dir, None);
    assert_eq!(
        validate(&state, &new_ev("stage", worker("/home/user/state"))),
        Err(Refusal::WorkerOnHubStudio)
    );
}

#[test]
fn only_the_stage_records_a_worker_base() {
    let state = machine_state();
    for role in ["user", "producer", "director", "actor-t1-c1"] {
        assert!(
            validate(&state, &new_ev(role, worker("/home/user/state"))).is_err(),
            "{role} may not record the base"
        );
    }
    assert_eq!(
        validate(&state, &new_ev("stage", worker("/home/user/state"))),
        Ok(())
    );
}

#[test]
fn a_relative_worker_path_is_refused() {
    let state = machine_state();
    assert_eq!(
        validate(&state, &new_ev("stage", worker("home/user/state"))),
        Err(Refusal::WorkerPathNotAbsolute)
    );
}

#[test]
fn the_worker_event_round_trips_its_wire_name() {
    assert_eq!(worker("/home/user/state").name(), "studio.worker");
    let line = serde_json::to_string(&worker("/home/user/state")).unwrap();
    assert_eq!(
        line,
        r#"{"kind":"studio.worker","path":"/home/user/state"}"#
    );
}
