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
        review: Default::default(),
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
            tk::reviewed("t1", 1, Verdict::Accepted, Vec::new()),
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
            tk::reviewed("t1", 1, Verdict::Accepted, Vec::new()),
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
            tk::reviewed("t1", 1, Verdict::Accepted, Vec::new()),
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
            },
        ),
    ];
    let state = replay(&evs);
    assert_eq!(state.tasks["t1"].status, TaskStatus::PartiallyAccepted);
    assert!(state.tasks["t1"].pending_supervision.is_none());
}
