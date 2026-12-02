//! Producer inbox discipline: small routine notices hold while build
//! work is open, ride immediate producer turns, batch once at the
//! terminal boundary, and keep source order inside the producer digest.

use backlot_model::event::{EventKind, TaskStateChange, Verdict};
use backlot_model::state::{Message, StudioState, apply, replay};
use backlot_model::testkit::*;

use crate::deliver::outbox;
use crate::digest;
use crate::notices::{self, Notice};
use crate::producer_inbox::{self, select, terminal_close};
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-producer-inbox")
}

fn notice(source_seq: u64, label: &'static str) -> Notice {
    Notice {
        source_seq,
        to: "producer".into(),
        label,
        body: format!("body for {label} {source_seq}"),
    }
}

fn message(seq: u64, to: &str, file: Option<&str>, source_seq: Option<u64>) -> Message {
    Message {
        seq,
        from: "user".into(),
        to: to.into(),
        file: file.map(str::to_string),
        purpose: None,
        source_seq,
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: seq * 1000,
        via: None,
        delivered_ms: None,
    }
}

fn running_state() -> StudioState {
    state_with(
        &base_events(),
        vec![("director", cast("t1", "actor-a", "a"))],
    )
}

fn terminal_state() -> StudioState {
    state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
        ],
    )
}

/// While one non-terminal build task is open, delivery/review facts
/// for the producer are recomputed but not queued: no independent wake.
#[test]
fn small_notices_hold_while_build_work_is_open() {
    let dir = tmp();
    let state = running_state();
    let selection = select(
        &state,
        &dir,
        vec![notice(5, "delivered"), notice(6, "verdict")],
    );
    assert!(selection.queue.is_empty(), "{selection:?}");
    assert_eq!(
        selection
            .held
            .iter()
            .map(|n| (n.source_seq, n.label))
            .collect::<Vec<_>>(),
        vec![(5, "delivered"), (6, "verdict")]
    );
    assert_eq!(selection.terminal_release, None);
}

/// A user tell already owes the producer a turn, so small notices
/// ride it even while build work is open.
#[test]
fn small_notices_ride_an_already_owed_user_turn() {
    let dir = tmp();
    let mut state = running_state();
    state
        .messages
        .push(message(30, "producer", Some("messages/30-note.md"), None));
    let selection = select(&state, &dir, vec![notice(5, "delivered")]);
    assert!(selection.held.is_empty(), "{selection:?}");
    assert_eq!(selection.queue.len(), 1);
    assert_eq!(selection.queue[0].label, "delivered");
    assert_eq!(selection.terminal_release, None);
}

/// The no-delay fixture: a user tell is itself immediate, ready smalls
/// ride that one outbound, and smalls arriving after the tell was
/// delivered wait for the terminal batch rather than buying a wake.
#[test]
fn a_user_tell_carries_ready_smalls_and_later_smalls_wait() {
    let dir = tmp();
    let mut state = running_state();
    state
        .messages
        .push(message(30, "producer", Some("messages/30-tell.md"), None));
    let riding = select(
        &state,
        &dir,
        vec![notice(5, "delivered"), notice(6, "verdict")],
    );
    assert_eq!(riding.queue.len(), 2, "{riding:?}");
    for (ix, n) in riding.queue.iter().enumerate() {
        state
            .messages
            .push(small_message(31 + ix as u64, n.source_seq, n.label));
    }
    let out = outbox(&state, &dir);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0].items.len(), 3);
    for m in &mut state.messages {
        m.delivered = true;
    }

    let later = vec![notice(7, "delivered"), notice(8, "verdict")];
    let held = select(&state, &dir, later.clone());
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 2);
    apply(
        &mut state,
        &ev(
            9,
            "user",
            task_state("t1", TaskStateChange::Abandoned, "cut"),
        ),
    );
    let released = select(&state, &dir, later);
    assert_eq!(released.queue.len(), 2, "{released:?}");
    assert_eq!(released.terminal_release, Some(9));
}

/// A needs-you notice in the same computed batch is immediate and
/// carries the small notices with it; none is delayed or dropped.
#[test]
fn a_needs_you_notice_in_the_same_batch_carries_small_notices() {
    let dir = tmp();
    let state = running_state();
    let selection = select(
        &state,
        &dir,
        vec![notice(5, "verdict"), notice(6, "at-cap")],
    );
    assert!(selection.held.is_empty(), "{selection:?}");
    assert_eq!(
        selection.queue.iter().map(|n| n.label).collect::<Vec<_>>(),
        vec!["at-cap", "verdict"]
    );
}

/// At the terminal boundary the accumulated smalls queue in one pass,
/// the close epoch is marked, and a later audit/supervision fact does
/// not buy a second independent routine wake.
#[test]
fn the_terminal_batch_releases_once_and_later_bookkeeping_holds() {
    let dir = tmp();
    let state = terminal_state();
    let close = terminal_close(&state).expect("terminal close");
    assert_eq!(close, 6);

    let first = select(
        &state,
        &dir,
        vec![notice(4, "delivered"), notice(6, "verdict")],
    );
    assert!(first.held.is_empty(), "{first:?}");
    assert_eq!(first.queue.len(), 2);
    assert_eq!(first.terminal_release, Some(close));
    producer_inbox::mark_released(&dir, close).unwrap();

    let later = select(&state, &dir, vec![notice(8, "supervision")]);
    assert!(later.queue.is_empty(), "{later:?}");
    assert_eq!(later.held.len(), 1);
    assert_eq!(later.terminal_release, None);
}

/// The acceptance worked example: two tasks' real delivery and verdict
/// notices arrive while a third build task is running. They cause no
/// queue entry; when the third task closes, the one terminal batch
/// carries all four in source-event arrival order. The first two tasks
/// are producer-cast so their delivery notices are producer-addressed,
/// while the director's reviews produce the verdict notices.
#[test]
fn the_worked_example_batches_four_small_notices_at_the_final_close() {
    let dir = tmp();
    let mut events = base_events();
    events.push(ev(4, "director", task_created("t2", "feature", 1)));
    events.push(ev(5, "director", task_created("t3", "feature", 1)));
    events.push(ev(6, "producer", cast("t1", "actor-a", "a")));
    events.push(ev(7, "producer", cast("t2", "actor-b", "b")));
    events.push(ev(8, "director", cast("t3", "actor-a", "a")));
    events.push(ev(9, "actor-t1-c1", delivered("t1", 1, "a", 1)));
    events.push(ev(10, "actor-t2-c1", delivered("t2", 1, "b", 1)));
    events.push(ev(
        11,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    ));
    events.push(ev(
        12,
        "director",
        reviewed("t2", 1, Verdict::Accepted, vec![]),
    ));
    let mut state = replay(&events);
    assert_eq!(terminal_close(&state), None);

    let owed_open = notices::owed(&state, &dir);
    assert_eq!(
        owed_open
            .iter()
            .filter(|n| producer_inbox::small_notice(n))
            .map(|n| (n.source_seq, n.label))
            .collect::<Vec<_>>(),
        vec![
            (9, "delivered"),
            (11, "verdict"),
            (10, "delivered"),
            (12, "verdict")
        ],
        "the generator owes the four producer smalls before ordering"
    );
    let held = select(&state, &dir, owed_open);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 4);

    apply(
        &mut state,
        &ev(
            13,
            "user",
            task_state("t3", TaskStateChange::Abandoned, "cut"),
        ),
    );
    assert_eq!(terminal_close(&state), Some(13));
    let released = select(&state, &dir, notices::owed(&state, &dir));
    assert!(released.held.is_empty(), "{released:?}");
    assert_eq!(released.terminal_release, Some(13));
    assert_eq!(
        released
            .queue
            .iter()
            .map(|n| n.source_seq)
            .collect::<Vec<_>>(),
        vec![9, 10, 11, 12]
    );

    // Those four queue entries make one producer outbound: the digest
    // is the single terminal wake the worked example allows, and the
    // digest restores source-event order across the task boundary.
    for (ix, n) in released.queue.iter().enumerate() {
        state
            .messages
            .push(small_message(20 + ix as u64, n.source_seq, n.label));
    }
    let out = outbox(&state, &dir);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0].role, "producer");
    assert_eq!(
        out[0]
            .items
            .iter()
            .map(|it| match it {
                digest::OutItem::Message(m) => m.source_seq.unwrap_or(0),
                digest::OutItem::Report(_) => 0,
            })
            .collect::<Vec<_>>(),
        vec![9, 10, 11, 12]
    );
}

/// A late small fact may join a terminal batch that is queued but not
/// yet delivered: that is the same already-scheduled producer wake, not
/// a second one. Once that batch is delivered the epoch is quiet again.
#[test]
fn a_late_small_rides_a_still_queued_terminal_batch() {
    let dir = tmp();
    let mut state = terminal_state();
    producer_inbox::mark_released(&dir, 6).unwrap();
    state.messages.push(small_message(20, 4, "delivered"));

    let riding = select(&state, &dir, vec![notice(8, "supervision")]);
    assert_eq!(riding.queue.len(), 1, "{riding:?}");
    assert!(riding.held.is_empty());
    assert_eq!(riding.terminal_release, None);

    state.messages[0].delivered = true;
    let quiet = select(&state, &dir, vec![notice(9, "supervision")]);
    assert!(quiet.queue.is_empty(), "{quiet:?}");
    assert_eq!(quiet.held.len(), 1);
}

/// Even an empty pass consumes the terminal epoch. Late bookkeeping
/// cannot become the first ready small notice and buy an extra wake.
#[test]
fn an_empty_terminal_pass_still_consumes_the_release_epoch() {
    let dir = tmp();
    let state = terminal_state();
    let empty = select(&state, &dir, Vec::new());
    assert_eq!(empty.terminal_release, Some(6), "{empty:?}");
    producer_inbox::mark_released(&dir, 6).unwrap();
    let later = select(&state, &dir, vec![notice(7, "supervision")]);
    assert!(later.queue.is_empty(), "{later:?}");
    assert_eq!(later.held.len(), 1);
}

/// Audit tasks neither keep the build wave open nor form a build wave
/// of their own: a running audit cannot gate completion, and an
/// audit-only studio has no terminal release.
#[test]
fn audit_tasks_do_not_gate_or_open_the_terminal_release() {
    let mut events = base_events();
    events.push(ev(4, "director", task_created("t2", "audit", 1)));
    events.push(ev(5, "director", cast("t1", "actor-a", "a")));
    events.push(ev(6, "actor-t1-c1", delivered("t1", 1, "a", 1)));
    events.push(ev(
        7,
        "director",
        reviewed("t1", 1, Verdict::Accepted, vec![]),
    ));
    let state = replay(&events);
    assert_eq!(terminal_close(&state), Some(7));

    let audit_only = state_with(
        &base_events()[..2],
        vec![("director", task_created("t9", "audit", 1))],
    );
    assert_eq!(terminal_close(&audit_only), None);
}

/// The light path's producer-routed delivery notice is small: it is
/// held while the task is delivered, then released when that task is
/// terminal. Stage-check completion remains part of that same notice.
#[test]
fn a_producer_delivery_notice_waits_for_the_terminal_boundary() {
    let dir = tmp();
    let mut state = state_with(
        &base_events(),
        vec![
            ("producer", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
        ],
    );
    let owed = notices::owed(&state, &dir);
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].label, "delivered");
    assert_eq!(owed[0].to, "producer");
    let held = select(&state, &dir, owed);
    assert_eq!(held.held.len(), 1, "{held:?}");
    assert!(held.queue.is_empty());

    let mut review = reviewed("t1", 1, Verdict::Accepted, vec![]);
    if let EventKind::TaskReviewed { reviewer, .. } = &mut review {
        *reviewer = "producer".into();
    }
    apply(&mut state, &ev(6, "producer", review));
    assert!(state.tasks["t1"].status.is_terminal());
    let owed = notices::owed(&state, &dir);
    let released = select(&state, &dir, owed);
    assert_eq!(released.queue.len(), 1, "{released:?}");
    assert_eq!(released.queue[0].label, "delivered");
    assert_eq!(released.terminal_release, Some(6));
}

fn small_message(seq: u64, source: u64, label: &str) -> Message {
    let mut m = message(
        seq,
        "producer",
        Some(&format!("messages/{source}-{label}.md")),
        Some(source),
    );
    m.from = "stage".into();
    m
}

/// A producer digest lists small routine notices in source-event
/// arrival order even when their labels have different digest ranks,
/// and every such heading keeps both the queue seq and source seq.
#[test]
fn the_producer_digest_preserves_small_notice_arrival_order_and_sources() {
    let dir = tmp();
    let mut state = StudioState::default();
    state.messages.push(small_message(20, 8, "delivered"));
    state.messages.push(small_message(21, 5, "verdict"));
    state.messages.push(small_message(22, 7, "supervision"));

    let out = outbox(&state, &dir);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(
        out[0].items.iter().map(|it| it.seq()).collect::<Vec<_>>(),
        vec![21, 22, 20]
    );
    let body = digest::body(&out[0].items, &dir);
    let at = |s: &str| {
        body.find(s)
            .unwrap_or_else(|| panic!("{s} missing\n{body}"))
    };
    let (v, s, d) = (
        at("## verdict (seq 21, source 5)"),
        at("## supervision (seq 22, source 7)"),
        at("## delivered (seq 20, source 8)"),
    );
    assert!(v < s && s < d, "{body}");
}
