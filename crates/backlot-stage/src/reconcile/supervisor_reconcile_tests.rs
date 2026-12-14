//! Supervisor desired-start resume tests: a closed supervisor starts
//! fresh by default and resumes its recorded session only for a
//! same-task consult thread inside the signed 30-minute window.

use backlot_model::event::*;
use backlot_model::state::replay;
use backlot_model::testkit::*;

use super::Start;
use super::consult::CONSULT_RESUME_WINDOW_MS;
use super::desired::desired;

const STUDIO: &str = "acme-shop";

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

/// A consult an actor asked for: its role key names the task the
/// supervisor answers on.
fn consult(seq: u64, asker: &str) -> Event {
    ev(
        seq,
        asker,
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

/// A stage consult on a role's behalf: the `for` role names the task.
fn stage_consult(seq: u64, target: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::MessageQueued {
            to: "supervisor".into(),
            file: Some("messages/q.md".into()),
            purpose: Some("consult".into()),
            source_seq: None,
            about: None,
            for_role: Some(target.into()),
            prompt: None,
        },
    )
}

/// The supervisor's answer closes the consult it replies to.
fn answer(seq: u64, consult_seq: u64, asker: &str) -> Event {
    ev(
        seq,
        "supervisor",
        EventKind::MessageQueued {
            to: asker.into(),
            file: Some("messages/a.md".into()),
            purpose: Some("consult-answer".into()),
            source_seq: Some(consult_seq),
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

fn started(seq: u64) -> Event {
    started_with(seq, Some("ses-sup"))
}

fn started_with(seq: u64, session: Option<&str>) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: "supervisor".into(),
            terminal: Some("bl-acme-shop-supervisor".into()),
            actor: Some(actor("sup")),
            session_id: session.map(String::from),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn delivered(seq: u64, target: u64) -> Event {
    ev(seq, "stage", EventKind::MessageDelivered { target })
}

fn dropped(seq: u64, target: u64) -> Event {
    ev(
        seq,
        "stage",
        EventKind::MessageDropped {
            target,
            reason: "stale".into(),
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

fn closed_restarted(seq: u64) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleClosed {
            role: "supervisor".into(),
            reason: Some(RESTARTED.into()),
        },
    )
}

/// The wanted supervisor start at `now_ms`.
fn supervisor_start(events: &[Event], now_ms: u64) -> Start {
    let state = replay(events);
    desired(STUDIO, &state, now_ms)
        .into_iter()
        .find(|s| s.role == "supervisor")
        .unwrap_or_else(|| panic!("the consult wants the supervisor at {now_ms}"))
}

fn resumed_session(events: &[Event], now_ms: u64) -> Option<String> {
    supervisor_start(events, now_ms).resume.map(|r| r.session)
}

/// The first consult of a thread starts fresh: no earlier consult
/// names a task to continue, even though a session is recorded.
#[test]
fn the_first_consult_of_a_thread_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
    ];
    let start = supervisor_start(&events, 4_000);
    assert_eq!(start.resume, None, "{start:?}");
}

/// A same-task consult inside the window resumes the recorded session
/// with reason `consult`, at the window's inclusive edge.
#[test]
fn a_same_task_consult_inside_the_window_resumes() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
    ];
    let at = 2_000 + CONSULT_RESUME_WINDOW_MS;
    let start = supervisor_start(&events, at);
    assert_eq!(
        start.resume.as_ref().map(|r| r.session.as_str()),
        Some("ses-sup"),
        "exactly the window still resumes: {start:?}"
    );
    assert_eq!(start.resume.as_ref().map(|r| r.reason), Some("consult"));
}

/// The current consult is the newest one still owed, not a newer
/// consult that was already answered: the owed one resumes on its
/// own thread's clock when the closed session last handled that task.
#[test]
fn the_current_consult_is_the_newest_owed_one() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
        consult(8, "actor-t2-c1"),
        dropped(9, 8),
    ];
    // #8 is dropped, #7 (t1) is still owed; #2 (delivered before close) is the
    // same task's previous consult, well inside the window.
    assert_eq!(
        resumed_session(&events, 2_000 + 60_000).as_deref(),
        Some("ses-sup")
    );
}

/// A stage consult on the same task's behalf resumes the same way.
#[test]
fn a_stage_consult_on_the_same_task_inside_the_window_resumes() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        stage_consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        stage_consult(6, "actor-t2-c1"),
        delivered(7, 6),
        answer(8, 6, "actor-t2-c1"),
        closed(9),
        stage_consult(10, "actor-t2-c1"),
    ];
    // The newest delivered consult before close is #6 (t2), so #10 continues t2.
    assert_eq!(
        resumed_session(&events, 6_000 + 60_000).as_deref(),
        Some("ses-sup")
    );
}

/// A same-task consult older than the window starts fresh: the thread
/// stopped being continuous.
#[test]
fn a_same_task_consult_past_the_window_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
    ];
    assert_eq!(
        resumed_session(&events, 2_000 + CONSULT_RESUME_WINDOW_MS + 1),
        None
    );
}

/// A consult for another task starts fresh: the recorded session
/// belongs to the other task's thread.
#[test]
fn a_consult_for_another_task_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        consult(7, "actor-t2-c1"),
    ];
    assert_eq!(resumed_session(&events, 7_000), None);
}

/// A task-less consult never chains: a director consult starts fresh
/// even right after another director consult.
#[test]
fn a_task_less_consult_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "director"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "director"),
        closed(6),
        consult(7, "director"),
    ];
    assert_eq!(resumed_session(&events, 7_000), None);
}

/// A task-less consult never chains into an actor's thread: one `None`
/// side is enough to start fresh.
#[test]
fn an_actor_consult_after_a_director_consult_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "director"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "director"),
        closed(6),
        consult(7, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 7_000), None);
}

/// A recast changes the wanted identity, so the same-task consult
/// inside the window still starts fresh instead of inheriting the
/// previous person's context.
#[test]
fn a_recast_supervisor_starts_fresh_instead_of_inheriting_context() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        ev(
            7,
            "user",
            EventKind::RoleRecast {
                role: "supervisor".into(),
                actor: actor("new"),
                reason: Some("recast".into()),
                card: None,
            },
        ),
        consult(8, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 2_000 + 60_000), None);
}

/// No recorded session leaves nothing to resume, even inside the same
/// task's window.
#[test]
fn a_supervisor_with_no_recorded_session_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started_with(3, None),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 2_000 + 60_000), None);
}

/// S-01 regression: a `--fresh` restart on the supervisor must never fall
/// through to `consult::resume` and resume the abandoned consult session.
#[test]
fn fresh_restart_on_supervisor_never_resumes_consult_session() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        consult(6, "actor-t1-c1"),
        ev(
            7,
            "user",
            EventKind::RoleRestart {
                role: "supervisor".into(),
                fresh: true,
                reason: Some("stuck".into()),
            },
        ),
        closed_restarted(8),
    ];
    assert_eq!(
        resumed_session(&events, 8_000 + 1_000),
        None,
        "a fresh restart must start a new session instead of looping on consult::resume"
    );
}

/// H-22 regression: a burst of two undelivered consults for t1 after the
/// supervisor closed from t2 must start fresh, never chain t2's session.
#[test]
fn undelivered_burst_for_another_task_never_chains_closed_session() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t2-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t2-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
        consult(8, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 9_000), None);
}

/// H-22 regression: a dropped consult for t1 followed by a new consult for t1
/// after the supervisor closed from t2 must start fresh.
#[test]
fn dropped_consult_never_chains_closed_session() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t2-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t2-c1"),
        closed(6),
        consult(7, "actor-t1-c1"),
        dropped(8, 7),
        consult(9, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 10_000), None);
}

/// H-22 regression: an intervening delivered consult for another task breaks
/// the thread even when an older owed consult for t1 remains unanswered.
#[test]
fn intervening_delivered_consult_for_another_task_breaks_thread() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        consult(2, "actor-t1-c1"),
        started(3),
        delivered(4, 2),
        answer(5, 2, "actor-t1-c1"),
        consult(6, "actor-t1-c1"), // still owed, never delivered
        consult(7, "actor-t2-c1"),
        delivered(8, 7),
        answer(9, 7, "actor-t2-c1"),
        closed(10),
    ];
    assert_eq!(resumed_session(&events, 11_000), None);
}
