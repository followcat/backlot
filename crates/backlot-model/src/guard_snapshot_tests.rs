use std::collections::{BTreeMap, BTreeSet};

use crate::event::{ActorIdentity, Candidate, DesignGate, EventKind, RoleConfigs, StudioMode};
use crate::guard_snapshot::{GUARD_SNAPSHOT_SCHEMA, GuardSnapshot};
use crate::permit::{PermitKind, PermitScope};
use crate::push_policy::PushPolicy;
use crate::testkit::{ev, task_created};
use crate::{StudioState, apply};

fn actor(profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn seed_state() -> StudioState {
    let mut state = StudioState::default();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "Acme".into(),
        repo: "/hub/repo".into(),
        members: vec!["packages/core".into()],
        no_git: false,
        mode: StudioMode::Standard,
        roles: Box::new(RoleConfigs {
            producer: actor("standard"),
            director: actor("standard"),
            writer: actor("readonly"),
            supervisor: None,
        }),
        candidates: vec![Candidate {
            name: "actor-a".into(),
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
            tier: None,
            long_job: false,
        }],
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        limits: BTreeMap::new(),
        compaction: BTreeMap::new(),
        park_after_s: crate::park::default_park_after_s(),
        max_actors: 2,
        push: PushPolicy {
            protected_branches: vec!["main".into()],
            protect_default_branch: true,
            protect_tags: true,
            remotes: vec![crate::push_policy::RecordedRemote {
                repo: None,
                name: "origin".into(),
                url: "https://example.test/r.git".into(),
            }],
        },
        design_gate: DesignGate::Off,
        machine: Some("host-b".into()),
    };
    for e in [
        ev(1, "user", created),
        ev(
            2,
            "stage",
            EventKind::StudioWorker {
                path: "/m/.local/state/backlot/remote/acme/".into(),
            },
        ),
        ev(3, "director", task_created("t1", "feature", 1)),
        ev(
            4,
            "director",
            EventKind::TaskCast {
                task: "t1".into(),
                candidate: "actor-a".into(),
                actor: actor("standard"),
                reason: "fit".into(),
                tier_override: false,
                priority: None,
            },
        ),
        ev(5, "director", task_created("t2", "audit", 1)),
        ev(
            6,
            "director",
            EventKind::TaskCast {
                task: "t2".into(),
                candidate: "actor-a".into(),
                actor: actor("readonly"),
                reason: "audit".into(),
                tier_override: false,
                priority: None,
            },
        ),
        ev(
            7,
            "user",
            EventKind::PermitGranted {
                id: "p1".into(),
                scope: PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: PermitKind::Path,
                rule: "/m/extra".into(),
                outward: false,
                from: 6,
                runner: "cmd".into(),
            },
        ),
    ] {
        apply(&mut state, &e);
    }
    state
}

#[test]
fn snapshot_builds_machine_paths_permits_readonly_and_audit_without_secrets() {
    let state = seed_state();
    let snap = GuardSnapshot::from_state("acme", &state).unwrap();
    assert_eq!(snap.schema, GUARD_SNAPSHOT_SCHEMA);
    assert_eq!(snap.seq, 7);
    assert_eq!(snap.studio, "acme");
    assert_eq!(
        snap.repo_root.as_deref(),
        Some("/m/.local/state/backlot/remote/acme/repo")
    );
    assert_eq!(
        snap.work_area_for("director").as_deref(),
        Some("/m/.local/state/backlot/remote/acme/work/integration")
    );
    assert_eq!(
        snap.work_area_for("actor-t1-c1").as_deref(),
        Some("/m/.local/state/backlot/remote/acme/work/t1")
    );
    assert_eq!(
        snap.work_area_for("producer").as_deref(),
        Some("/m/.local/state/backlot/remote/acme/repo")
    );
    assert!(!snap.is_readonly("actor-t1-c1"));
    assert!(snap.is_readonly("actor-t2-c1"));
    assert!(snap.is_readonly("writer"));
    assert_eq!(snap.audit_tasks, BTreeSet::from(["t2".to_string()]));
    assert_eq!(
        snap.permit_roots_for("actor-t1-c1"),
        vec!["/m/extra".to_string()]
    );
    assert!(snap.permit_roots_for("director").is_empty());

    let raw = serde_json::to_string(&snap).unwrap();
    assert!(!raw.contains("token") && !raw.contains("secret"));
    let back: GuardSnapshot = serde_json::from_str(&raw).unwrap();
    assert_eq!(back, snap);
    back.validate(Some("acme")).unwrap();
    assert!(back.validate(Some("other")).is_err());
}

#[test]
fn snapshot_inputs_eq_ignores_seq_and_detects_policy_or_permit_or_role_changes() {
    let mut s1 = seed_state();
    let snap1 = GuardSnapshot::from_state("acme", &s1).unwrap();

    // Non-input event bumps seq only -> inputs_eq stays true.
    apply(
        &mut s1,
        &ev(
            8,
            "producer",
            EventKind::RoleProgress {
                role: "producer".into(),
                task: None,
                text: "working".into(),
                progress_kind: Default::default(),
            },
        ),
    );
    let snap2 = GuardSnapshot::from_state("acme", &s1).unwrap();
    assert_eq!(snap2.seq, 8);
    assert!(snap1.inputs_eq(&snap2));

    // Permit revoke changes inputs_eq -> false.
    apply(
        &mut s1,
        &ev(
            9,
            "user",
            EventKind::PermitRevoked {
                id: "p1".into(),
                reason: "done".into(),
            },
        ),
    );
    let snap3 = GuardSnapshot::from_state("acme", &s1).unwrap();
    assert!(!snap2.inputs_eq(&snap3));
    assert!(snap3.permit_roots_for("actor-t1-c1").is_empty());

    // Remote grants populate remote_permits, change inputs_eq, and resolve per role key.
    apply(
        &mut s1,
        &ev(
            10,
            "user",
            EventKind::PermitGranted {
                id: "p2".into(),
                scope: PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: PermitKind::Remote,
                rule: "host-a".into(),
                outward: true,
                from: 9,
                runner: "stage".into(),
            },
        ),
    );
    let snap4 = GuardSnapshot::from_state("acme", &s1).unwrap();
    assert!(!snap3.inputs_eq(&snap4));
    assert_eq!(
        snap4.remote_role_key("actor-t1-c1").as_deref(),
        Some("actor-a")
    );
    assert_eq!(snap4.remote_role_key("actor-t99-c1"), None);
    assert!(snap4.remote_hosts_for("actor-a").contains("host-a"));
    assert!(snap4.remote_hosts_for("director").is_empty());
}
