//! Supervisor desired-start resume tests.

use backlot_model::event::*;
use backlot_model::state::replay;
use backlot_model::testkit::*;

use crate::reconcile::desired::desired;

fn studio_with_supervisor() -> EventKind {
    let mut kind = studio_kind();
    let EventKind::StudioCreated { roles, .. } = &mut kind else {
        panic!("testkit studio kind changed")
    };
    roles.supervisor = Some(SupervisorConfig {
        actor: actor("sup"),
        consult_cap: 2,
        review: Default::default(),
    });
    kind
}

fn consult(seq: u64) -> Event {
    ev(
        seq,
        "director",
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/q.md".into()),
            purpose: Some("consult".into()),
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
            role: "supervisor".into(),
            terminal: Some("t9".into()),
            actor: Some(actor("sup")),
            session_id: Some("ses-sup".into()),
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
            role: "supervisor".into(),
            reason: Some("no longer desired".into()),
        },
    )
}

#[test]
fn a_wanted_again_supervisor_resumes_its_recorded_session() {
    let state = replay(&[
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4),
    ]);
    let start = desired("acme-shop", &state)
        .into_iter()
        .find(|s| s.role == "supervisor")
        .expect("consult wants the supervisor");
    assert_eq!(
        start.resume.as_ref().map(|r| r.session.as_str()),
        Some("ses-sup")
    );
    assert_eq!(start.resume.as_ref().map(|r| r.reason), Some("consult"));
}

#[test]
fn a_recast_supervisor_starts_fresh_instead_of_inheriting_context() {
    let state = replay(&[
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        ev(
            4,
            "user",
            EventKind::RoleRecast {
                role: "supervisor".into(),
                actor: actor("new"),
                reason: Some("recast".into()),
                card: None,
            },
        ),
        consult(5),
    ]);
    let start = desired("acme-shop", &state)
        .into_iter()
        .find(|s| s.role == "supervisor")
        .expect("consult wants the supervisor");
    assert_eq!(start.resume, None);
}
