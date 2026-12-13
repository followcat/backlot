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
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
        answer(5, 4, "actor-t1-c1"),
        consult(6, "actor-t1-c1"),
    ];
    let at = 4_000 + CONSULT_RESUME_WINDOW_MS;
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
/// own thread's clock.
#[test]
fn the_current_consult_is_the_newest_owed_one() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
        answer(5, 4, "actor-t1-c1"),
        consult(6, "actor-t1-c1"),
        consult(8, "actor-t2-c1"),
        answer(9, 8, "actor-t2-c1"),
    ];
    // #8 is answered but #6 (t1) is still owed; #4 is the same task's
    // previous consult, well inside the window.
    assert_eq!(
        resumed_session(&events, 4_000 + 60_000).as_deref(),
        Some("ses-sup")
    );
}

/// A stage consult on the same task's behalf resumes the same way.
#[test]
fn a_stage_consult_on_the_same_task_inside_the_window_resumes() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        stage_consult(4, "actor-t1-c1"),
        stage_consult(6, "actor-t2-c1"),
        stage_consult(8, "actor-t2-c1"),
    ];
    // The newest earlier consult is #6 (t2), so #8 continues t2.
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
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
        answer(5, 4, "actor-t1-c1"),
        consult(6, "actor-t1-c1"),
    ];
    assert_eq!(
        resumed_session(&events, 4_000 + CONSULT_RESUME_WINDOW_MS + 1),
        None
    );
}

/// A consult for another task starts fresh: the recorded session
/// belongs to the other task's thread.
#[test]
fn a_consult_for_another_task_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
        answer(5, 4, "actor-t1-c1"),
        consult(6, "actor-t2-c1"),
    ];
    assert_eq!(resumed_session(&events, 6_000), None);
}

/// A task-less consult never chains: a director consult starts fresh
/// even right after another director consult.
#[test]
fn a_task_less_consult_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "director"),
        answer(5, 4, "director"),
        consult(6, "director"),
    ];
    assert_eq!(resumed_session(&events, 6_000), None);
}

/// A task-less consult never chains into an actor's thread: one `None`
/// side is enough to start fresh.
#[test]
fn an_actor_consult_after_a_director_consult_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "director"),
        answer(5, 4, "director"),
        consult(6, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 6_000), None);
}

/// A recast changes the wanted identity, so the same-task consult
/// inside the window still starts fresh instead of inheriting the
/// previous person's context.
#[test]
fn a_recast_supervisor_starts_fresh_instead_of_inheriting_context() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started(2),
        closed(3),
        consult(4, "actor-t1-c1"),
        ev(
            5,
            "user",
            EventKind::RoleRecast {
                role: "supervisor".into(),
                actor: actor("new"),
                reason: Some("recast".into()),
                card: None,
            },
        ),
        consult(6, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 4_000 + 60_000), None);
}

/// No recorded session leaves nothing to resume, even inside the same
/// task's window.
#[test]
fn a_supervisor_with_no_recorded_session_starts_fresh() {
    let events = [
        ev(1, "user", studio_with_supervisor()),
        started_with(2, None),
        closed(3),
        consult(4, "actor-t1-c1"),
        answer(5, 4, "actor-t1-c1"),
        consult(6, "actor-t1-c1"),
    ];
    assert_eq!(resumed_session(&events, 4_000 + 60_000), None);
}
