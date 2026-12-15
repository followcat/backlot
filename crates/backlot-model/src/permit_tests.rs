use crate::event::{EventKind, PermitKind, PermitScope};
use crate::testkit::{base_state, cast, new_ev, state_with};
use crate::validate::validate;

fn grant(id: &str, scope: PermitScope, role: Option<&str>, rule: &str) -> EventKind {
    EventKind::PermitGranted {
        id: id.into(),
        scope,
        role: role.map(str::to_string),
        permit_kind: PermitKind::Shell,
        rule: rule.into(),
        outward: false,
        from: 7,
        runner: "cmd".into(),
    }
}

#[test]
fn granted_reduces_and_revoked_removes() {
    let state = state_with(
        &crate::testkit::base_events(),
        vec![
            (
                "user",
                grant("p1", PermitScope::Role, Some("actor-a"), "du -sh"),
            ),
            ("user", grant("p2", PermitScope::Studio, None, "git log")),
        ],
    );
    assert_eq!(state.permits.len(), 2);
    assert!(state.permits["p1"].reaches("actor-a"));
    assert!(!state.permits["p1"].reaches("actor-b"));
    assert!(state.permits["p2"].reaches("actor-b"));
    let state = state_with(
        &crate::testkit::base_events(),
        vec![
            (
                "user",
                grant("p1", PermitScope::Role, Some("actor-a"), "du -sh"),
            ),
            ("user", grant("p2", PermitScope::Studio, None, "git log")),
            (
                "user",
                EventKind::PermitRevoked {
                    id: "p1".into(),
                    reason: "no longer wanted".into(),
                },
            ),
        ],
    );
    assert!(!state.permits.contains_key("p1"));
    assert!(state.permits.contains_key("p2"));
}

#[test]
fn grants_validate_scope_and_caller() {
    let state = base_state();
    let mut ev = new_ev(
        "user",
        grant("p1", PermitScope::Studio, Some("actor-a"), "ls"),
    );
    assert!(validate(&state, &ev).is_err());
    ev = new_ev("director", grant("p1", PermitScope::Studio, None, "ls"));
    assert!(validate(&state, &ev).is_err());
    ev = new_ev("user", grant("p1", PermitScope::Studio, None, "ls"));
    assert!(validate(&state, &ev).is_ok());
}

#[test]
fn outward_never_takes_studio_scope() {
    let state = base_state();
    let ev = new_ev(
        "user",
        EventKind::PermitGranted {
            id: "p1".into(),
            scope: PermitScope::Studio,
            role: None,
            permit_kind: PermitKind::Shell,
            rule: "curl".into(),
            outward: true,
            from: 7,
            runner: "cmd".into(),
        },
    );
    assert!(validate(&state, &ev).is_err());
}

#[test]
fn actor_role_key_is_the_candidate() {
    let state = state_with(
        &crate::testkit::base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    assert_eq!(crate::permit::role_key(&state, "actor-t1-c1"), "actor-a");
    assert_eq!(crate::permit::role_key(&state, "director"), "director");
}

#[test]
fn path_grants_are_absolute_and_role_scoped() {
    let state = base_state();
    let path_grant =
        |scope: PermitScope, role: Option<&str>, rule: &str| EventKind::PermitGranted {
            id: "pp".into(),
            scope,
            role: role.map(str::to_string),
            permit_kind: PermitKind::Path,
            rule: rule.into(),
            outward: false,
            from: 0,
            runner: "manual".into(),
        };
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                path_grant(PermitScope::Role, Some("director"), "/home/user/checkout")
            )
        )
        .is_ok()
    );
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                path_grant(PermitScope::Studio, None, "/home/user/checkout")
            )
        )
        .is_err()
    );
    assert!(
        validate(
            &state,
            &new_ev("user", path_grant(PermitScope::Role, Some("director"), "/"))
        )
        .is_err()
    );
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                path_grant(PermitScope::Role, Some("director"), "relative/checkout")
            )
        )
        .is_err()
    );
}

#[test]
fn remote_grants_are_role_scoped_only_and_follow_candidate_key() {
    let remote_grant = |scope: PermitScope, role: Option<&str>, rule: &str, outward: bool| {
        EventKind::PermitGranted {
            id: "pr-1".into(),
            scope,
            role: role.map(str::to_string),
            permit_kind: PermitKind::Remote,
            rule: rule.into(),
            outward,
            from: 10,
            runner: "stage".into(),
        }
    };
    let state = state_with(
        &crate::testkit::base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    // Role-scoped outward remote grant validates and applies to candidate.
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                remote_grant(PermitScope::Role, Some("actor-a"), "host-a", true)
            )
        )
        .is_ok()
    );
    // Studio scope must be refused for kind: remote.
    let err = validate(
        &state,
        &new_ev(
            "user",
            remote_grant(PermitScope::Studio, None, "host-a", true),
        ),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("remote permit"),
        "expected remote permit scope refusal, got {err:?}"
    );
    // Non-outward or unnormalized host must be refused.
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                remote_grant(PermitScope::Role, Some("actor-a"), "host-a", false)
            )
        )
        .is_err()
    );
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                remote_grant(PermitScope::Role, Some("actor-a"), "HOST-A", true)
            )
        )
        .is_err()
    );
    // resolve_role_key fails closed when actor task is unknown/uncast.
    assert_eq!(
        crate::permit::resolve_role_key(&state, "actor-t1-c1").as_deref(),
        Some("actor-a")
    );
    assert_eq!(
        crate::permit::resolve_role_key(&state, "actor-t99-c1"),
        None
    );
    assert_eq!(crate::permit::resolve_role_key(&state, "unknown"), None);
    let granted = state_with(
        &crate::testkit::base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "user",
                remote_grant(PermitScope::Role, Some("actor-a"), "host-a", true),
            ),
        ],
    );
    assert!(crate::permit::remote_hosts_for(&granted, "actor-a").contains("host-a"));
    assert!(crate::permit::remote_hosts_for(&granted, "producer").is_empty());
}

#[test]
fn counted_permit_constraints_validate_track_uses_and_exhaust() {
    let state = state_with(
        &crate::testkit::base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "stage",
                EventKind::RoleStarted {
                    role: "actor-t1-c1".into(),
                    terminal: Some("term-1".into()),
                    actor: Some(crate::event::ActorIdentity {
                        runner: "pi".into(),
                        model: "m".into(),
                        effort: None,
                        permission_profile: "worktree".into(),
                        runner_version: None,
                    }),
                    session_id: None,
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            (
                "user",
                EventKind::PermitGranted {
                    id: "p10".into(),
                    scope: PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: PermitKind::Shell,
                    rule: "python3 smoke.py".into(),
                    outward: false,
                    from: 5,
                    runner: "pi".into(),
                },
            ),
        ],
    );
    // max_uses == 0 is refused; retry_after_fix without max_uses == 2 is refused.
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                EventKind::PermitConstraints {
                    id: "p10".into(),
                    max_uses: Some(0),
                    retry_after_fix: false,
                    evidence_run: false,
                    initial_uses: 0,
                }
            )
        )
        .is_err()
    );
    assert!(
        validate(
            &state,
            &new_ev(
                "user",
                EventKind::PermitConstraints {
                    id: "p10".into(),
                    max_uses: Some(3),
                    retry_after_fix: true,
                    evidence_run: false,
                    initial_uses: 0,
                }
            )
        )
        .is_err()
    );
    // Valid max_uses = 2 + retry_after_fix.
    let c_ev = EventKind::PermitConstraints {
        id: "p10".into(),
        max_uses: Some(2),
        retry_after_fix: true,
        evidence_run: true,
        initial_uses: 0,
    };
    validate(&state, &new_ev("user", c_ev.clone())).unwrap();
    let mut s = state.clone();
    crate::reduce::apply(&mut s, &new_ev("user", c_ev).stamp(20, 20_000));
    assert_eq!(s.permits["p10"].uses_remaining(), Some(2));
    assert!(!s.permits["p10"].is_exhausted());

    // Use 1 & Use 2 succeed; Use 3 is refused as exhausted and grants_for excludes p10.
    let use_ev = EventKind::PermitUsed {
        grants: vec!["p10".into()],
        role: "actor-t1-c1".into(),
    };
    validate(&s, &new_ev("stage", use_ev.clone())).unwrap();
    crate::reduce::apply(&mut s, &new_ev("stage", use_ev.clone()).stamp(21, 21_000));
    assert_eq!(s.permits["p10"].uses_consumed, 1);
    assert_eq!(s.permits["p10"].uses_remaining(), Some(1));
    assert_eq!(crate::permit::grants_for(&s, "actor-a").len(), 1);

    validate(&s, &new_ev("stage", use_ev.clone())).unwrap();
    crate::reduce::apply(&mut s, &new_ev("stage", use_ev.clone()).stamp(22, 22_000));
    assert_eq!(s.permits["p10"].uses_consumed, 2);
    assert!(s.permits["p10"].is_exhausted());
    assert!(crate::permit::grants_for(&s, "actor-a").is_empty());

    let err = validate(&s, &new_ev("stage", use_ev)).unwrap_err();
    assert!(
        err.to_string().contains("no uses remaining"),
        "expected exhausted refusal, got {err}"
    );
}
