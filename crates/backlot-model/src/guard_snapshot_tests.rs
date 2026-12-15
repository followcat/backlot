use std::collections::{BTreeMap, BTreeSet};

use crate::event::{
    ActorIdentity, Candidate, CheckDecl, DesignGate, EventKind, RoleConfigs, StudioMode,
};
use crate::guard_snapshot::{GUARD_SNAPSHOT_SCHEMA, GuardShellPermit, GuardSnapshot};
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
        readonly_roots: Vec::new(),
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

#[test]
fn snapshot_schema_1_backward_compat_without_new_fields() {
    let legacy = r#"{"schema":1,"seq":3,"studio":"acme"}"#;
    let snap: GuardSnapshot = serde_json::from_str(legacy).unwrap();
    snap.validate(Some("acme")).unwrap();
    assert!(snap.shell_permits.is_empty());
    assert!(snap.role_runners.is_empty());
    assert!(snap.declared_checks.is_empty());
    assert!(!snap.verify_auto_allow);
    assert!(snap.readonly_roots.is_empty());
    assert!(snap.shell_permits_for("director").is_empty());

    let mut bad_snap = snap.clone();
    bad_snap.readonly_roots = vec!["relative/path".into()];
    assert!(bad_snap.validate(Some("acme")).is_err());

    let mut state = seed_state();
    if let Some(cfg) = state.studio.as_mut() {
        cfg.verify_auto_allow = true;
        cfg.readonly_roots = vec!["/data/ref-a".into()];
    }
    let with_ro = GuardSnapshot::from_state("acme", &state).unwrap();
    with_ro.validate(Some("acme")).unwrap();
    assert!(with_ro.verify_auto_allow);
    assert_eq!(with_ro.readonly_roots, vec!["/data/ref-a"]);
    let mut changed = with_ro.clone();
    changed.readonly_roots.push("/data/ref-b".into());
    assert!(!with_ro.inputs_eq(&changed));
    changed.readonly_roots.pop();
    changed.verify_auto_allow = false;
    assert!(!with_ro.inputs_eq(&changed));
}

#[test]
fn snapshot_tracks_shell_permits_role_runners_and_declared_checks() {
    let mut state = seed_state();
    // Grant a studio-scoped shell permit, a candidate-scoped permit, and a director permit.
    for (seq, id, scope, role, rule) in [
        (8, "s1", PermitScope::Studio, None, "pytest"),
        (9, "s2", PermitScope::Role, Some("actor-a"), "cargo test"),
        (10, "s3", PermitScope::Role, Some("director"), "git merge"),
    ] {
        apply(
            &mut state,
            &ev(
                seq,
                "user",
                EventKind::PermitGranted {
                    id: id.into(),
                    scope,
                    role: role.map(String::from),
                    permit_kind: PermitKind::Shell,
                    rule: rule.into(),
                    outward: false,
                    from: seq - 1,
                    runner: "pi".into(),
                },
            ),
        );
    }
    apply(
        &mut state,
        &ev(
            11,
            "stage",
            EventKind::RoleStarted {
                role: "hollywood".into(),
                terminal: None,
                actor: Some(actor("readonly")),
                session_id: None,
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
    );
    let snap = GuardSnapshot::from_state("acme", &state).unwrap();
    snap.validate(Some("acme")).unwrap();
    for role in ["producer", "director", "writer", "actor-t1-c1"] {
        assert_eq!(
            snap.role_runners.get(role).map(String::as_str),
            Some("fake")
        );
    }
    assert!(!snap.role_runners.contains_key("hollywood"));
    assert!(snap.is_readonly("hollywood"));

    let actor_rules: Vec<String> = snap
        .shell_permits_for("actor-t1-c1")
        .into_iter()
        .map(|p| {
            assert_eq!(p.kind, PermitKind::Shell);
            p.rule
        })
        .collect();
    assert_eq!(actor_rules, vec!["pytest", "cargo test"]);
    let dir_rules: Vec<String> = snap
        .shell_permits_for("director")
        .into_iter()
        .map(|p| p.rule)
        .collect();
    assert_eq!(dir_rules, vec!["pytest", "git merge"]);
    assert!(snap.shell_permits_for("").is_empty());

    // Add single-line, multiline, CR-containing, and blank declared checks via a fresh studio event.
    let mut with_checks = snap.clone();
    with_checks.declared_checks.push("pytest -q".into());
    assert!(!snap.inputs_eq(&with_checks));

    if let Some(cfg) = state.studio.as_mut() {
        cfg.checks = vec![
            CheckDecl::new("unit", "  sh -c 'pytest -q'  ", 30),
            CheckDecl::new("multi", "echo one\necho two", 30),
            CheckDecl::new("cr", "echo one\recho two", 30),
            CheckDecl::new("blank", "   ", 30),
        ];
    }
    let checked = GuardSnapshot::from_state("acme", &state).unwrap();
    assert_eq!(checked.declared_checks, vec!["sh -c 'pytest -q'"]);
    assert!(!snap.inputs_eq(&checked));

    // Revoking a shell permit flips inputs_eq.
    apply(
        &mut state,
        &ev(
            12,
            "user",
            EventKind::PermitRevoked {
                id: "s2".into(),
                reason: "done".into(),
            },
        ),
    );
    let after_revoke = GuardSnapshot::from_state("acme", &state).unwrap();
    assert!(!checked.inputs_eq(&after_revoke));
    assert_eq!(
        after_revoke
            .shell_permits_for("actor-t1-c1")
            .into_iter()
            .map(|p| p.rule)
            .collect::<Vec<_>>(),
        vec!["pytest"]
    );
}

#[test]
fn snapshot_validate_rejects_invalid_shell_permits() {
    let state = seed_state();
    let base = GuardSnapshot::from_state("acme", &state).unwrap();
    let permit = |id: &str, scope, role: Option<&str>, rule: &str| GuardShellPermit {
        id: id.into(),
        scope,
        role: role.map(String::from),
        rule: rule.into(),
        outward: false,
        max_uses: None,
        retry_after_fix: false,
        evidence_run: false,
        uses_consumed: 0,
    };

    for bad in [
        permit(" ", PermitScope::Studio, None, "pytest"),
        permit("s1", PermitScope::Studio, None, ""),
        permit("s1", PermitScope::Role, None, "pytest"),
        permit("s1", PermitScope::Role, Some("  "), "pytest"),
    ] {
        let mut s = base.clone();
        s.shell_permits.push(bad.clone());
        assert!(s.validate(Some("acme")).is_err(), "must reject {bad:?}");
    }

    let mut studio_ok = base;
    studio_ok
        .shell_permits
        .push(permit("s1", PermitScope::Studio, None, "pytest"));
    studio_ok.validate(Some("acme")).unwrap();
}
