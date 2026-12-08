//! Prompt-linked advice: validation, replay/reducer closure, summary
//! projection, and ledger compatibility.

use std::collections::BTreeMap;

use crate::event::{ApprovalDecision, EventKind, PERMISSION_PROMPT, PromptAdvice};
use crate::state::{apply, replay};
use crate::summary::summary;
use crate::testkit::{base_events, cast, ev, new_ev, role_started, state_with};
use crate::validate::validate;

fn attention() -> EventKind {
    EventKind::AttentionRaised {
        role: "actor-t1-c1".into(),
        reason: PERMISSION_PROMPT.into(),
        detail: "git push origin main".into(),
        needs_user: true,
        account: None,
        reset_at_ms: None,
    }
}

fn advice(attention: u64, advise: ApprovalDecision) -> EventKind {
    EventKind::MessageQueued {
        to: "user".into(),
        file: None,
        purpose: Some("ask".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: Some(PromptAdvice {
            role: "actor-t1-c1".into(),
            attention,
            advise,
            why: "It stays in the task worktree. The push only uses the recorded remote.".into(),
        }),
    }
}

fn prompted_events() -> Vec<crate::event::Event> {
    let mut events = base_events();
    events.push(ev(4, "director", cast("t1", "actor-a", "a")));
    events.push(ev(5, "actor-t1-c1", role_started("actor-t1-c1")));
    events.push(ev(6, "actor-t1-c1", attention()));
    events
}

#[test]
fn prompt_advice_requires_another_roles_open_prompt() {
    let state = replay(&prompted_events());
    assert!(
        validate(
            &state,
            &new_ev("director", advice(6, ApprovalDecision::Allow))
        )
        .is_ok()
    );
    assert!(
        validate(
            &state,
            &new_ev("actor-t1-c1", advice(6, ApprovalDecision::Allow))
        )
        .is_err()
    );
    assert!(
        validate(
            &state,
            &new_ev("director", advice(99, ApprovalDecision::Allow))
        )
        .is_err()
    );
    let no_prompt = state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    );
    assert!(
        validate(
            &no_prompt,
            &new_ev("director", advice(6, ApprovalDecision::Allow))
        )
        .is_err()
    );
}

#[test]
fn approval_closes_prompt_advice_but_not_freeform_asks() {
    let mut events = prompted_events();
    events.push(ev(7, "director", advice(6, ApprovalDecision::Allow)));
    events.push(ev(
        8,
        "director",
        EventKind::MessageQueued {
            to: "user".into(),
            file: Some("messages/8-ask.md".into()),
            purpose: Some("ask".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    events.push(ev(
        9,
        "user",
        EventKind::RoleApproval {
            role: "actor-t1-c1".into(),
            decision: ApprovalDecision::Allow,
        },
    ));
    let state = replay(&events);
    assert!(
        state
            .ask_answers
            .iter()
            .any(|a| a.target == 7 && a.seq == 9),
        "the linked advice closes in reduced state"
    );
    assert!(
        crate::summary_build::is_ask_answered(&state, "director", 7),
        "the linked advice itself is closed"
    );
    assert!(
        !crate::summary_build::is_ask_answered(&state, "director", 8),
        "an unrelated free-form ask from the same role stays open"
    );

    let summary = summary(
        &[("acme-shop".into(), state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    let actor = summary.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert!(actor.prompt_advice.is_none());
    assert!(actor.asks.is_none());
}

#[test]
fn attention_clear_closes_prompt_advice_and_open_summary_projects_it() {
    let mut events = prompted_events();
    events.push(ev(7, "director", advice(6, ApprovalDecision::Deny)));
    let state = replay(&events);
    let before = summary(
        &[("acme-shop".into(), state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    let actor = before.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    let projected = actor
        .prompt_advice
        .as_ref()
        .expect("linked advice projected");
    assert_eq!(projected.advisor, "director");
    assert_eq!(projected.advise, ApprovalDecision::Deny);
    assert!(projected.why.contains("recorded remote"));
    assert!(
        actor.asks.is_none(),
        "linked advice must not become an ASKS row"
    );

    // The adviser carrying on with other work is not an answer: only
    // the prompt's resolution or attention clear closes linked advice.
    let mut state = state;
    apply(
        &mut state,
        &ev(
            8,
            "director",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some("messages/8-note.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    let still_open = summary(
        &[("acme-shop".into(), state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    assert!(
        still_open.studios[0]
            .roles
            .iter()
            .find(|r| r.role == "actor-t1-c1")
            .unwrap()
            .prompt_advice
            .is_some(),
        "the adviser's later work must not close the prompt advice"
    );

    apply(
        &mut state,
        &ev(
            9,
            "user",
            EventKind::AttentionCleared {
                target: 6,
                reason: None,
            },
        ),
    );
    assert!(
        state
            .ask_answers
            .iter()
            .any(|a| a.target == 7 && a.seq == 9),
        "the linked advice closes in reduced state"
    );
    let cleared = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    let actor = cleared.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert!(actor.prompt_advice.is_none());
    assert!(actor.asks.is_none());
}

#[test]
fn old_message_queued_ledgers_replay_without_prompt_field() {
    let kind = advice(6, ApprovalDecision::Allow);
    let mut value = serde_json::to_value(&kind).unwrap();
    value.as_object_mut().unwrap().remove("prompt");
    let replayed: EventKind = serde_json::from_value(value).unwrap();
    assert!(matches!(
        replayed,
        EventKind::MessageQueued { prompt: None, .. }
    ));
}

/// An actor prompt starts as the director's (`needs_user: false`), so the
/// Call Sheet shows no PROMPT row for it. Advice hides the ASKS row, so the
/// advice itself must make the prompt the person's — otherwise the person
/// never sees either.
#[test]
fn advice_on_an_actor_prompt_puts_it_in_front_of_the_person() {
    let mut events = base_events();
    events.push(ev(4, "director", cast("t1", "actor-a", "a")));
    events.push(ev(5, "actor-t1-c1", role_started("actor-t1-c1")));
    events.push(ev(
        6,
        "actor-t1-c1",
        EventKind::AttentionRaised {
            role: "actor-t1-c1".into(),
            reason: PERMISSION_PROMPT.into(),
            detail: "backlot deliver --task t1".into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    ));
    let view = |events: &[crate::event::Event]| {
        let s = summary(
            &[("acme-shop".into(), replay(events))],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            0,
        );
        let studio = s.studios[0].clone();
        let actor = studio
            .roles
            .iter()
            .find(|r| r.role == "actor-t1-c1")
            .unwrap()
            .clone();
        (studio.waiting, actor.attention_user, actor.attention)
    };
    let (waiting, user, _) = view(&events);
    assert_eq!((waiting, user), (0, false), "unadvised: the director's");

    events.push(ev(7, "director", advice(6, ApprovalDecision::Allow)));
    let (waiting, user, attention) = view(&events);
    assert_eq!((waiting, user), (1, true), "advised: the person's");
    assert!(attention.unwrap().contains("needs the user"));

    events.push(ev(
        8,
        "user",
        EventKind::RoleApproval {
            role: "actor-t1-c1".into(),
            decision: ApprovalDecision::Allow,
        },
    ));
    events.push(ev(
        9,
        "stage",
        EventKind::AttentionCleared {
            target: 6,
            reason: Some("answered".into()),
        },
    ));
    let (waiting, user, _) = view(&events);
    assert_eq!((waiting, user), (0, false), "answered: gone");
}
