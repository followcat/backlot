//! The `## Studio delta (since #<prev_seq>)` footer: which seq counts as
//! the role's last wake, what the block says, and the hard 15-line cap.

use backlot_model::event::{EventKind, Verdict};
use backlot_model::state::{StudioState, apply, replay};
use backlot_model::testkit::{self, ev};

use crate::store;
use crate::test_support::TestDir;
use crate::wake_digest::{self, HEADER_PREFIX, MAX_LINES};

fn tmp() -> TestDir {
    TestDir::new("backlot-wake-digest")
}

/// A state with three tasks on three different outcomes, one open
/// attention and one decision.
fn busy_state() -> StudioState {
    let base = testkit::base_events();
    let mut state = replay(&base);
    let mut seq = base.len() as u64;
    let mut next = |role: &str, kind: EventKind| {
        seq += 1;
        apply(&mut state, &ev(seq, role, kind));
        seq
    };
    next("director", testkit::task_created("t2", "fix", 1));
    next("stage", testkit::role_started("actor-t1-c1"));
    next("director", testkit::cast("t1", "actor-a", "a"));
    let d1 = next("actor-t1-c1", testkit::delivered("t1", 1, "a", 1));
    next(
        "actor-t1-c1",
        EventKind::TaskChecked {
            task: "t1".into(),
            delivery: 1,
            name: "fmt".into(),
            exit_code: Some(0),
            timed_out: false,
            expect_failed: None,
            output: "checks/1-fmt.log".into(),
            duration_ms: 1,
        },
    );
    next(
        "stage",
        EventKind::TaskChecked {
            task: "t1".into(),
            delivery: 1,
            name: "clippy".into(),
            exit_code: Some(1),
            timed_out: false,
            expect_failed: None,
            output: "checks/2-clippy.log".into(),
            duration_ms: 3,
        },
    );
    next(
        "director",
        testkit::reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
    );
    next(
        "stage",
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some(format!("messages/{d1}-decision.md")),
            purpose: Some("decision".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    next(
        "stage",
        EventKind::AttentionRaised {
            role: "director".into(),
            reason: "stalled".into(),
            detail: "screen unchanged".into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    );
    state
}

/// The block opens with the header, summarizes the studio, names the
/// changed task with its checks, and closes with the role's next owed
/// command — every line a role needs to orient itself.
#[test]
fn a_delta_orients_a_waking_role() {
    let state = busy_state();
    let text = wake_digest::render(&state, None, "director");
    assert!(text.starts_with(HEADER_PREFIX), "{text}");
    assert!(text.contains("state: req v1"), "{text}");
    assert!(text.contains("design off"), "{text}");
    assert!(
        text.contains("actors 1/"),
        "a live actor is counted: {text}"
    );
    assert!(text.contains("task t1"), "changed task named: {text}");
    assert!(text.contains("checks 1/2"), "check tally: {text}");
    assert!(text.contains("review changes-requested"), "{text}");
    assert!(text.contains("decisions: #"), "{text}");
    assert!(text.contains("attention: stalled"), "{text}");
    let last = text.lines().last().unwrap();
    assert!(last.starts_with("next for director:"), "{text}");
}

/// `prev_seq` is the latest wake of that role in the ledger — a delivered
/// message or report addressed to it, or its own start/resume — and the
/// reduced state answers when there is no ledger on disk.
#[test]
fn prev_seq_comes_from_the_ledger_or_the_reduced_state() {
    let dir = tmp();
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("user"),
                testkit::studio_kind(),
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let append = |kind: EventKind| {
        store::append(&dir, move |_, _| {
            Ok::<_, std::convert::Infallible>(store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role("stage"), kind),
                files: Vec::new(),
            })
        })
        .unwrap()
    };
    append(testkit::role_started("director"));
    let to_director = append(EventKind::MessageQueued {
        to: "director".into(),
        file: Some("messages/3-note.md".into()),
        purpose: None,
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    });
    append(EventKind::MessageDelivered {
        target: to_director.seq,
    });
    let to_producer = append(EventKind::MessageQueued {
        to: "producer".into(),
        file: Some("messages/5-note.md".into()),
        purpose: None,
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    });
    append(EventKind::MessageDelivered {
        target: to_producer.seq,
    });
    let state = store::load_state(&dir).unwrap();
    assert_eq!(
        wake_digest::prev_seq(&state, Some(&dir), "director"),
        4,
        "its own last wake"
    );
    assert_eq!(
        wake_digest::prev_seq(&state, Some(&dir), "producer"),
        6,
        "the producer's own"
    );

    // A role that never woke reads 0 from a ledger that never names it.
    assert_eq!(wake_digest::prev_seq(&state, Some(&dir), "writer"), 0);

    // No studio dir to read: the reduced state's own touch marks answer.
    let mut synthetic = state.clone();
    synthetic.role_stage_touch_seq.insert("director".into(), 41);
    synthetic.roles.get_mut("director").unwrap().session_seq = 7;
    assert_eq!(wake_digest::prev_seq(&synthetic, None, "director"), 41);
    synthetic.role_stage_touch_seq.clear();
    assert_eq!(wake_digest::prev_seq(&synthetic, None, "director"), 7);
}

/// However long the studio's history, the block never grows past
/// `MAX_LINES` — the header, the state summary and the `next for` line
/// are always among the lines that survive.
#[test]
fn a_long_history_still_fits_fifteen_lines() {
    let base = testkit::base_events();
    let mut state = replay(&base);
    let mut seq = base.len() as u64;
    for i in 2..=30u64 {
        seq += 1;
        apply(
            &mut state,
            &ev(
                seq,
                "director",
                testkit::task_created(&format!("t{i}"), "fix", 1),
            ),
        );
        seq += 1;
        apply(
            &mut state,
            &ev(
                seq,
                "director",
                EventKind::MessageQueued {
                    to: "director".into(),
                    file: Some(format!("messages/{seq}-decision.md")),
                    purpose: Some("decision".into()),
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
        );
        seq += 1;
        apply(
            &mut state,
            &ev(
                seq,
                "stage",
                EventKind::AttentionRaised {
                    role: "director".into(),
                    reason: "stalled".into(),
                    detail: format!("screen unchanged {i}"),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
        );
    }
    let text = wake_digest::render(&state, None, "director");
    assert!(
        text.lines().count() <= MAX_LINES,
        "{} lines: {text}",
        text.lines().count()
    );
    assert!(text.starts_with(HEADER_PREFIX), "{text}");
    assert!(text.lines().nth(1).unwrap().starts_with("state:"), "{text}");
    assert!(
        text.lines()
            .last()
            .unwrap()
            .starts_with("next for director:"),
        "{text}"
    );
    assert!(
        text.contains("more"),
        "the truncation names what it dropped: {text}"
    );
}

/// A body that already carries the footer — a nudge file written with
/// one — is left exactly as it is; a body without one gets it appended.
#[test]
fn a_body_is_given_the_footer_at_most_once() {
    let state = busy_state();
    let with = format!("# owed\n\n{HEADER_PREFIX}7)\nstate: old\n");
    assert_eq!(
        wake_digest::attach_to(&state, None, "director", with.clone()),
        with
    );
    let got = wake_digest::attach_to(&state, None, "director", "# owed\n\nbody\n".into());
    assert!(got.starts_with("# owed\n\nbody\n\n"), "{got}");
    assert!(got.contains(HEADER_PREFIX), "{got}");
}

fn supervised_studio_event() -> backlot_model::EventKind {
    let mut kind = backlot_model::testkit::studio_kind();
    if let backlot_model::event::EventKind::StudioCreated { roles, .. } = &mut kind {
        roles.supervisor = Some(backlot_model::event::SupervisorConfig {
            actor: backlot_model::testkit::actor("sup"),
            consult_cap: 2,
            review: Default::default(),
        });
    }
    kind
}

fn replay_seq(events: Vec<backlot_model::Event>) -> StudioState {
    let mut state = StudioState::default();
    for event in events {
        backlot_model::state::apply(&mut state, &event);
    }
    state
}

#[test]
fn changed_since_includes_task_with_new_cast_only() {
    use backlot_model::testkit::{cast, ev, task_created};

    let mut state = replay_seq(vec![
        ev(1, "producer", supervised_studio_event()),
        ev(2, "director", task_created("t1", "feature", 1)),
        ev(3, "director", cast("t1", "actor-a", "fit")),
    ]);
    state.role_stage_touch_seq.insert("director".into(), 2);
    let t1 = state.tasks.get("t1").unwrap();
    assert!(t1.created_seq <= 2 && t1.closed_seq.is_none());
    assert!(
        t1.deliveries.is_empty()
            && t1.reviews.is_empty()
            && t1.checked.is_empty()
            && t1.state_changes.is_empty()
    );
    assert!(t1.casts.iter().any(|c| c.seq > 2));

    let digest = wake_digest::render(&state, None, "director");
    assert!(digest.contains("task t1"), "{digest}");
}

#[test]
fn changed_since_includes_task_with_new_supervision_event_only() {
    use backlot_model::event::{EventKind, Verdict};
    use backlot_model::supervise::AuditVerdict;
    use backlot_model::testkit::{cast, delivered, ev, task_created};

    let mut state = replay_seq(vec![
        ev(1, "producer", supervised_studio_event()),
        ev(2, "director", task_created("t1", "feature", 1)),
        ev(3, "director", cast("t1", "actor-a", "fit")),
        ev(4, "actor-t1-c1", delivered("t1", 1, "done", 1)),
        ev(
            5,
            "director",
            EventKind::TaskReviewed {
                task: "t1".into(),
                delivery: 1,
                reviewer: "director".into(),
                verdict: Verdict::Accepted,
                conclusion: "ok".into(),
                findings: Vec::new(),
                upstream_changes: Vec::new(),
                follow_ups: Vec::new(),
                supervised: true,
            },
        ),
        ev(6, "director", task_created("t2", "audit", 1)),
        ev(7, "director", cast("t2", "actor-a", "audit")),
        ev(
            8,
            "stage",
            EventKind::SupervisionStarted {
                task: "t1".into(),
                delivery: 1,
                review_seq: 5,
                audit_task: "t2".into(),
            },
        ),
        ev(
            9,
            "actor-t2-c1",
            EventKind::SupervisionVerdict {
                task: "t2".into(),
                verdict: AuditVerdict::ChangesRequested,
                report: "fix issue".into(),
                findings: Vec::new(),
                follow_ups: Vec::new(),
                usage: None,
            },
        ),
    ]);
    state.role_stage_touch_seq.insert("director".into(), 8);
    let t1 = state.tasks.get("t1").unwrap();
    assert!(t1.created_seq <= 8 && t1.closed_seq.is_none());
    assert!(t1.deliveries.iter().all(|d| d.seq <= 8));
    assert!(t1.reviews.iter().all(|r| r.seq <= 8));
    assert!(t1.checked.is_empty() && t1.state_changes.is_empty());
    assert!(t1.casts.iter().all(|c| c.seq <= 8));
    assert!(t1.supervision_events.iter().any(|s| s.seq > 8));

    let digest = wake_digest::render(&state, None, "director");
    assert!(digest.contains("task t1"), "{digest}");
}

#[test]
fn changed_since_includes_task_with_new_audit_verdict_only() {
    use backlot_model::event::{EventKind, Verdict};
    use backlot_model::supervise::AuditVerdict;
    use backlot_model::testkit::{cast, delivered, ev, task_created};

    let mut state = replay_seq(vec![
        ev(1, "producer", supervised_studio_event()),
        ev(2, "director", task_created("t1", "feature", 1)),
        ev(3, "director", cast("t1", "actor-a", "fit")),
        ev(4, "actor-t1-c1", delivered("t1", 1, "done", 1)),
        ev(
            5,
            "director",
            EventKind::TaskReviewed {
                task: "t1".into(),
                delivery: 1,
                reviewer: "director".into(),
                verdict: Verdict::Accepted,
                conclusion: "ok".into(),
                findings: Vec::new(),
                upstream_changes: Vec::new(),
                follow_ups: Vec::new(),
                supervised: true,
            },
        ),
        ev(6, "director", task_created("t2", "audit", 1)),
        ev(7, "director", cast("t2", "actor-a", "audit")),
        ev(
            8,
            "stage",
            EventKind::SupervisionStarted {
                task: "t1".into(),
                delivery: 1,
                review_seq: 5,
                audit_task: "t2".into(),
            },
        ),
        ev(
            9,
            "actor-t2-c1",
            EventKind::SupervisionVerdict {
                task: "t2".into(),
                verdict: AuditVerdict::ChangesRequested,
                report: "fix issue".into(),
                findings: Vec::new(),
                follow_ups: Vec::new(),
                usage: None,
            },
        ),
        ev(
            10,
            "actor-t2-c1",
            EventKind::SupervisionVerdict {
                task: "t2".into(),
                verdict: AuditVerdict::Pass,
                report: "clean".into(),
                findings: Vec::new(),
                follow_ups: Vec::new(),
                usage: None,
            },
        ),
    ]);
    state.role_stage_touch_seq.insert("director".into(), 9);
    let t2 = state.tasks.get("t2").unwrap();
    assert!(t2.created_seq <= 9 && t2.closed_seq == Some(9));
    assert!(
        t2.deliveries.is_empty()
            && t2.reviews.is_empty()
            && t2.checked.is_empty()
            && t2.state_changes.is_empty()
            && t2.supervision_events.is_empty()
    );
    assert!(t2.casts.iter().all(|c| c.seq <= 9));
    assert!(t2.audit_verdicts.iter().any(|v| v.seq > 9));

    let digest = wake_digest::render(&state, None, "director");
    assert!(digest.contains("task t2"), "{digest}");
}

/// L-04 regression: `prev_seq` reads `StudioState.role_last_wake_seq` from the
/// replayed state without re-reading `events.jsonl` on disk.
#[test]
fn prev_seq_uses_replayed_state_without_rereading_events_jsonl() {
    let dir = tmp();
    store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("user"),
                testkit::studio_kind(),
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let append = |kind: EventKind| {
        store::append(&dir, move |_, _| {
            Ok::<_, std::convert::Infallible>(store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role("stage"), kind),
                files: Vec::new(),
            })
        })
        .unwrap()
    };
    append(testkit::role_started("director"));
    let msg = append(EventKind::MessageQueued {
        to: "director".into(),
        file: None,
        purpose: None,
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    });
    let deliv = append(EventKind::MessageDelivered { target: msg.seq });
    // An unrelated approval bumps `role_stage_touch_seq` but is not a wake.
    append(EventKind::StageAnswered {
        role: "director".into(),
        dialog: "folder-trust".into(),
        key: "Enter".into(),
        cwd: "/tmp".into(),
    });
    let state = store::load_state(&dir).unwrap();
    // Remove `events.jsonl` to prove `prev_seq` never touches the disk log.
    std::fs::remove_file(dir.join("events.jsonl")).unwrap();
    assert_eq!(
        wake_digest::prev_seq(&state, Some(&dir), "director"),
        deliv.seq
    );
}
