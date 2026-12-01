//! Supervisor seat tests: optional cast serde, wanted/release lifecycle,
//! consult steps and the role whitelist.

use crate::event::{EventKind, SupervisorConfig};
use crate::roles;
use crate::state::replay;
use crate::testkit as tk;
use crate::wanted::{owed_consults, wanted_roles};

fn studio_created_with_supervisor() -> crate::event::Event {
    let mut kind = tk::studio_kind();
    let EventKind::StudioCreated { roles, .. } = &mut kind else {
        panic!("testkit studio kind changed")
    };
    roles.supervisor = Some(SupervisorConfig {
        actor: tk::actor("sup"),
        consult_cap: 2,
    });
    tk::ev(1, "user", kind)
}

fn studio_with_supervisor() -> crate::state::StudioState {
    replay(&[studio_created_with_supervisor()])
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
            for_role: None,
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
            for_role: None,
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
            for_role: None,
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

fn stage_consult(seq: u64, for_role: &str, source_seq: u64) -> crate::event::Event {
    tk::ev(
        seq,
        "stage",
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some(format!("messages/{source_seq}-consult.md")),
            purpose: Some("consult".into()),
            source_seq: Some(source_seq),
            about: None,
            for_role: Some(for_role.into()),
        },
    )
}

#[test]
fn stage_consult_for_field_serde_steps_and_bounds_helpers() {
    use crate::wanted::{
        STAGE_CONSULT_CAP, consult_target, stage_consult_open_for, stage_consults_for_task,
    };

    assert_eq!(STAGE_CONSULT_CAP, 3);

    // Pre-existing ledgers without `"for"` replay with `for_role: None`
    // and serialize without emitting `"for"`.
    let legacy = r#"{"seq":2,"ts_ms":5,"by":{"role":"producer"},"kind":"message.queued","to":"supervisor","file":"messages/2-q.md","purpose":"consult"}"#;
    let parsed: crate::event::Event = serde_json::from_str(legacy).unwrap();
    let EventKind::MessageQueued { for_role, .. } = &parsed.kind else {
        panic!("expected MessageQueued");
    };
    assert_eq!(*for_role, None);
    let back = serde_json::to_string(&parsed).unwrap();
    assert!(!back.contains("\"for\""), "{back}");

    // Stage consult carries `"for"` and targets that role in next_steps.
    let c = stage_consult(4, "actor-t1-c1", 3);
    let json = serde_json::to_string(&c).unwrap();
    assert!(json.contains("\"for\":\"actor-t1-c1\""), "{json}");

    let mut events = vec![studio_created_with_supervisor()];
    events.push(tk::ev(2, "director", tk::task_created("t1", "feature", 1)));
    events.push(tk::ev(3, "director", tk::cast("t1", "actor-a", "a")));
    events.push(c);
    let state = replay(&events);
    assert_eq!(consult_target(&owed_consults(&state)[0]), "actor-t1-c1");
    assert!(stage_consult_open_for(&state, Some("t1"), "actor-t1-c1"));
    assert!(stage_consult_open_for(&state, Some("t1"), "actor-t1-c2"));
    assert!(!stage_consult_open_for(&state, Some("t2"), "actor-t2-c1"));
    assert_eq!(stage_consults_for_task(&state, "t1"), 1);

    let step = crate::steps::next_steps(&state)
        .into_iter()
        .find(|s| s.owner == "supervisor")
        .expect("supervisor answer step");
    assert!(
        step.command
            .contains("backlot tell actor-t1-c1 --answer 4 --file"),
        "{}",
        step.command
    );

    // Actor consults do not count toward stage_consults_for_task, nor block
    // stage_consult_open_for once stage's own consult is answered.
    events.push(answer(5, 4, "actor-t1-c1"));
    events.push(consult(6, "actor-t1-c1"));
    let answered = replay(&events);
    assert!(!stage_consult_open_for(
        &answered,
        Some("t1"),
        "actor-t1-c1"
    ));
    assert_eq!(stage_consults_for_task(&answered, "t1"), 1);
}

#[test]
fn stage_consult_validation_restricts_for_field_to_stage_consults() {
    let state = studio_with_supervisor();

    let non_stage_for = crate::event::NewEvent::new(
        crate::event::EventBy::role("director"),
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/x.md".into()),
            purpose: Some("consult".into()),
            source_seq: None,
            about: None,
            for_role: Some("actor-t1-c1".into()),
        },
    );
    assert!(crate::validate::validate(&state, &non_stage_for).is_err());

    let stage_without_for = crate::event::NewEvent::new(
        crate::event::EventBy::role("stage"),
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/x.md".into()),
            purpose: Some("consult".into()),
            source_seq: Some(1),
            about: None,
            for_role: None,
        },
    );
    assert!(crate::validate::validate(&state, &stage_without_for).is_err());

    let for_on_plain_tell = crate::event::NewEvent::new(
        crate::event::EventBy::role("stage"),
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/x.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: Some("director".into()),
        },
    );
    assert!(crate::validate::validate(&state, &for_on_plain_tell).is_err());

    let valid_stage = crate::event::NewEvent::new(
        crate::event::EventBy::role("stage"),
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/2-consult.md".into()),
            purpose: Some("consult".into()),
            source_seq: Some(2),
            about: None,
            for_role: Some("director".into()),
        },
    );
    assert!(crate::validate::validate(&state, &valid_stage).is_ok());
}

#[test]
fn stage_closure_answer_closes_consult_without_waking_closed_role() {
    let mut events = vec![studio_created_with_supervisor()];
    events.push(stage_consult(2, "writer", 1));
    events.push(tk::ev(
        3,
        "stage",
        EventKind::MessageQueued {
            to: "writer".into(),
            file: Some("messages/3-consult-closed.md".into()),
            purpose: Some("consult-answer".into()),
            source_seq: Some(2),
            about: None,
            for_role: None,
        },
    ));
    let state = replay(&events);
    assert!(owed_consults(&state).is_empty());
    let wanted: Vec<_> = wanted_roles(&state).into_iter().map(|w| w.role).collect();
    assert!(!wanted.contains(&"supervisor".to_string()), "{wanted:?}");
    assert!(!wanted.contains(&"writer".to_string()), "{wanted:?}");

    // Contrast: a supervisor-sent consult-answer DOES hold/wake the target role.
    let mut sup_events = vec![studio_created_with_supervisor()];
    sup_events.push(stage_consult(2, "writer", 1));
    sup_events.push(answer(3, 2, "writer"));
    let sup_state = replay(&sup_events);
    let sup_wanted: Vec<_> = wanted_roles(&sup_state)
        .into_iter()
        .map(|w| w.role)
        .collect();
    assert!(sup_wanted.contains(&"writer".to_string()), "{sup_wanted:?}");
}
