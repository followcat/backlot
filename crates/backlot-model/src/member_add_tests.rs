//! `studio.member_added`: wire shape, reduction, append validation and the
//! person-only role gate.

use crate::event::{EventKind, NewEvent};
use crate::roles;
use crate::state::replay;
use crate::testkit::{ev, studio_kind};
use crate::validate;

fn workspace_created() -> EventKind {
    let mut created = studio_kind();
    if let EventKind::StudioCreated { members, .. } = &mut created {
        *members = vec!["/state/studios/acme/workspace/alpha".into()];
    }
    created
}

fn added(name: &str) -> EventKind {
    EventKind::StudioMemberAdded {
        name: name.into(),
        path: format!("/state/studios/acme/workspace/{name}"),
        source: Some(format!("/home/user/{name}")),
        git_ref: None,
        base_sha: "a".repeat(40),
        new_repo: false,
        push_remotes: Vec::new(),
        reason: "grow the workspace".into(),
        card: None,
    }
}

fn workspace_state() -> crate::state::StudioState {
    let mut created = workspace_created();
    if let EventKind::StudioCreated { members, repo, .. } = &mut created {
        *repo = "/state/studios/acme/workspace".into();
        *members = vec!["/state/studios/acme/workspace/alpha".into()];
    }
    replay(&[ev(1, "user", created)])
}

#[test]
fn wire_roundtrip_reduce_and_cast_preservation() {
    let new = NewEvent::new(crate::testkit::by("user"), added("beta"));
    let line = serde_json::to_string(&new).unwrap();
    assert!(line.contains("studio.member_added"), "{line}");
    let back: NewEvent = serde_json::from_str(&line).unwrap();
    assert!(matches!(back.kind, EventKind::StudioMemberAdded { .. }));

    let mut state = workspace_state();
    crate::state::apply(&mut state, &back.stamp(2, 1000));
    let cfg = state.studio.as_ref().unwrap();
    assert_eq!(cfg.members.len(), 2);
    assert!(cfg.members[1].ends_with("workspace/beta"));
    assert_eq!(state.member_additions.len(), 1);

    let mut cast = crate::cast::CastSettings::of(&state).unwrap();
    cast.rework_cap += 1;
    crate::state::apply(&mut state, &ev(3, "user", cast.event_kind(None)));
    let cfg = state.studio.as_ref().unwrap();
    assert_eq!(cfg.members.len(), 2);
}

#[test]
fn validation_and_roles_make_member_add_person_only_and_workspace_only() {
    let state = workspace_state();
    let good = NewEvent::new(crate::testkit::by("user"), added("beta"));
    assert!(validate::validate(&state, &good).is_ok());
    assert!(roles::check(&state, &good).is_ok());
    let producer = NewEvent::new(crate::testkit::by("producer"), added("beta"));
    assert!(roles::check(&state, &producer).is_err());

    let duplicate = NewEvent::new(crate::testkit::by("user"), added("alpha"));
    assert!(validate::validate(&state, &duplicate).is_err());

    let mut single = workspace_state();
    single.studio.as_mut().unwrap().members.clear();
    assert!(validate::validate(&single, &good).is_err());
}

fn conversion() -> EventKind {
    EventKind::StudioConverted {
        workspace: "/state/studios/acme/workspace".into(),
        name: "acme-shop".into(),
        path: "/state/studios/acme/workspace/acme-shop".into(),
        source: "/home/user/acme-shop".into(),
        base_sha: "b".repeat(40),
        reason: "continue with beta".into(),
        card: None,
    }
}

fn finished_single_state() -> crate::state::StudioState {
    let mut created = studio_kind();
    if let EventKind::StudioCreated { push, .. } = &mut created {
        push.remotes.push(crate::push_policy::RecordedRemote {
            repo: None,
            name: "origin".into(),
            url: "ssh://host-a/home/user/acme-shop".into(),
        });
    }
    let mut started = crate::testkit::role_started("director");
    if let EventKind::RoleStarted {
        session_id,
        prompt_hash,
        ..
    } = &mut started
    {
        *session_id = Some("session-1".into());
        *prompt_hash = Some("prompt-hash".into());
    }
    replay(&[
        ev(1, "user", created),
        ev(2, "stage", started),
        ev(
            3,
            "stage",
            EventKind::RoleClosed {
                role: "director".into(),
                reason: Some("finished".into()),
            },
        ),
        ev(
            4,
            "user",
            EventKind::StudioFinished {
                reason: "done".into(),
            },
        ),
    ])
}

#[test]
fn model_studio_converted_replay_validation_and_unknown_gate() {
    let state = finished_single_state();
    let converted = NewEvent::new(crate::testkit::by("user"), conversion());
    assert!(validate::validate(&state, &converted).is_ok());
    assert!(roles::check(&state, &converted).is_ok());
    let producer = NewEvent::new(crate::testkit::by("producer"), conversion());
    assert!(roles::check(&state, &producer).is_err());

    let line = serde_json::to_string(&converted).unwrap();
    assert!(line.contains("studio.converted"), "{line}");
    assert!(crate::event_unknown::KNOWN_EVENT_KINDS.contains(&"studio.converted"));
    let back: NewEvent = serde_json::from_str(&line).unwrap();
    assert!(matches!(back.kind, EventKind::StudioConverted { .. }));
    let stamped_line = serde_json::to_string(&back.clone().stamp(99, 99000)).unwrap();
    let future: crate::event::Event =
        serde_json::from_str(&stamped_line.replace("studio.converted", "studio.from_the_future"))
            .unwrap();
    assert!(matches!(future.kind, EventKind::Unknown { .. }));

    let mut converted_state = state.clone();
    let stamped = back.stamp(5, 5000);
    crate::state::apply(&mut converted_state, &stamped);
    let cfg = converted_state.studio.as_ref().unwrap();
    assert_eq!(cfg.repo, "/state/studios/acme/workspace");
    assert_eq!(
        cfg.members,
        vec!["/state/studios/acme/workspace/acme-shop".to_string()]
    );
    assert_eq!(
        cfg.push.remotes[0].repo.as_deref(),
        Some("/state/studios/acme/workspace/acme-shop")
    );
    let director = &converted_state.roles["director"];
    assert_eq!(director.session_id, None);
    assert_eq!(director.prompt_hash, None);
    let record = converted_state.converted_from.as_ref().unwrap();
    assert_eq!(record.seq, 5);
    assert_eq!(record.source, "/home/user/acme-shop");

    let member = NewEvent::new(crate::testkit::by("user"), added("beta"));
    assert!(validate::validate(&converted_state, &member).is_ok());
    let correction = NewEvent::new(
        crate::testkit::by("user"),
        EventKind::Correction {
            target: 1,
            reason: "wrong path".into(),
            set: std::collections::BTreeMap::from([(
                "repo".to_string(),
                "/home/user/elsewhere".to_string(),
            )]),
        },
    );
    assert!(validate::validate(&converted_state, &correction).is_err());
}
