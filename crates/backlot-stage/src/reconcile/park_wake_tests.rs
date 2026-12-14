//! Wake-on-message lifecycle for a parked fixed seat: selective resume,
//! the post-write five-minute idle close, and the close deferral.

use backlot_model::event::*;
use backlot_model::park::PARK_WAKE_IDLE_MS;
use backlot_model::state::*;
use backlot_model::summary::Work;
use backlot_model::testkit::*;

use super::*;

const STUDIO: &str = "acme-shop";

fn resumed(seq: u64, role: &str, session: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleResumed {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: None,
            session_id: Some(session.into()),
            reason: Some(PARKED.into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    )
}

fn progress(seq: u64, role: &str) -> Event {
    ev(
        seq,
        role,
        EventKind::RoleProgress {
            role: role.into(),
            task: None,
            text: "answered".into(),
            progress_kind: Default::default(),
        },
    )
}

fn wake_state() -> StudioState {
    let mut events = park_tests::closed_parked_events();
    events.push(ev(
        10,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/10.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    events.push(ev(11, "stage", EventKind::MessageDelivered { target: 10 }));
    events.push(resumed(12, "director", "sess-d"));
    events.push(progress(13, "director"));
    replay(&events)
}

fn stop_action(role: &str) -> Action {
    Action::Stop {
        role: role.into(),
        terminal: format!("bl-acme-shop-{role}"),
        address: "t1".into(),
        close: true,
        reason: PARKED.into(),
    }
}

#[tokio::test]
async fn a_woken_seat_closes_only_after_writing_and_five_idle_minutes() {
    let stage = park_auto_tests::new_stage().await;
    let state = wake_state();
    assert!(!backlot_model::wanted::park_message_holds(
        &state, "director"
    ));
    assert!(
        !backlot_model::wanted::park_message_holds(&state, "producer"),
        "the producer never received the wake message"
    );

    let key = (STUDIO.into(), "director".into());
    let now = 400_000;
    stage
        .idle_since
        .borrow_mut()
        .insert(key.clone(), now - PARK_WAKE_IDLE_MS + 1);
    assert!(!park::wake_close_ready(
        &stage, STUDIO, "director", &state, now
    ));
    assert!(park::defer_close(
        &stage,
        STUDIO,
        &state,
        &stop_action("director"),
        now
    ));

    stage
        .idle_since
        .borrow_mut()
        .insert(key, now - PARK_WAKE_IDLE_MS);
    assert!(park::wake_close_ready(
        &stage, STUDIO, "director", &state, now
    ));
    assert!(!park::defer_close(
        &stage,
        STUDIO,
        &state,
        &stop_action("director"),
        now
    ));
}

#[tokio::test]
async fn a_new_queued_message_or_missing_write_keeps_the_wake_open() {
    let stage = park_auto_tests::new_stage().await;
    let mut events = park_tests::closed_parked_events();
    events.push(ev(
        10,
        "user",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/10.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    events.push(ev(11, "stage", EventKind::MessageDelivered { target: 10 }));
    events.push(resumed(12, "director", "sess-d"));
    let delivered_only = replay(&events);
    assert!(backlot_model::wanted::park_message_holds(
        &delivered_only,
        "director"
    ));
    assert!(!park::wake_close_ready(
        &stage,
        STUDIO,
        "director",
        &delivered_only,
        900_000
    ));

    let mut queued_again = delivered_only.clone();
    apply(
        &mut queued_again,
        &ev(
            13,
            "hollywood",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("messages/13.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    stage
        .idle_since
        .borrow_mut()
        .insert((STUDIO.into(), "director".into()), 0);
    assert!(!park::wake_close_ready(
        &stage,
        STUDIO,
        "director",
        &queued_again,
        900_000
    ));
}

#[test]
fn the_initial_park_close_is_not_delayed_but_a_wake_close_is() {
    let state = replay(&park_tests::closed_parked_events());
    // Both recorded closes have session_seq before the park transition: the
    // close emitted immediately after `studio.parked` is not held to the
    // wake rule even without an idle clock.
    let stageless_now = 20_000;
    let rt = crate::link::runtime().unwrap();
    let stage = rt.block_on(park_auto_tests::new_stage());
    assert!(!park::defer_close(
        &stage,
        STUDIO,
        &state,
        &stop_action("director"),
        stageless_now
    ));

    // A later resume is the wake; its close is deferred.
    let mut events = park_tests::closed_parked_events();
    events.push(resumed(10, "director", "sess-d"));
    let woken = replay(&events);
    assert!(park::defer_close(
        &stage,
        STUDIO,
        &woken,
        &stop_action("director"),
        stageless_now
    ));
    let _ = Work::Waiting;
}
