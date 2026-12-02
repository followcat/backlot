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
