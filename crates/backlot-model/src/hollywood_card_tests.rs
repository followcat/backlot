//! The card gate: a card's one life (open, exactly one close), the
//! headline cap, action/base coherence and the pure `stale` check
//! `card apply` runs against the studio's current state.

use crate::event::Priority;
use crate::hollywood::*;
use crate::state::TaskStatus;
use crate::testkit::*;

/// The card's life: open on propose, exactly one close after.
#[test]
fn a_card_opens_then_closes_once() {
    let mut state = HollywoodState::default();
    apply(&mut state, &hev(1, "hollywood", hpropose("t1")));
    assert_eq!(state.open_cards().count(), 1);
    apply(
        &mut state,
        &hev(2, "user", HollywoodKind::CardApplied { card: 1 }),
    );
    assert_eq!(state.cards[&1].state, CardState::Applied);
    assert_eq!(state.open_cards().count(), 0);
    apply(
        &mut state,
        &hev(
            3,
            "stage",
            HollywoodKind::CardDone {
                card: 1,
                note: "paused t1".into(),
            },
        ),
    );
    assert_eq!(state.cards[&1].state, CardState::Done);
    assert_eq!(state.cards[&1].detail, "paused t1");
}

/// Headlines keep the newest ten; the oldest fall off.
#[test]
fn headlines_are_capped() {
    let mut state = HollywoodState::default();
    for i in 1..=12 {
        apply(
            &mut state,
            &hev(
                i,
                "hollywood",
                HollywoodKind::Reported {
                    headline: format!("headline {i}"),
                    body: None,
                    ask: false,
                },
            ),
        );
    }
    assert_eq!(state.reports.len(), HEADLINE_CAP);
    assert_eq!(state.reports[0].headline, "headline 3");
    assert_eq!(state.last_headline(), Some("headline 12"));
}

/// A card needs its why and a base that matches the action —
/// including the status the studio's own transition rules allow.
#[test]
fn a_card_needs_a_coherent_base() {
    let state = HollywoodState::default();
    let no_why = HollywoodKind::CardProposed {
        action: hpause("t1"),
        why: " ".into(),
        base: hpause_base(),
    };
    assert!(matches!(
        validate(&state, &nhw("hollywood", no_why)),
        Err(HRefusal::BadCard(_))
    ));
    for (action, base) in [
        // Wrong base kind for the action.
        (hpause("t1"), CardBase::StudioAbsent),
        (
            CardAction::Close {
                studio: "acme-shop".into(),
                person: "actor-a".into(),
            },
            CardBase::TaskStatus {
                was: TaskStatus::Running,
            },
        ),
        // A pause base must be running; a resume base paused or blocked.
        (
            hpause("t1"),
            CardBase::TaskStatus {
                was: TaskStatus::Delivered,
            },
        ),
        (
            CardAction::Resume {
                studio: "acme-shop".into(),
                task: "t1".into(),
            },
            CardBase::TaskStatus {
                was: TaskStatus::Running,
            },
        ),
        (
            CardAction::Abandon {
                studio: "acme-shop".into(),
                task: "t1".into(),
            },
            CardBase::TaskStatus {
                was: TaskStatus::Accepted,
            },
        ),
    ] {
        let bad = HollywoodKind::CardProposed {
            action,
            why: "w".into(),
            base,
        };
        assert!(matches!(
            validate(&state, &nhw("hollywood", bad)),
            Err(HRefusal::BadCard(_))
        ));
    }
}

// ── Staleness ──────────────────────────────────────────────────

/// `stale` answers `Some(reason)` exactly when the base no longer
/// holds — the pure check `card apply` runs.
#[test]
fn stale_checks_the_base_against_the_studio() {
    let running = running_state(); // t1 running (priority normal), t2 created
    let act = hpause("t1");
    let pbase = hpause_base();
    assert_eq!(stale(&act, &pbase, Some(&running)), None);
    assert_eq!(
        stale(&act, &pbase, None),
        Some("no studio 'acme-shop'".into())
    );

    // Task moved on: paused already → stale.
    let paused = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "director",
                task_state("t1", crate::event::TaskStateChange::Paused, "hold"),
            ),
        ],
    );
    assert_eq!(
        stale(&act, &pbase, Some(&paused)),
        Some("'t1' is paused now".into())
    );
    // A task the card does not know → stale.
    let unknown = hpause("t9");
    assert_eq!(
        stale(&unknown, &pbase, Some(&running)),
        Some("no task 't9'".into())
    );
}

#[test]
fn priority_and_person_bases() {
    let running = running_state();
    // Priority: stands while t1 is `normal`, stale once it changes.
    let prio = CardAction::Priority {
        studio: "acme-shop".into(),
        task: "t1".into(),
        level: Priority::High,
    };
    let pbase = CardBase::TaskPriority {
        was: Priority::Normal,
    };
    assert_eq!(stale(&prio, &pbase, Some(&running)), None);
    let raised = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "user",
                crate::event::EventKind::TaskPriority {
                    task: "t1".into(),
                    priority: Priority::High,
                },
            ),
        ],
    );
    assert_eq!(
        stale(&prio, &pbase, Some(&raised)),
        Some("'t1' priority is high now".into())
    );

    // Close needs the person still held.
    let close = CardAction::Close {
        studio: "acme-shop".into(),
        person: "writer".into(),
    };
    let hbase = CardBase::PersonHeld;
    let mut held = running_state();
    held.roles.insert(
        "writer".into(),
        crate::state::RoleState {
            live: false,
            closed: true,
            held: true,
            ..Default::default()
        },
    );
    assert_eq!(stale(&close, &hbase, Some(&held)), None);
    held.roles.get_mut("writer").unwrap().held = false;
    assert_eq!(
        stale(&close, &hbase, Some(&held)),
        Some("'writer' is closed".into())
    );
    held.roles.remove("writer");
    assert_eq!(
        stale(&close, &hbase, Some(&held)),
        Some("no role 'writer'".into())
    );

    // Reopen needs the person still closed and unheld.
    let reopen = CardAction::Reopen {
        studio: "acme-shop".into(),
        person: "writer".into(),
    };
    let cbase = CardBase::PersonClosed;
    // No such person at all is stale the same way.
    assert_eq!(
        stale(&reopen, &cbase, Some(&running)),
        Some("no role 'writer'".into())
    );
    let mut closed = running_state();
    closed.roles.insert(
        "writer".into(),
        crate::state::RoleState {
            live: false,
            closed: true,
            held: false,
            ..Default::default()
        },
    );
    assert_eq!(stale(&reopen, &cbase, Some(&closed)), None);
    closed.roles.get_mut("writer").unwrap().live = true;
    assert_eq!(
        stale(&reopen, &cbase, Some(&closed)),
        Some("'writer' is live".into())
    );
}

/// `studio-new` goes stale the moment its name is taken.
#[test]
fn studio_new_goes_stale_when_the_name_is_taken() {
    let action = CardAction::StudioNew {
        studio: "acme-shop".into(),
        title: "Shop".into(),
        repo: "/home/user/acme-shop".into(),
        cast: "drafts/acme-shop/cast.toml".into(),
        brief: "drafts/acme-shop/brief.md".into(),
        no_git: false,
        members: vec![],
        new_repos: vec![],
        snapshot: None,
    };
    assert_eq!(stale(&action, &CardBase::StudioAbsent, None), None);
    assert_eq!(
        stale(&action, &CardBase::StudioAbsent, Some(&base_state())),
        Some("studio 'acme-shop' exists now".into())
    );
    // A mismatched action/base pair is reported, never silently open.
    assert_eq!(
        stale(&hpause("t1"), &CardBase::StudioAbsent, Some(&base_state())),
        Some("studio 'acme-shop' exists now".into())
    );
}

#[test]
fn studio_new_card_wire_compatibility() {
    use crate::members::{MemberSpec, NewRepoSpec};

    // Older log JSON lacking `members` and `new_repos` still deserializes.
    let legacy = serde_json::json!({
        "action": "studio_new",
        "studio": "acme-shop",
        "title": "Shop",
        "repo": "/home/user/acme-shop",
        "cast": "drafts/acme-shop/cast.toml",
        "brief": "drafts/acme-shop/brief.md",
    });
    let parsed: CardAction = serde_json::from_value(legacy).expect("legacy deserializes");
    match &parsed {
        CardAction::StudioNew {
            members, new_repos, ..
        } => {
            assert!(members.is_empty());
            assert!(new_repos.is_empty());
        }
        other => panic!("unexpected action: {other:?}"),
    }
    // Empty `members` / `new_repos` omit fields on the wire.
    let encoded_legacy = serde_json::to_value(&parsed).expect("legacy serializes");
    assert!(encoded_legacy.get("members").is_none());
    assert!(encoded_legacy.get("new_repos").is_none());

    // Newer cards with members still carry `repo`, cast, and brief for older clients.
    let with_members = CardAction::StudioNew {
        studio: "acme-shop".into(),
        title: "Shop".into(),
        repo: "/home/user/backlot/studios/acme-shop/workspace".into(),
        cast: "drafts/acme-shop/cast.toml".into(),
        brief: "drafts/acme-shop/brief.md".into(),
        no_git: false,
        members: vec![MemberSpec {
            name: "web".into(),
            path: "/home/user/acme-web".into(),
            git_ref: Some("main".into()),
        }],
        new_repos: vec![NewRepoSpec {
            name: "proto".into(),
            branch: "main".into(),
        }],
        snapshot: None,
    };
    let wire = serde_json::to_value(&with_members).expect("new card serializes");

    #[derive(serde::Deserialize)]
    struct OldStudioNew {
        action: String,
        studio: String,
        title: String,
        repo: String,
        cast: String,
        brief: String,
        #[serde(default)]
        no_git: bool,
    }
    let old_client: OldStudioNew =
        serde_json::from_value(wire).expect("older client deserializes newer card");
    assert_eq!(old_client.action, "studio_new");
    assert_eq!(old_client.studio, "acme-shop");
    assert_eq!(old_client.title, "Shop");
    assert_eq!(
        old_client.repo,
        "/home/user/backlot/studios/acme-shop/workspace"
    );
    assert_eq!(old_client.cast, "drafts/acme-shop/cast.toml");
    assert_eq!(old_client.brief, "drafts/acme-shop/brief.md");
    assert!(!old_client.no_git);
}

#[test]
fn remote_access_card_label_validation_and_staleness() {
    use crate::hollywood_state::HollywoodState;
    use crate::hollywood_validate::validate as hvalidate;

    let action = CardAction::RemoteAccess {
        studio: "acme-shop".into(),
        role: "actor-a".into(),
        hosts: vec!["host-a".into(), "host-b".into()],
        command: "scp -P 22 host-a:/x host-b:/y".into(),
        source_seq: 42,
    };
    assert_eq!(action.studio(), "acme-shop");
    assert_eq!(
        action.label(),
        "allow actor-a in acme-shop to connect to host-a, host-b \u{2014} scp -P 22 host-a:/x host-b:/y"
    );

    let mut hs = HollywoodState::default();
    let prop_kind = HollywoodKind::CardProposed {
        action: action.clone(),
        why: "needs remote copy".into(),
        base: CardBase::MissingRemoteGrants,
    };
    let prop =
        crate::hollywood::NewHollywoodEvent::new(crate::EventBy::role("stage"), prop_kind.clone());
    assert!(hvalidate(&hs, &prop).is_ok());

    apply(&mut hs, &hev(1, "stage", prop_kind));
    assert!(hs.has_open_remote_access_card(
        "acme-shop",
        "actor-a",
        &["host-a".into(), "host-b".into()]
    ));
    assert!(hs.has_remote_access_source("acme-shop", 42));

    let s = base_state();
    assert_eq!(
        stale(&action, &CardBase::MissingRemoteGrants, Some(&s)),
        None
    );

    // Granting only host-a keeps the multi-host card un-stale; granting both makes it stale.
    let partial = state_with(
        &crate::testkit::base_events(),
        vec![(
            "user",
            crate::event::EventKind::PermitGranted {
                id: "p1".into(),
                scope: crate::permit::PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: crate::permit::PermitKind::Remote,
                rule: "host-a".into(),
                outward: true,
                from: 42,
                runner: "stage".into(),
            },
        )],
    );
    assert_eq!(
        stale(&action, &CardBase::MissingRemoteGrants, Some(&partial)),
        None
    );
    let both = state_with(
        &crate::testkit::base_events(),
        vec![
            (
                "user",
                crate::event::EventKind::PermitGranted {
                    id: "p1".into(),
                    scope: crate::permit::PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: crate::permit::PermitKind::Remote,
                    rule: "host-a".into(),
                    outward: true,
                    from: 42,
                    runner: "stage".into(),
                },
            ),
            (
                "user",
                crate::event::EventKind::PermitGranted {
                    id: "p2".into(),
                    scope: crate::permit::PermitScope::Role,
                    role: Some("actor-a".into()),
                    permit_kind: crate::permit::PermitKind::Remote,
                    rule: "host-b".into(),
                    outward: true,
                    from: 42,
                    runner: "stage".into(),
                },
            ),
        ],
    );
    assert!(stale(&action, &CardBase::MissingRemoteGrants, Some(&both)).is_some());
}
