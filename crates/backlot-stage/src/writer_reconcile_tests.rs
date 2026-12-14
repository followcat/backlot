//! Writer desired-start resume tests: a released writer resumes its
//! recorded session on a replan while its identity is unchanged, and
//! starts fresh when a recast changed that identity.

use backlot_model::event::*;
use backlot_model::state::replay;
use backlot_model::testkit::*;

use crate::reconcile::desired::desired;

fn plan_request(seq: u64) -> Event {
    ev(
        seq,
        "producer",
        EventKind::MessageQueued {
            to: "writer".into(),
            file: None,
            purpose: Some("plan".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

fn dispatch(seq: u64) -> Event {
    ev(
        seq,
        "producer",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/d.md".into()),
            purpose: Some("dispatch".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

fn started(seq: u64) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: "writer".into(),
            terminal: Some("bl-acme-shop-writer".into()),
            actor: Some(actor("wri")),
            session_id: Some("ses-writer".into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn closed(seq: u64) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleClosed {
            role: "writer".into(),
            reason: Some("dispatched".into()),
        },
    )
}

fn released() -> Vec<Event> {
    vec![
        ev(1, "user", studio_kind()),
        plan_request(2),
        started(3),
        dispatch(4),
        closed(5),
    ]
}

/// A replan after a dispatch resumes the writer's recorded session
/// while its identity is unchanged; a recast changes that identity,
/// so the same replan starts it fresh.
#[test]
fn a_replanned_writer_resumes_only_while_its_identity_is_unchanged() {
    let mut events = released();
    events.push(plan_request(6));
    let state = replay(&events);
    let start = desired("acme-shop", &state, 0)
        .into_iter()
        .find(|s| s.role == "writer")
        .expect("the replan wants the writer");
    assert_eq!(
        start.resume.as_ref().map(|r| r.session.as_str()),
        Some("ses-writer"),
        "{start:?}"
    );
    assert_eq!(start.resume.as_ref().map(|r| r.reason), Some("replan"));

    let mut events = released();
    events.push(ev(
        6,
        "user",
        EventKind::RoleRecast {
            role: "writer".into(),
            actor: actor("new"),
            reason: Some("recast".into()),
            card: None,
        },
    ));
    events.push(plan_request(7));
    let state = replay(&events);
    let start = desired("acme-shop", &state, 0)
        .into_iter()
        .find(|s| s.role == "writer")
        .expect("the replan wants the writer");
    assert_eq!(start.resume, None, "a recast must start fresh: {start:?}");
}
