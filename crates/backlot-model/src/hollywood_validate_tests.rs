//! Hollywood's append rules (D17a, R26): every role rule gets an
//! accepted and a refused case — on the overseer's own ledger and
//! at the studio-side gate.

use crate::event::{EventKind, Priority, TaskStateChange, Verdict};
use crate::hollywood::*;
use crate::testkit::*;
use crate::validate::{Refusal, validate as studio_validate};

/// `card.proposed` is Hollywood's own.
#[test]
fn only_hollywood_proposes_cards() {
    let state = HollywoodState::default();
    assert!(validate(&state, &nhw("hollywood", hpropose("t1"))).is_ok());
    for role in ["user", "director", "stage", "actor-t1-c1"] {
        let e = validate(&state, &nhw(role, hpropose("t1"))).unwrap_err();
        assert_eq!(
            e,
            HRefusal::RoleBound {
                role: role.into(),
                who: "hollywood or the producer"
            },
            "{role}"
        );
    }
    // A studio's producer proposes its own studio's cardable actions;
    // global actions stay Hollywood's.
    assert!(validate(&state, &nhw("producer", hpropose("t1"))).is_ok());
    let setup = HollywoodKind::CardProposed {
        action: CardAction::Setup {
            runner: "fake".into(),
            model: "m".into(),
            effort: None,
            permission_profile: None,
        },
        why: "w".into(),
        base: CardBase::HollywoodIdentity { actor: None },
    };
    assert_eq!(
        validate(&state, &nhw("producer", setup)),
        Err(HRefusal::RoleBound {
            role: "producer".into(),
            who: "hollywood"
        })
    );
}

/// `card.applied` and `card.cancelled` are the user's alone, and
/// only on an open card.
#[test]
fn only_the_user_applies_or_cancels() {
    let mut state = HollywoodState::default();
    apply(&mut state, &hev(1, "hollywood", hpropose("t1")));
    for kind in [
        HollywoodKind::CardApplied { card: 1 },
        HollywoodKind::CardCancelled {
            card: 1,
            reason: String::new(),
        },
    ] {
        for role in ["hollywood", "producer", "stage"] {
            let e = validate(&state, &nhw(role, kind.clone())).unwrap_err();
            assert!(matches!(e, HRefusal::RoleBound { .. }), "{role}: {e:?}");
        }
        assert!(validate(&state, &nhw("user", kind)).is_ok());
    }
    // A card that does not exist, and one already closed.
    assert_eq!(
        validate(&state, &nhw("user", HollywoodKind::CardApplied { card: 9 })),
        Err(HRefusal::NoCard(9))
    );
    apply(
        &mut state,
        &hev(2, "user", HollywoodKind::CardApplied { card: 1 }),
    );
    let e = validate(&state, &nhw("user", HollywoodKind::CardApplied { card: 1 }));
    assert_eq!(
        e,
        Err(HRefusal::CardClosed {
            card: 1,
            state: "applied"
        })
    );
}

/// `card.done`/`card.failed` are the stage's, on an applied card.
#[test]
fn only_the_stage_closes_an_applied_card() {
    let mut state = HollywoodState::default();
    apply(&mut state, &hev(1, "hollywood", hpropose("t1")));
    // Not applied yet — open is not enough.
    let e = validate(
        &state,
        &nhw(
            "stage",
            HollywoodKind::CardDone {
                card: 1,
                note: String::new(),
            },
        ),
    );
    assert_eq!(
        e,
        Err(HRefusal::CardNotApplied {
            card: 1,
            state: "open"
        })
    );
    apply(
        &mut state,
        &hev(2, "user", HollywoodKind::CardApplied { card: 1 }),
    );
    assert!(
        validate(
            &state,
            &nhw(
                "stage",
                HollywoodKind::CardFailed {
                    card: 1,
                    reason: "merge refused".into()
                }
            )
        )
        .is_ok()
    );
    let e = validate(
        &state,
        &nhw(
            "user",
            HollywoodKind::CardDone {
                card: 1,
                note: String::new(),
            },
        ),
    );
    assert!(matches!(e, Err(HRefusal::RoleBound { .. })), "{e:?}");
    // A failure needs its reason.
    let e = validate(
        &state,
        &nhw(
            "stage",
            HollywoodKind::CardFailed {
                card: 1,
                reason: " ".into(),
            },
        ),
    );
    assert!(matches!(e, Err(HRefusal::BadCard(_))), "{e:?}");
}

/// `card.stale` is the user's on an open card (the apply-time
/// check) and the stage's on an applied one (the execution-time
/// check — a base may keep moving between the two).
#[test]
fn stale_marks_are_user_or_stage() {
    let mut state = HollywoodState::default();
    apply(&mut state, &hev(1, "hollywood", hpropose("t1")));
    assert!(
        validate(
            &state,
            &nhw(
                "user",
                HollywoodKind::CardStale {
                    card: 1,
                    reason: "t1 moved".into()
                }
            )
        )
        .is_ok(),
        "user on open"
    );
    // The stage on the still-open card, and anyone on a closed
    // card, are refused.
    let e = validate(
        &state,
        &nhw(
            "stage",
            HollywoodKind::CardStale {
                card: 1,
                reason: "t1 moved".into(),
            },
        ),
    );
    assert!(matches!(e, Err(HRefusal::CardClosed { .. })), "{e:?}");
    apply(
        &mut state,
        &hev(2, "user", HollywoodKind::CardApplied { card: 1 }),
    );
    assert!(
        validate(
            &state,
            &nhw(
                "stage",
                HollywoodKind::CardStale {
                    card: 1,
                    reason: "t1 moved".into()
                }
            )
        )
        .is_ok(),
        "stage on applied"
    );
    let e = validate(
        &state,
        &nhw(
            "user",
            HollywoodKind::CardStale {
                card: 1,
                reason: "t1 moved".into(),
            },
        ),
    );
    assert!(matches!(e, Err(HRefusal::CardClosed { .. })), "{e:?}");
    let e = validate(
        &state,
        &nhw(
            "hollywood",
            HollywoodKind::CardStale {
                card: 1,
                reason: "x".into(),
            },
        ),
    );
    assert!(matches!(e, Err(HRefusal::RoleBound { .. })), "{e:?}");
}

/// `hollywood.reported` is Hollywood's one-line headline.
#[test]
fn only_hollywood_reports() {
    let state = HollywoodState::default();
    let ok = HollywoodKind::Reported {
        headline: "two studios quiet, one review waiting".into(),
        body: None,
        ask: false,
    };
    assert!(validate(&state, &nhw("hollywood", ok.clone())).is_ok());
    for role in ["user", "producer", "stage"] {
        assert!(matches!(
            validate(&state, &nhw(role, ok.clone())),
            Err(HRefusal::RoleBound { .. })
        ));
    }
    for headline in ["", " ", "two\nlines"] {
        let bad = HollywoodKind::Reported {
            headline: headline.into(),
            body: None,
            ask: false,
        };
        assert!(matches!(
            validate(&state, &nhw("hollywood", bad)),
            Err(HRefusal::BadReport(_))
        ));
    }
}

/// `message.sent`: user → hollywood, hollywood → user, hollywood →
/// a studio's producer. Nothing else.
#[test]
fn message_directions_are_fixed() {
    let state = HollywoodState::default();
    let msg = |to: &str, studio: Option<&str>| HollywoodKind::MessageSent {
        to: to.into(),
        studio: studio.map(str::to_string),
        text: Some("hi".into()),
        file: None,
        source_seq: None,
        about: None,
        purpose: None,
        signal: None,
    };
    assert!(validate(&state, &nhw("user", msg("hollywood", None))).is_ok());
    assert!(validate(&state, &nhw("hollywood", msg("user", None))).is_ok());
    assert!(
        validate(
            &state,
            &nhw("hollywood", msg("producer", Some("acme-shop")))
        )
        .is_ok()
    );
    for (role, to, studio) in [
        ("producer", "hollywood", None),
        ("hollywood", "director", Some("acme-shop")),
        ("hollywood", "producer", None), // a producer message needs its studio
        ("user", "user", None),
        ("hollywood", "hollywood", None),
        ("stage", "hollywood", None),
        ("user", "hollywood", Some("acme-shop")), // user messages carry no studio
    ] {
        let e = validate(&state, &nhw(role, msg(to, studio)));
        assert!(
            matches!(e, Err(HRefusal::BadMessage(_))),
            "{role}→{to}: {e:?}"
        );
    }
}
// ── The studio-side gate (R26) ─────────────────────────────────

/// Hollywood talks *to* studios, never inside them: a purpose-free
/// `tell producer` message lands; every other kind refuses — a
/// `plan`-purpose message, a message to anyone else and a report
/// to anyone, the producer included.
#[test]
fn hollywood_only_tells_the_producer() {
    let state = running_state();
    assert_eq!(
        studio_validate(
            &state,
            &new_ev(
                "hollywood",
                EventKind::MessageQueued {
                    to: "producer".into(),
                    file: Some("messages/9-m.md".into()),
                    purpose: None,
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            )
        ),
        Ok(())
    );

    let why = "its 'tell <studio> producer' or a studio person";
    for kind in [
        // A `plan`-purpose message is the producer's, not Hollywood's.
        EventKind::MessageQueued {
            to: "producer".into(),
            file: None,
            purpose: Some("plan".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
        EventKind::MessageQueued {
            to: "director".into(),
            file: None,
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
        // Reports are the director's and producer's — never Hollywood's,
        // not even to the producer.
        EventKind::ReportSent {
            to: "producer".into(),
            node: "daily".into(),
            file: "reports/9-r.md".into(),
        },
        EventKind::ReportSent {
            to: "user".into(),
            node: "daily".into(),
            file: "reports/9.md".into(),
        },
        task_state("t1", TaskStateChange::Paused, "hold"),
        EventKind::TaskPriority {
            task: "t1".into(),
            priority: Priority::High,
        },
        EventKind::RoleReopen {
            role: "writer".into(),
        },
        reviewed("t1", 1, Verdict::Accepted, vec![]),
        EventKind::AttentionRaised {
            role: "producer".into(),
            reason: "x".into(),
            detail: String::new(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
        EventKind::StudioFinished {
            reason: "done".into(),
        },
    ] {
        assert_eq!(
            studio_validate(&state, &new_ev("hollywood", kind)),
            Err(Refusal::RoleBound {
                role: "hollywood".into(),
                who: why,
            })
        );
    }
}

#[test]
fn message_seen_validates_role_sender_and_status() {
    let mut state = HollywoodState::default();
    let user_msg = |text: &str| HollywoodKind::MessageSent {
        to: "hollywood".into(),
        studio: None,
        text: Some(text.into()),
        file: None,
        source_seq: None,
        about: None,
        purpose: None,
        signal: None,
    };
    apply(&mut state, &hev(1, "user", user_msg("queued")));
    apply(
        &mut state,
        &hev(
            2,
            "stage",
            HollywoodKind::MessageSent {
                to: "hollywood".into(),
                studio: None,
                text: None,
                file: Some("messages/2-prompt.md".into()),
                source_seq: Some(9),
                about: None,
                purpose: None,
                signal: None,
            },
        ),
    );
    apply(&mut state, &hev(3, "user", user_msg("delivered")));
    apply(
        &mut state,
        &hev(4, "stage", HollywoodKind::MessageDelivered { target: 3 }),
    );
    apply(&mut state, &hev(5, "user", user_msg("dropped")));
    apply(
        &mut state,
        &hev(
            6,
            "stage",
            HollywoodKind::MessageDropped {
                target: 5,
                reason: "stale".into(),
            },
        ),
    );
    apply(&mut state, &hev(7, "user", user_msg("already seen")));
    apply(
        &mut state,
        &hev(
            8,
            "hollywood",
            HollywoodKind::MessageSeen {
                target: 7,
                by_seq: 7,
            },
        ),
    );

    let seen = |target: u64| HollywoodKind::MessageSeen { target, by_seq: 9 };
    assert!(validate(&state, &nhw("hollywood", seen(1))).is_ok());
    assert!(validate(&state, &nhw("stage", seen(1))).is_ok());

    for role in ["user", "producer", "director"] {
        assert!(
            matches!(
                validate(&state, &nhw(role, seen(1))),
                Err(HRefusal::RoleBound { .. })
            ),
            "{role}"
        );
    }
    for (target, label) in [
        (999, "missing"),
        (2, "stage notice"),
        (3, "already delivered"),
        (5, "already dropped"),
        (7, "already seen"),
    ] {
        assert!(
            matches!(
                validate(&state, &nhw("hollywood", seen(target))),
                Err(HRefusal::BadMessage(_))
            ),
            "{label}"
        );
    }
    assert!(matches!(
        validate(
            &state,
            &nhw("stage", HollywoodKind::MessageDelivered { target: 7 })
        ),
        Err(HRefusal::BadMessage(_))
    ));
}
