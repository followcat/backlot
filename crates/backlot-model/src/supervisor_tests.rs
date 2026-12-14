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
        review: Default::default(),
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
            prompt: None,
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
            prompt: None,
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
            review: Default::default(),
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
            review: Default::default(),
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
            review: Default::default(),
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
            prompt: None,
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

#[test]
fn review_mode_defaults_to_all_and_preserves_old_ledger_round_trip() {
    use crate::supervise::ReviewMode;

    let json = r#"{"producer":{"runner":"r","model":"m","permission_profile":"standard"},"director":{"runner":"r","model":"m","permission_profile":"standard"},"writer":{"runner":"r","model":"m","permission_profile":"standard"},"supervisor":{"runner":"sup-r","model":"sup-m","permission_profile":"standard","consult_cap":2}}"#;
    let parsed: crate::event::RoleConfigs = serde_json::from_str(json).unwrap();
    assert_eq!(parsed.supervisor.as_ref().unwrap().review, ReviewMode::All);
    assert_eq!(serde_json::to_string(&parsed).unwrap(), json);

    for (mode, wire) in [
        (ReviewMode::High, "high"),
        (ReviewMode::Requested, "requested"),
        (ReviewMode::Off, "off"),
    ] {
        let mut cfg = parsed.clone();
        cfg.supervisor.as_mut().unwrap().review = mode;
        let out = serde_json::to_string(&cfg).unwrap();
        assert!(out.contains(&format!(r#""review":"{wire}""#)), "{out}");
        let again: crate::event::RoleConfigs = serde_json::from_str(&out).unwrap();
        assert_eq!(again.supervisor.unwrap().review, mode);
    }
}

#[test]
fn finding_evidence_accepts_concrete_shapes_and_rejects_empty() {
    use crate::event::{Cause, Finding, Severity};
    use crate::supervise::Evidence;

    let make = |ev: Option<Evidence>| Finding {
        id: "S1".into(),
        summary: "issue".into(),
        severity: Severity::High,
        cause: Cause::DeliveryDefect,
        evidence: ev,
    };

    assert!(!make(None).has_valid_evidence());
    assert!(!make(Some(Evidence::Text("   ".into()))).has_valid_evidence());
    assert!(make(Some(Evidence::Text("cargo test failed".into()))).has_valid_evidence());
    assert!(
        !make(Some(Evidence::Command {
            command: "".into(),
            output: "err".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        make(Some(Evidence::Command {
            command: "cargo test".into(),
            output: "FAILED".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        make(Some(Evidence::Check {
            check: "lint".into(),
            output: "warning unused".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        !make(Some(Evidence::Reproduction {
            reproduction: "".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        make(Some(Evidence::Reproduction {
            reproduction: "send empty body -> 500".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        !make(Some(Evidence::Acceptance {
            acceptance: "reject negative".into(),
            code: "".into(),
        }))
        .has_valid_evidence()
    );
    assert!(
        make(Some(Evidence::Acceptance {
            acceptance: "reject negative".into(),
            code: "src/lib.rs:12".into(),
        }))
        .has_valid_evidence()
    );
}

#[test]
fn should_supervise_honors_mode_priority_readonly_and_identity() {
    use crate::event::Priority;
    use crate::state::DeliveryRecord;
    use crate::supervise::{ReviewMode, should_supervise};

    let mut state = replay(&[
        tk::ev(1, "user", {
            let mut kind = tk::studio_kind();
            let EventKind::StudioCreated { roles, .. } = &mut kind else {
                panic!()
            };
            roles.supervisor = Some(SupervisorConfig {
                actor: tk::actor("sup"),
                consult_cap: 2,
                review: ReviewMode::All,
            });
            kind
        }),
        tk::ev(2, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(3, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(4, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ]);
    assert!(should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));

    // High mode skips normal priority, includes High.
    state
        .studio
        .as_mut()
        .unwrap()
        .roles
        .supervisor
        .as_mut()
        .unwrap()
        .review = ReviewMode::High;
    assert!(!should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));
    state.tasks.get_mut("t1").unwrap().priority = Priority::High;
    assert!(should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));

    // Requested mode skips unflagged, includes supervised = true.
    state
        .studio
        .as_mut()
        .unwrap()
        .roles
        .supervisor
        .as_mut()
        .unwrap()
        .review = ReviewMode::Requested;
    assert!(!should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));
    state.tasks.get_mut("t1").unwrap().supervised = true;
    assert!(should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));

    // Off mode skips even requested high-priority tasks.
    state
        .studio
        .as_mut()
        .unwrap()
        .roles
        .supervisor
        .as_mut()
        .unwrap()
        .review = ReviewMode::Off;
    assert!(!should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));

    // Readonly / audit / supervisor-delivered exclusions under ReviewMode::All.
    state
        .studio
        .as_mut()
        .unwrap()
        .roles
        .supervisor
        .as_mut()
        .unwrap()
        .review = ReviewMode::All;
    let mut ro = state.tasks["t1"].clone();
    ro.cast.as_mut().unwrap().actor.permission_profile = "readonly".into();
    assert!(!should_supervise(&state, &ro, &ro.deliveries[0]));

    let mut audit = state.tasks["t1"].clone();
    audit.task_kind = "audit".into();
    assert!(!should_supervise(&state, &audit, &audit.deliveries[0]));

    let sup_del: DeliveryRecord = DeliveryRecord {
        actor: tk::actor("sup"),
        ..state.tasks["t1"].deliveries[0].clone()
    };
    assert!(!should_supervise(&state, &state.tasks["t1"], &sup_del));

    // Studio without [supervisor] never supervises.
    state.studio.as_mut().unwrap().roles.supervisor = None;
    assert!(!should_supervise(
        &state,
        &state.tasks["t1"],
        &state.tasks["t1"].deliveries[0]
    ));
}

#[test]
fn supervised_accept_audit_verdict_and_dispute_lifecycle() {
    use crate::event::{Cause, EventBy, Finding, NewEvent, Severity, Verdict};
    use crate::state::TaskStatus;
    use crate::supervise::{AuditVerdict, DisputeDecision, Evidence};

    let mut evs = vec![
        tk::ev(1, "user", {
            let mut kind = tk::studio_kind();
            let EventKind::StudioCreated { roles, .. } = &mut kind else {
                panic!()
            };
            roles.supervisor = Some(SupervisorConfig {
                actor: tk::actor("sup"),
                consult_cap: 2,
                review: crate::supervise::ReviewMode::All,
            });
            kind
        }),
        tk::ev(2, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(3, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(4, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
        tk::ev(
            5,
            "director",
            tk::reviewed_supervised("t1", 1, Verdict::Accepted, Vec::new()),
        ),
    ];
    let state = replay(&evs);
    assert_eq!(state.tasks["t1"].status, TaskStatus::PendingSupervision);
    assert!(state.tasks["t1"].pending_supervision.is_some());
    // Original build actor yields its seat while pending supervision.
    assert!(!wanted_roles(&state).iter().any(|w| w.role == "actor-t1-c1"));

    // Stage creates t2 audit + starts supervision.
    let mut sup_actor = tk::actor("sup");
    sup_actor.permission_profile = "readonly".into();
    evs.push(tk::ev(
        6,
        "stage",
        EventKind::TaskCreated {
            task: "t2".into(),
            title: "Supervise t1 delivery 1".into(),
            task_kind: "audit".into(),
            requirement_version: 1,
            acceptance: "plan/6-t2-acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
    ));
    evs.push(tk::ev(
        7,
        "stage",
        EventKind::TaskCast {
            task: "t2".into(),
            candidate: "supervisor".into(),
            actor: sup_actor,
            reason: "supervisor audit of t1 delivery 1".into(),
            tier_override: false,
            priority: None,
        },
    ));
    evs.push(tk::ev(
        8,
        "stage",
        EventKind::SupervisionStarted {
            task: "t1".into(),
            delivery: 1,
            audit_task: "t2".into(),
            review_seq: 5,
        },
    ));
    let state = replay(&evs);
    assert_eq!(
        state.tasks["t2"]
            .audit_for
            .as_ref()
            .map(|a| (a.task.as_str(), a.delivery)),
        Some(("t1", 1))
    );
    assert!(wanted_roles(&state).iter().any(|w| w.role == "actor-t2-c1"));

    // `deliver` is refused on a supervision audit task; `verdict` is used instead.
    let err = crate::validate::validate(
        &state,
        &NewEvent::new(
            EventBy::role("actor-t2-c1"),
            tk::delivered("t2", 1, "sup", 1),
        ),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("verdict"), "{err}");

    // `changes-requested` without evidence is refused.
    let bad_verdict = NewEvent::new(
        EventBy::role("actor-t2-c1"),
        EventKind::SupervisionVerdict {
            task: "t2".into(),
            verdict: AuditVerdict::ChangesRequested,
            report: "reports/t2-verdict.md".into(),
            findings: vec![Finding {
                id: "S1".into(),
                summary: "broken".into(),
                severity: Severity::High,
                cause: Cause::DeliveryDefect,
                evidence: None,
            }],
            follow_ups: Vec::new(),
            usage: None,
        },
    );
    assert!(crate::validate::validate(&state, &bad_verdict).is_err());

    // Valid `changes-requested` transitions t1 back to Running with rework_rounds == 1.
    let good_verdict = EventKind::SupervisionVerdict {
        task: "t2".into(),
        verdict: AuditVerdict::ChangesRequested,
        report: "reports/t2-verdict.md".into(),
        findings: vec![Finding {
            id: "S1".into(),
            summary: "broken".into(),
            severity: Severity::High,
            cause: Cause::DeliveryDefect,
            evidence: Some(Evidence::Command {
                command: "cargo test".into(),
                output: "1 failed".into(),
            }),
        }],
        follow_ups: Vec::new(),
        usage: None,
    };
    assert!(
        crate::validate::validate(
            &state,
            &NewEvent::new(EventBy::role("actor-t2-c1"), good_verdict.clone())
        )
        .is_ok()
    );
    evs.push(tk::ev(9, "actor-t2-c1", good_verdict));
    let state = replay(&evs);
    assert_eq!(state.tasks["t1"].status, TaskStatus::Running);
    assert_eq!(state.tasks["t1"].rework_rounds, 1);
    assert_eq!(state.tasks["t2"].status, TaskStatus::Accepted);

    // Director disputes once: returns t1 to PendingSupervision; second dispute fails.
    let dispute = EventKind::TaskDisputed {
        task: "t1".into(),
        audit_task: "t2".into(),
        delivery: 1,
        reason: "tests pass cleanly".into(),
    };
    assert!(
        crate::validate::validate(
            &state,
            &NewEvent::new(EventBy::role("director"), dispute.clone())
        )
        .is_ok()
    );
    evs.push(tk::ev(10, "director", dispute.clone()));
    let state = replay(&evs);
    assert_eq!(state.tasks["t1"].status, TaskStatus::PendingSupervision);
    assert!(
        crate::validate::validate(&state, &NewEvent::new(EventBy::role("director"), dispute))
            .is_err()
    );

    // Non-user cannot decide dispute.
    let overrule = EventKind::DisputeDecided {
        task: "t1".into(),
        audit_task: "t2".into(),
        delivery: 1,
        decision: DisputeDecision::Overrule,
        reason: Some("confirmed false positive".into()),
    };
    assert!(
        crate::validate::validate(
            &state,
            &NewEvent::new(EventBy::role("director"), overrule.clone())
        )
        .is_err()
    );
    assert!(
        crate::validate::validate(
            &state,
            &NewEvent::new(EventBy::role("user"), overrule.clone())
        )
        .is_ok()
    );

    // Overrule completes with Accepted and reverts rework count increment.
    let mut overrule_evs = evs.clone();
    overrule_evs.push(tk::ev(11, "user", overrule));
    let overruled = replay(&overrule_evs);
    assert_eq!(overruled.tasks["t1"].status, TaskStatus::Accepted);
    assert_eq!(overruled.tasks["t1"].rework_rounds, 0);

    // Uphold returns t1 to Running with rework_rounds == 1 and triggers rework step.
    let mut uphold_evs = evs;
    uphold_evs.push(tk::ev(
        11,
        "user",
        EventKind::DisputeDecided {
            task: "t1".into(),
            audit_task: "t2".into(),
            delivery: 1,
            decision: DisputeDecision::Uphold,
            reason: Some("audit is right".into()),
        },
    ));
    let upheld = replay(&uphold_evs);
    assert_eq!(upheld.tasks["t1"].status, TaskStatus::Running);
    assert_eq!(upheld.tasks["t1"].rework_rounds, 1);
    assert!(
        crate::steps::next_steps(&upheld)
            .iter()
            .any(|s| s.owner == "actor-t1-c1" && s.key == 11 && s.label == "deliver t1")
    );
}

#[test]
fn dispute_card_validation_and_staleness_rules() {
    use crate::event::{Cause, Finding, Severity, Verdict};
    use crate::hollywood::{CardAction, CardBase, HollywoodKind, HollywoodState, stale};
    use crate::hollywood_validate::validate as hvalidate;
    use crate::state::TaskStatus;
    use crate::supervise::{AuditVerdict, DisputeDecision, Evidence};

    let mut studio = replay(&[
        tk::ev(1, "user", {
            let mut kind = tk::studio_kind();
            let EventKind::StudioCreated { roles, .. } = &mut kind else {
                panic!()
            };
            roles.supervisor = Some(SupervisorConfig {
                actor: tk::actor("sup"),
                consult_cap: 2,
                review: crate::supervise::ReviewMode::All,
            });
            kind
        }),
        tk::ev(2, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(3, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(4, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
        tk::ev(
            5,
            "director",
            tk::reviewed_supervised("t1", 1, Verdict::Accepted, Vec::new()),
        ),
        tk::ev(
            6,
            "stage",
            EventKind::TaskCreated {
                task: "t2".into(),
                title: "Supervise t1 delivery 1".into(),
                task_kind: "audit".into(),
                requirement_version: 1,
                acceptance: "plan/6-t2-acceptance.md".into(),
                dependencies: Vec::new(),
                follow_up_for: None,
            },
        ),
        tk::ev(
            7,
            "stage",
            EventKind::SupervisionStarted {
                task: "t1".into(),
                delivery: 1,
                audit_task: "t2".into(),
                review_seq: 5,
            },
        ),
        tk::ev(
            8,
            "actor-t2-c1",
            EventKind::SupervisionVerdict {
                task: "t2".into(),
                verdict: AuditVerdict::ChangesRequested,
                report: "reports/t2-verdict.md".into(),
                findings: vec![Finding {
                    id: "S1".into(),
                    summary: "missing edge check".into(),
                    severity: Severity::High,
                    cause: Cause::DeliveryDefect,
                    evidence: Some(Evidence::Text("reproduced locally".into())),
                }],
                follow_ups: Vec::new(),
                usage: None,
            },
        ),
        tk::ev(
            9,
            "director",
            EventKind::TaskDisputed {
                task: "t1".into(),
                audit_task: "t2".into(),
                delivery: 1,
                reason: "already handled upstream".into(),
            },
        ),
    ]);
    assert_eq!(studio.tasks["t1"].status, TaskStatus::PendingSupervision);

    let action = CardAction::Dispute {
        studio: "acme-shop".into(),
        task: "t1".into(),
        delivery: 1,
        audit_task: "t2".into(),
        range: "a..b".into(),
        reason: "already handled upstream".into(),
        findings: vec![Finding {
            id: "S1".into(),
            summary: "missing edge check".into(),
            severity: Severity::High,
            cause: Cause::DeliveryDefect,
            evidence: Some(Evidence::Text("reproduced locally".into())),
        }],
        source_seq: 9,
    };
    let base = CardBase::DisputePending {
        studio: "acme-shop".into(),
        task: "t1".into(),
        delivery: 1,
        audit_task: "t2".into(),
    };

    // Proposed by stage/hollywood validates cleanly against open Hollywood state.
    let hstate = HollywoodState::default();
    let prop = HollywoodKind::CardProposed {
        action: action.clone(),
        why: "dispute raised on t1 d1".into(),
        base: base.clone(),
    };
    assert!(hvalidate(&hstate, &tk::nhw("stage", prop.clone())).is_ok());

    // Live pending-supervision dispute is not stale.
    assert_eq!(stale(&action, &base, Some(&studio)), None);
    assert!(stale(&action, &base, None).is_some());

    // Once user decides Uphold, status leaves PendingSupervision -> stale.
    crate::state::apply(
        &mut studio,
        &tk::ev(
            10,
            "user",
            EventKind::DisputeDecided {
                task: "t1".into(),
                audit_task: "t2".into(),
                delivery: 1,
                decision: DisputeDecision::Uphold,
                reason: None,
            },
        ),
    );
    assert!(stale(&action, &base, Some(&studio)).is_some());
}

#[test]
fn at_cap_partially_accepted_override_does_not_retrigger_supervision() {
    use crate::event::{Cause, Finding, Severity, Verdict};
    use crate::state::TaskStatus;
    use crate::supervise::{AuditVerdict, Evidence};

    let evs = vec![
        tk::ev(1, "user", {
            let mut kind = tk::studio_kind();
            let EventKind::StudioCreated {
                rework_cap, roles, ..
            } = &mut kind
            else {
                panic!()
            };
            *rework_cap = 1;
            roles.supervisor = Some(SupervisorConfig {
                actor: tk::actor("sup"),
                consult_cap: 2,
                review: crate::supervise::ReviewMode::All,
            });
            kind
        }),
        tk::ev(2, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(3, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(4, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
        tk::ev(
            5,
            "director",
            tk::reviewed_supervised("t1", 1, Verdict::Accepted, Vec::new()),
        ),
        tk::ev(
            6,
            "stage",
            EventKind::TaskCreated {
                task: "t2".into(),
                title: "Supervise t1 delivery 1".into(),
                task_kind: "audit".into(),
                requirement_version: 1,
                acceptance: "plan/6-t2-acceptance.md".into(),
                dependencies: Vec::new(),
                follow_up_for: None,
            },
        ),
        tk::ev(
            7,
            "stage",
            EventKind::SupervisionStarted {
                task: "t1".into(),
                delivery: 1,
                audit_task: "t2".into(),
                review_seq: 5,
            },
        ),
        tk::ev(
            8,
            "actor-t2-c1",
            EventKind::SupervisionVerdict {
                task: "t2".into(),
                verdict: AuditVerdict::ChangesRequested,
                report: "reports/t2-verdict.md".into(),
                findings: vec![Finding {
                    id: "S1".into(),
                    summary: "missing check".into(),
                    severity: Severity::High,
                    cause: Cause::DeliveryDefect,
                    evidence: Some(Evidence::Text("cargo test failed".into())),
                }],
                follow_ups: Vec::new(),
                usage: None,
            },
        ),
        tk::ev(
            9,
            "producer",
            EventKind::TaskReviewed {
                task: "t1".into(),
                delivery: 1,
                reviewer: "producer".into(),
                verdict: Verdict::PartiallyAccepted,
                conclusion: "accept at cap".into(),
                findings: Vec::new(),
                upstream_changes: Vec::new(),
                follow_ups: Vec::new(),
                supervised: false,
            },
        ),
    ];
    let state = replay(&evs);
    assert_eq!(state.tasks["t1"].status, TaskStatus::PartiallyAccepted);
    assert!(state.tasks["t1"].pending_supervision.is_none());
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
            prompt: None,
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
    assert_eq!(consult_target(owed_consults(&state)[0]), "actor-t1-c1");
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
            prompt: None,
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
            prompt: None,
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
            prompt: None,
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
            prompt: None,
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
            prompt: None,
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

#[test]
fn legacy_task_reviewed_without_supervised_replays_accepted_ready_and_clean() {
    use crate::TaskStatus;
    use crate::summary::summary_with_bodies;
    use crate::supervise::ReviewMode;

    // Raw JSONL lines predating Phase 2: `[supervisor]` without `review`, and
    // `task.reviewed` (`accepted`) without `supervised`.
    let raw_studio = r#"{"seq":1,"ts_ms":1,"by":{"role":"user"},"kind":"studio.created","title":"Shop","repo":"/home/user/acme-shop","mode":"standard","candidates":[{"name":"a","runner":"fake","model":"m","effort":"high","permission_profile":"worktree"}],"roles":{"producer":{"runner":"fake","model":"m","effort":"high","permission_profile":"standard"},"director":{"runner":"fake","model":"m","effort":"high","permission_profile":"standard"},"writer":{"runner":"fake","model":"m","effort":"high","permission_profile":"standard"},"supervisor":{"runner":"fake","model":"s","effort":"high","permission_profile":"standard","consult_cap":2}}}"#;
    let raw_review = r#"{"seq":6,"ts_ms":6,"by":{"role":"director"},"kind":"task.reviewed","task":"t1","delivery":1,"reviewer":"director","verdict":"accepted","conclusion":"legacy accept"}"#;

    let studio_ev: crate::event::Event = serde_json::from_str(raw_studio).unwrap();
    let rev_ev: crate::event::Event = serde_json::from_str(raw_review).unwrap();
    assert!(
        matches!(
            rev_ev.kind,
            EventKind::TaskReviewed {
                supervised: false,
                ..
            }
        ),
        "missing `supervised` must deserialize as false: {:?}",
        rev_ev.kind
    );
    assert!(
        !serde_json::to_string(&rev_ev)
            .unwrap()
            .contains("supervised"),
        "false `supervised` must omit wire field"
    );

    let events = vec![
        studio_ev,
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "v1".into(),
            },
        ),
        tk::ev(3, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(4, "director", tk::cast("t1", "a", "a")),
        tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
        rev_ev,
    ];
    let state = replay(&events);
    assert_eq!(
        state
            .studio
            .as_ref()
            .unwrap()
            .roles
            .supervisor
            .as_ref()
            .unwrap()
            .review,
        ReviewMode::All
    );
    let t1 = &state.tasks["t1"];
    assert_eq!(t1.status, TaskStatus::Accepted);
    assert!(t1.pending_supervision.is_none());
    assert!(!t1.reviews[0].supervised);

    let sum = summary_with_bodies(
        &[("acme-shop".into(), state)],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        10,
    );
    assert!(
        sum.studios[0].ready_to_finish,
        "legacy accepted task must remain ready_to_finish: {:?}",
        sum.studios[0]
    );
}

#[test]
fn validate_refuses_mismatched_task_reviewed_supervised_flag() {
    use crate::event::Verdict;
    use crate::supervise::ReviewMode;

    // 1) `[supervisor]` review = all: accepting review must record supervised=true.
    let base_all = replay(&[
        studio_created_with_supervisor(),
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "v1".into(),
            },
        ),
        tk::ev(3, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(4, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ]);

    let forged_false = crate::event::NewEvent::new(
        crate::event::EventBy::role("director"),
        EventKind::TaskReviewed {
            task: "t1".into(),
            delivery: 1,
            reviewer: "director".into(),
            verdict: Verdict::Accepted,
            conclusion: "skip sup".into(),
            findings: Vec::new(),
            upstream_changes: Vec::new(),
            follow_ups: Vec::new(),
            supervised: false,
        },
    );
    let err_false = crate::validate::validate(&base_all, &forged_false)
        .unwrap_err()
        .to_string();
    assert!(err_false.contains("supervised=true"), "{err_false}");

    let legitimate_true = crate::event::NewEvent::new(
        crate::event::EventBy::role("director"),
        EventKind::TaskReviewed {
            task: "t1".into(),
            delivery: 1,
            reviewer: "director".into(),
            verdict: Verdict::Accepted,
            conclusion: "supervised ok".into(),
            findings: Vec::new(),
            upstream_changes: Vec::new(),
            follow_ups: Vec::new(),
            supervised: true,
        },
    );
    assert!(crate::validate::validate(&base_all, &legitimate_true).is_ok());

    // Non-accepting verdict must never invent supervised=true.
    let forged_cr_true = crate::event::NewEvent::new(
        crate::event::EventBy::role("director"),
        EventKind::TaskReviewed {
            task: "t1".into(),
            delivery: 1,
            reviewer: "director".into(),
            verdict: Verdict::ChangesRequested,
            conclusion: "fix".into(),
            findings: Vec::new(),
            upstream_changes: Vec::new(),
            follow_ups: Vec::new(),
            supervised: true,
        },
    );
    assert!(
        crate::validate::validate(&base_all, &forged_cr_true)
            .unwrap_err()
            .to_string()
            .contains("supervised=false")
    );

    // 2) `[supervisor]` review = off: accepting review must record supervised=false.
    let mut off_studio = studio_created_with_supervisor();
    if let EventKind::StudioCreated { roles, .. } = &mut off_studio.kind {
        roles.supervisor.as_mut().unwrap().review = ReviewMode::Off;
    }
    let base_off = replay(&[
        off_studio,
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "v1".into(),
            },
        ),
        tk::ev(3, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(4, "director", tk::cast("t1", "actor-a", "a")),
        tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
    ]);

    let forged_true = crate::event::NewEvent::new(
        crate::event::EventBy::role("director"),
        EventKind::TaskReviewed {
            task: "t1".into(),
            delivery: 1,
            reviewer: "director".into(),
            verdict: Verdict::Accepted,
            conclusion: "invent sup".into(),
            findings: Vec::new(),
            upstream_changes: Vec::new(),
            follow_ups: Vec::new(),
            supervised: true,
        },
    );
    let err_true = crate::validate::validate(&base_off, &forged_true)
        .unwrap_err()
        .to_string();
    assert!(err_true.contains("supervised=false"), "{err_true}");
}

/// H-23 regression: abandoning or taking over a build task clears
/// `pending_supervision`, `validate` refuses a stale `SupervisionVerdict`
/// against a terminal build task, and replaying a historical stale verdict
/// never resurrects the terminal build task.
#[test]
fn stale_supervision_verdict_cannot_resurrect_abandoned_or_taken_over_task() {
    use crate::event::{TaskStateChange, Verdict};
    use crate::state::TaskStatus;
    use crate::supervise::AuditVerdict;
    use crate::{EventBy, NewEvent};

    for terminal in [TaskStateChange::Abandoned, TaskStateChange::TakenOver] {
        let mut sup = tk::actor("sup");
        sup.permission_profile = "readonly".into();
        let mut evs = vec![
            studio_created_with_supervisor(),
            tk::ev(
                2,
                "producer",
                EventKind::ReqVersion {
                    version: 1,
                    file: "req/v1.md".into(),
                    summary: "v1".into(),
                },
            ),
            tk::ev(3, "director", tk::task_created("t1", "feature", 1)),
            tk::ev(4, "director", tk::cast("t1", "actor-a", "a")),
            tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)),
            tk::ev(
                6,
                "director",
                EventKind::TaskReviewed {
                    task: "t1".into(),
                    delivery: 1,
                    reviewer: "director".into(),
                    verdict: Verdict::Accepted,
                    conclusion: "looks good".into(),
                    findings: Vec::new(),
                    upstream_changes: Vec::new(),
                    follow_ups: Vec::new(),
                    supervised: true,
                },
            ),
            tk::ev(7, "stage", tk::task_created("t2", "audit", 1)),
            tk::ev(
                8,
                "stage",
                EventKind::TaskCast {
                    task: "t2".into(),
                    candidate: "supervisor".into(),
                    actor: sup,
                    reason: "audit t1".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            tk::ev(
                9,
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 6,
                    audit_task: "t2".into(),
                },
            ),
            tk::ev(
                10,
                "user",
                EventKind::TaskState {
                    task: "t1".into(),
                    state: terminal,
                    reason: "dropped".into(),
                },
            ),
        ];
        let state = replay(&evs);
        let expected_status = match terminal {
            TaskStateChange::Abandoned => TaskStatus::Abandoned,
            TaskStateChange::TakenOver => TaskStatus::TakenOver,
            _ => unreachable!(),
        };
        assert_eq!(state.tasks["t1"].status, expected_status);
        assert!(
            state.tasks["t1"].pending_supervision.is_none(),
            "terminal state must clear pending_supervision"
        );

        let stale_verdict = EventKind::SupervisionVerdict {
            task: "t2".into(),
            verdict: AuditVerdict::Pass,
            report: "reports/11-t2-verdict.md".into(),
            findings: Vec::new(),
            follow_ups: Vec::new(),
            usage: None,
        };
        let err = crate::validate::validate(
            &state,
            &NewEvent::new(EventBy::role("actor-t2-c1"), stale_verdict.clone()),
        )
        .expect_err("stale verdict against terminal build task must be refused");
        assert!(
            err.to_string().contains("not pending supervision"),
            "{err}"
        );

        // Even if a historical ledger already contains the stale verdict,
        // `reduce_task` must never resurrect `t1` from its terminal status.
        evs.push(tk::ev(11, "actor-t2-c1", stale_verdict));
        let replayed = replay(&evs);
        assert_eq!(replayed.tasks["t1"].status, expected_status);
    }
}
