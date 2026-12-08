//! Staleness tests for queued Hollywood coaching messages (Commit 3).

use backlot_model::event::*;
use backlot_model::state::{Message, apply, replay};
use backlot_model::testkit::*;

use crate::stale::stale_reason;

fn coach_msg(seq: u64, to: &str, about: u64) -> Message {
    Message {
        seq,
        from: "hollywood".into(),
        to: to.into(),
        file: Some(format!("messages/{seq}-coach.md")),
        purpose: Some("coach".into()),
        source_seq: Some(about),
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    }
}

fn task_setup() -> Vec<Event> {
    let mut log = base_events();
    let mut s = log.last().unwrap().seq + 1;
    for r in ["producer", "director", "writer"] {
        log.push(ev(s, "stage", role_started(r)));
        s += 1;
    }
    log.push(ev(s, "director", task_created("t1", "feature", 1)));
    log.push(ev(s + 1, "director", cast("t1", "actor-a", "a")));
    log
}

#[test]
fn coach_msg_drops_on_review_or_newer_delivery_or_terminal_task() {
    let mut log = task_setup();
    let d1_seq = log.last().unwrap().seq + 1;
    log.push(ev(d1_seq, "actor-t1-c1", delivered("t1", 1, "a", 1)));
    let coach = coach_msg(90, "director", d1_seq);

    let open = replay(&log);
    assert_eq!(stale_reason(&open, &coach), None);

    // Coach targeting `writer` stays while writer is wanted, and drops once writer closes.
    let mut writer_log = log.clone();
    writer_log.push(ev(
        d1_seq + 1,
        "producer",
        EventKind::MessageQueued {
            to: "writer".into(),
            file: Some("messages/plan.md".into()),
            purpose: Some("plan".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    let writer_coach = coach_msg(92, "writer", d1_seq);
    assert_eq!(stale_reason(&replay(&writer_log), &writer_coach), None);
    writer_log.push(ev(
        d1_seq + 2,
        "producer",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some("messages/dispatch.md".into()),
            purpose: Some("dispatch".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    assert_eq!(
        stale_reason(&replay(&writer_log), &writer_coach),
        Some("no longer wanted")
    );

    // Scenario A: delivery reviewed -> stale.
    let review_seq = d1_seq + 1;
    let mut rev_log = log.clone();
    rev_log.push(ev(
        review_seq,
        "writer",
        reviewed("t1", 1, Verdict::ChangesRequested, Vec::new()),
    ));
    let reviewed_state = replay(&rev_log);
    assert_eq!(
        stale_reason(&reviewed_state, &coach),
        Some("delivery reviewed")
    );

    // Rework-spiral coach pointing at the review seq stays live until a newer delivery lands.
    let rework_coach = coach_msg(91, "director", review_seq);
    assert_eq!(stale_reason(&reviewed_state, &rework_coach), None);

    // Scenario B: newer delivery landed -> both delivery coach and rework coach drop.
    rev_log.push(ev(
        review_seq + 1,
        "actor-t1-c1",
        delivered("t1", 2, "b", 1),
    ));
    let newer_d = replay(&rev_log);
    assert_eq!(
        stale_reason(&newer_d, &coach_msg(90, "director", d1_seq)),
        Some("delivery reviewed")
    );
    assert_eq!(
        stale_reason(&newer_d, &rework_coach),
        Some("newer delivery landed")
    );

    // Newer delivery on an unreviewed d1 directly.
    let mut sup_log = log;
    sup_log.push(ev(d1_seq + 1, "actor-t1-c1", delivered("t1", 2, "b", 1)));
    assert_eq!(
        stale_reason(&replay(&sup_log), &coach),
        Some("newer delivery landed")
    );

    // Scenario C: task goes terminal (abandoned) -> drops.
    let mut term_state = open;
    apply(
        &mut term_state,
        &ev(
            d1_seq + 1,
            "director",
            task_state("t1", TaskStateChange::Abandoned, "done differently"),
        ),
    );
    assert_eq!(stale_reason(&term_state, &coach), Some("task closed"));
}

#[test]
fn coach_msg_drops_on_answered_ask_and_finished_studio_but_never_on_mute() {
    let mut log = task_setup();
    let ask_seq = log.last().unwrap().seq + 1;
    log.push(ev(
        ask_seq,
        "producer",
        EventKind::MessageQueued {
            to: "user".into(),
            file: Some("messages/ask.md".into()),
            purpose: Some("ask".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ));
    let mut state = replay(&log);
    let coach = coach_msg(95, "producer", ask_seq);
    assert_eq!(stale_reason(&state, &coach), None);

    // Mute must NOT drop already-queued coach messages.
    apply(
        &mut state,
        &ev(
            ask_seq + 1,
            "user",
            EventKind::StudioCoach {
                muted: true,
                reason: Some("quiet".into()),
            },
        ),
    );
    assert_eq!(stale_reason(&state, &coach), None);

    // User answers the ask (`tell producer`) -> stale.
    let mut answered = state.clone();
    apply(
        &mut answered,
        &ev(
            ask_seq + 2,
            "user",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some("messages/reply.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    assert_eq!(stale_reason(&answered, &coach), Some("ask answered"));

    // Studio finishes -> stale.
    let mut finished = state;
    apply(
        &mut finished,
        &ev(
            ask_seq + 2,
            "user",
            EventKind::StudioFinished {
                reason: "shipped".into(),
            },
        ),
    );
    assert_eq!(stale_reason(&finished, &coach), Some("studio finished"));
}
