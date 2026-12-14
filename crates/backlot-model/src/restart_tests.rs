//! `role.restart` (L2): the request the stage carries out, its
//! refusals, and the `restarted` word the reduced state keeps.

use crate::event::*;
use crate::state::{RoleLifecycle, RoleState, apply, replay};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

fn started(role: &str, terminal: &str, session: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(terminal.into()),
        actor: Some(actor("a")),
        session_id: Some(session.into()),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

fn restart(role: &str, fresh: bool) -> EventKind {
    EventKind::RoleRestart {
        role: role.into(),
        fresh,
        reason: None,
    }
}

/// A `role.restart` on a live role lands as a request on the reduced
/// state; the `role.closed` (reason `restarted`) that carries it out
/// keeps it, and the start that follows clears it and marks the role
/// restarted.
#[test]
fn a_restart_is_a_request_the_start_clears() {
    let mut state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    assert_eq!(
        validate(&state, &new_ev("user", restart("producer", false))),
        Ok(())
    );
    apply(&mut state, &ev(9, "user", restart("producer", false)));
    let req = state.roles["producer"]
        .restart
        .clone()
        .expect("the request");
    assert_eq!(req.seq, 9);
    assert!(!req.fresh);

    // The deliberate stop the restart owns keeps the request.
    apply(
        &mut state,
        &ev(
            10,
            "stage",
            EventKind::RoleClosed {
                role: "producer".into(),
                reason: Some("restarted".into()),
            },
        ),
    );
    assert!(
        state.roles["producer"].restart.is_some(),
        "a restart's own close keeps the request"
    );

    // The start that follows clears it and stamps the restarted word.
    apply(
        &mut state,
        &ev(
            11,
            "stage",
            EventKind::RoleResumed {
                role: "producer".into(),
                terminal: Some("bl-acme-shop-producer".into()),
                actor: Some(actor("a")),
                session_id: Some("sess-p".into()),
                reason: Some("restarted".into()),
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
                conversation_db_bytes: None,
            },
        ),
    );
    let r = &state.roles["producer"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Live);
    assert!(r.restart.is_none());
    assert_eq!(r.restarted_ms, Some(11_000));
    assert_eq!(r.session_id.as_deref(), Some("sess-p"));
}

/// A fresh restart's start is a `role.started` with the fresh word:
/// it keeps the request's session out of the state, a new
/// conversation.
#[test]
fn a_fresh_restart_starts_a_new_conversation() {
    let mut state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    apply(&mut state, &ev(9, "user", restart("producer", true)));
    apply(
        &mut state,
        &ev(
            10,
            "stage",
            EventKind::RoleStarted {
                role: "producer".into(),
                terminal: Some("bl-acme-shop-producer".into()),
                actor: Some(actor("a")),
                session_id: Some("sess-new".into()),
                reason: Some("restarted".into()),
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
    );
    let r = &state.roles["producer"];
    assert_eq!(r.session_id.as_deref(), Some("sess-new"));
    assert_eq!(r.restarted_ms, Some(10_000));
    assert!(r.restart.is_none());
}

/// An old ledger's fresh restart loop replays to the same state it
/// always derived: the deliberate close keeps the abandoned id and
/// the pending request, and the session-less start that follows the
/// restart clears both. The stage decides which start is chosen; the
/// reducer only finishes what that start records (#465).
#[test]
fn an_old_fresh_restart_loop_replays_unchanged() {
    let mut events = base_events();
    events.push(ev(
        4,
        "stage",
        started("writer", "bl-acme-shop-writer", "sess-w"),
    ));
    events.push(ev(5, "user", restart("writer", true)));
    events.push(ev(
        6,
        "stage",
        EventKind::RoleClosed {
            role: "writer".into(),
            reason: Some("restarted".into()),
        },
    ));
    // The loop's old move: a stage that read the fresh request's close
    // through the closed writer fallback.
    events.push(ev(
        7,
        "stage",
        EventKind::RoleResumed {
            role: "writer".into(),
            terminal: Some("bl-acme-shop-writer".into()),
            actor: Some(actor("a")),
            session_id: Some("sess-w".into()),
            reason: Some("replan".into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    ));
    events.push(ev(
        8,
        "stage",
        EventKind::RoleClosed {
            role: "writer".into(),
            reason: Some("restarted".into()),
        },
    ));
    // The historical prefix derives as it always did: the deliberate
    // close keeps the id and the request, so old ledgers replay
    // exactly as before.
    let old = replay(&events);
    let r = &old.roles["writer"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Closed);
    assert_eq!(r.session_id.as_deref(), Some("sess-w"));
    assert!(r.restart.is_some());

    // The session-less start a fresh restart asks for clears both.
    events.push(ev(
        9,
        "stage",
        EventKind::RoleStarted {
            role: "writer".into(),
            terminal: Some("bl-acme-shop-writer".into()),
            actor: Some(actor("a")),
            session_id: None,
            reason: Some("restarted".into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    ));
    let fresh = replay(&events);
    let r = &fresh.roles["writer"];
    assert_eq!(r.lifecycle(), RoleLifecycle::Live);
    assert!(r.restart.is_none());
    assert_eq!(r.session_id, None);
    assert_eq!(r.restarted_ms, Some(9_000));
}

/// A plain close (not a restart's) ends a pending request.
#[test]
fn a_plain_close_drops_the_request() {
    let mut state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    apply(&mut state, &ev(9, "user", restart("producer", false)));
    apply(
        &mut state,
        &ev(
            10,
            "stage",
            EventKind::RoleClosed {
                role: "producer".into(),
                reason: Some("no longer desired".into()),
            },
        ),
    );
    assert!(state.roles["producer"].restart.is_none());
}

/// A restart refuses a closed person (reopen is that) and a finished
/// studio.
#[test]
fn restart_refusals() {
    let mut state = state_with(
        &base_events(),
        vec![
            ("stage", started("writer", "bl-acme-shop-writer", "sess-w")),
            (
                "stage",
                EventKind::RoleClosed {
                    role: "writer".into(),
                    reason: Some("no more plans".into()),
                },
            ),
        ],
    );
    assert_eq!(
        validate(&state, &new_ev("user", restart("writer", false))),
        Err(Refusal::RestartClosed("writer".into()))
    );
    assert_eq!(
        validate(&state, &new_ev("user", restart("nobody", false))),
        Err(Refusal::NoRole("nobody".into()))
    );

    // Finished: the live producer cannot be restarted either.
    state = state_with(
        &base_events(),
        vec![
            (
                "stage",
                started("producer", "bl-acme-shop-producer", "sess-p"),
            ),
            (
                "producer",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    assert_eq!(
        validate(&state, &new_ev("user", restart("producer", false))),
        Err(Refusal::RestartFinished)
    );
}

/// Only the user or the director restarts.
#[test]
fn restart_is_the_user_or_the_directors() {
    let state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    assert_eq!(
        validate(&state, &new_ev("actor-t1-c1", restart("producer", false))),
        Err(Refusal::RoleBound {
            role: "actor-t1-c1".into(),
            who: "the user or the director",
        })
    );
}

/// Only the explicit `restarted` close feeds the restart budget
/// history. A later start keeps it — the gate's window filter decides
/// relevance, exactly as the loss guard treats `losses` — and any
/// other close reason never adds one.
#[test]
fn only_restarted_closes_feed_the_budget_history() {
    let mut state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    for (seq, reason) in [(10, "restarted"), (11, "replan"), (12, "no longer desired")] {
        apply(
            &mut state,
            &ev(
                seq,
                "stage",
                EventKind::RoleClosed {
                    role: "producer".into(),
                    reason: Some(reason.into()),
                },
            ),
        );
        assert_eq!(state.roles["producer"].restarts, [10_000], "after {reason}");
    }
    // The start that follows a restart does not clear the history.
    apply(
        &mut state,
        &ev(
            13,
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        ),
    );
    assert_eq!(state.roles["producer"].restarts, [10_000]);
}

/// The history keeps a bounded tail: a very long-lived role cannot
/// grow it without limit, and the newest restarts stay.
#[test]
fn the_restart_history_keeps_a_bounded_tail() {
    let mut state = state_with(
        &base_events(),
        vec![(
            "stage",
            started("producer", "bl-acme-shop-producer", "sess-p"),
        )],
    );
    for seq in 10..50 {
        apply(
            &mut state,
            &ev(
                seq,
                "stage",
                EventKind::RoleClosed {
                    role: "producer".into(),
                    reason: Some("restarted".into()),
                },
            ),
        );
    }
    let restarts = &state.roles["producer"].restarts;
    assert_eq!(restarts.len(), 32);
    assert_eq!(restarts.first(), Some(&18_000));
    assert_eq!(restarts.last(), Some(&49_000));
}

/// `restarts` is derived state an older serialized state lacks: it
/// defaults empty and is not written while empty.
#[test]
fn the_budget_history_is_optional_on_the_wire() {
    let old: RoleState = serde_json::from_str(r#"{"live":true}"#).unwrap();
    assert!(old.restarts.is_empty());
    let with_one = RoleState {
        restarts: vec![7_000],
        ..RoleState::default()
    };
    let json = serde_json::to_value(&with_one).unwrap();
    assert_eq!(json["restarts"], serde_json::json!([7_000]));
    let empty = serde_json::to_value(RoleState::default()).unwrap();
    assert!(empty.get("restarts").is_none(), "{empty}");
}
