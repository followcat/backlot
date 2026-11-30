//! Supervisor seat tests: optional cast serde, wanted/release lifecycle,
//! consult steps and the role whitelist.

use crate::event::{EventKind, SupervisorConfig};
use crate::roles;
use crate::state::replay;
use crate::testkit as tk;
use crate::wanted::{owed_consults, wanted_roles};

fn studio_with_supervisor() -> crate::state::StudioState {
    let mut kind = tk::studio_kind();
    let EventKind::StudioCreated { roles, .. } = &mut kind else {
        panic!("testkit studio kind changed")
    };
    roles.supervisor = Some(SupervisorConfig {
        actor: tk::actor("sup"),
        consult_cap: 2,
    });
    replay(&[tk::ev(1, "user", kind)])
}

fn consult(seq: u64, from: &str) -> crate::event::Event {
    tk::ev(
        seq,
        from,
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some(format!("messages/{seq}-q.md")),
            purpose: Some("consult".into()),
            source_seq: None,
            about: None,
        },
    )
}

fn answer(seq: u64, consult_seq: u64, to: &str) -> crate::event::Event {
    tk::ev(
        seq,
        "supervisor",
        EventKind::MessageQueued {
            to: to.into(),
            file: Some(format!("messages/{seq}-a.md")),
            purpose: Some("consult-answer".into()),
            source_seq: Some(consult_seq),
            about: None,
        },
    )
}

#[test]
fn role_configs_without_supervisor_round_trip_byte_for_byte() {
    let json = r#"{"producer":{"runner":"r","model":"m","permission_profile":"standard"},"director":{"runner":"r","model":"m","permission_profile":"standard"},"writer":{"runner":"r","model":"m","permission_profile":"standard"}}"#;
    let parsed: crate::event::RoleConfigs = serde_json::from_str(json).unwrap();
    assert_eq!(parsed.supervisor, None);
    assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
}

#[test]
fn consult_makes_supervisor_wanted_after_writer_before_actors() {
    let mut events = vec![tk::ev(1, "user", {
        let mut kind = tk::studio_kind();
        let EventKind::StudioCreated { roles, .. } = &mut kind else {
            panic!("testkit studio kind changed")
        };
        roles.supervisor = Some(SupervisorConfig {
            actor: tk::actor("sup"),
            consult_cap: 2,
        });
        kind
    })];
    events.push(tk::ev(2, "director", tk::task_created("t1", "feature", 1)));
    events.push(tk::ev(3, "director", tk::cast("t1", "actor-a", "a")));
    events.push(consult(4, "director"));
    let state = replay(&events);
    let wanted = wanted_roles(&state);
    let roles: Vec<&str> = wanted.iter().map(|w| w.role.as_str()).collect();
    let supervisor = roles.iter().position(|r| *r == "supervisor").unwrap();
    let actor = roles.iter().position(|r| *r == "actor-t1-c1").unwrap();
    assert!(supervisor < actor, "{roles:?}");
    assert_eq!(owed_consults(&state).len(), 1);
}

#[test]
fn consult_answer_releases_the_seat_and_clears_the_step() {
    let events = [consult(2, "producer"), answer(3, 2, "producer")];
    let mut all = vec![tk::ev(1, "user", {
        let mut kind = tk::studio_kind();
        let EventKind::StudioCreated { roles, .. } = &mut kind else {
            panic!("testkit studio kind changed")
        };
        roles.supervisor = Some(SupervisorConfig {
            actor: tk::actor("sup"),
            consult_cap: 2,
        });
        kind
    })];
    all.extend(events);
    let state = replay(&all);
    assert!(!wanted_roles(&state).iter().any(|w| w.role == "supervisor"));
    assert!(owed_consults(&state).is_empty());
    assert!(
        !crate::steps::next_steps(&state)
            .iter()
            .any(|s| s.owner == "supervisor")
    );
}

#[test]
fn unanswered_consult_owes_the_named_answer_step() {
    let mut all = vec![tk::ev(1, "user", {
        let mut kind = tk::studio_kind();
        let EventKind::StudioCreated { roles, .. } = &mut kind else {
            panic!("testkit studio kind changed")
        };
        roles.supervisor = Some(SupervisorConfig {
            actor: tk::actor("sup"),
            consult_cap: 2,
        });
        kind
    })];
    all.push(consult(2, "producer"));
    let state = replay(&all);
    let step = crate::steps::next_steps(&state)
        .into_iter()
        .find(|s| s.owner == "supervisor")
        .expect("supervisor owes the answer");
    assert_eq!(step.label, "answer to consult 2");
    assert!(step.command.contains("--answer 2"));
}

#[test]
fn supervisor_whitelist_refuses_production_steps() {
    let state = studio_with_supervisor();
    for kind in [
        tk::task_created("t1", "feature", 1),
        EventKind::PlanPublished {
            plan_kind: crate::event::PlanKind::Plan,
            file: "plan/p.md".into(),
            requirement_version: 1,
        },
    ] {
        let new = crate::event::NewEvent::new(crate::event::EventBy::role("supervisor"), kind);
        let err = crate::validate::validate(&state, &new)
            .unwrap_err()
            .to_string();
        assert!(err.contains("supervisor"), "{err}");
    }
    let write = crate::event::NewEvent::new(
        crate::event::EventBy::role("supervisor"),
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/x.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
        },
    );
    assert!(crate::validate::validate(&state, &write).is_err());
}

#[test]
fn fixed_role_helper_names_supervisor_last() {
    assert_eq!(
        roles::FIXED_ROLES,
        &["producer", "director", "writer", "supervisor"]
    );
    assert!(roles::is_fixed("supervisor"));
    assert!(!roles::is_fixed("actor-t1-c1"));
}
