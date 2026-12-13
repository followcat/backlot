//! Notice-routing cases that span the task's own facts: the
//! changes-requested review that takes the task to `at_cap` owes
//! the producer — not the actor — and a resume that returns a
//! blocked task to `running` owes its actor.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::event::{
    AuditVerdict, CANNOT_RESUME, Cause, EventKind, TaskStateChange, Verdict,
};
use backlot_model::state::{Attention, Message, StudioState, apply, replay};
use backlot_model::testkit::*;

use crate::notices;
use crate::test_support::TestDir;

const DIR: &str = "/state/studios/acme-shop";

fn dir() -> &'static Path {
    Path::new(DIR)
}

/// `base_events` whose studio declares `unit` and `lint`.
fn checked_base() -> Vec<backlot_model::Event> {
    let mut evs = base_events();
    let EventKind::StudioCreated { checks, .. } = &mut evs[0].kind else {
        unreachable!()
    };
    *checks = vec![
        check_decl("unit", "cargo test --lib", 60),
        check_decl("lint", "cargo clippy", 60),
    ];
    evs
}

/// A `task.checked` on t1 delivery 1 for `name`.
fn checked_ev(seq: u64, name: &str, code: Option<i32>, timed_out: bool) -> backlot_model::Event {
    ev(
        seq,
        "stage",
        EventKind::TaskChecked {
            task: "t1".into(),
            delivery: 1,
            name: name.into(),
            exit_code: code,
            timed_out,
            expect_failed: None,
            output: format!("checks/5-{name}.log"),
            duration_ms: 10,
        },
    )
}

/// The reviewer's delivery notice waits until every declared check
/// of the delivery has its `task.checked` — then it separates what
/// the stage ran, with each log, from what the actor reported.
#[test]
fn a_delivery_notice_waits_for_the_stage_checks() {
    let mut d = delivered("t1", 1, "a", 1);
    if let EventKind::TaskDelivered { checks, .. } = &mut d {
        *checks = vec![backlot_model::event::Check {
            name: "build".into(),
            passed: true,
        }];
    }
    let mut state = state_with(
        &checked_base(),
        vec![("director", cast("t1", "actor-a", "a")), ("actor", d)],
    );
    // Nothing owed while both declared checks are unrecorded.
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "delivered")
    );
    // One of two recorded: still waiting.
    apply(&mut state, &checked_ev(6, "unit", Some(0), false));
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "delivered")
    );
    // Both recorded: the notice lands.
    apply(&mut state, &checked_ev(7, "lint", None, true));
    let n = notices::owed(&state, dir())
        .into_iter()
        .find(|n| n.label == "delivered")
        .expect("delivered notice");
    assert_eq!(n.to, "director");
    assert_eq!(n.source_seq, 5);
    for want in [
        "Stage ran:",
        "- unit: pass — ",
        "checks/5-unit.log",
        "- lint: timed out — ",
        "checks/5-lint.log",
        "The actor reported: build=pass",
    ] {
        assert!(n.body.contains(want), "notice misses {want}: {}", n.body);
    }
}

/// A task reviewed before its checks landed still gets the notice —
/// each check that never ran says it has no record.
#[test]
fn a_task_that_moved_on_gets_the_notice_anyway() {
    let state = state_with(
        &checked_base(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor", delivered("t1", 1, "a", 1)),
            (
                "stage",
                EventKind::TaskChecked {
                    task: "t1".into(),
                    delivery: 1,
                    name: "unit".into(),
                    exit_code: Some(1),
                    timed_out: false,
                    expect_failed: None,
                    output: "checks/5-unit.log".into(),
                    duration_ms: 10,
                },
            ),
            (
                "director",
                reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
            ),
        ],
    );
    let n = notices::owed(&state, dir())
        .into_iter()
        .find(|n| n.label == "delivered")
        .expect("delivered notice");
    assert!(n.body.contains("- unit: fail (exit 1)"), "{}", n.body);
    assert!(n.body.contains("- lint: no record"), "{}", n.body);
}

/// The stage never runs checks on a read-only audit (no commits), so
/// its delivery notice must not wait for records that cannot come: the
/// director would otherwise never hear of the audit and the studio sat
/// idle with the delivery unreviewed.
#[test]
fn an_audit_delivery_notice_does_not_wait_for_checks_that_never_run() {
    let mut base = checked_base();
    base[2] = ev(3, "director", task_created("t1", "audit", 1));
    let mut d = delivered("t1", 1, "a", 1);
    if let EventKind::TaskDelivered { commits, .. } = &mut d {
        commits.clear();
    }
    let state = state_with(
        &base,
        vec![("director", cast("t1", "actor-a", "a")), ("actor", d)],
    );
    let n = notices::owed(&state, dir())
        .into_iter()
        .find(|n| n.label == "delivered")
        .expect("an audit delivery notice owed while declared checks are unrecorded");
    assert_eq!(n.to, "director");
    assert!(n.body.contains("Stage checks do not run"), "{}", n.body);
    assert!(!n.body.contains("no record"), "{}", n.body);
}

/// With no checks declared the notice says so outright, and still
/// separates the actor's own claims.
#[test]
fn a_delivery_notice_says_so_with_no_checks_declared() {
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor", delivered("t1", 1, "a", 1)),
        ],
    );
    let n = notices::owed(&state, dir())
        .into_iter()
        .find(|n| n.label == "delivered")
        .expect("delivered notice");
    assert!(n.body.contains("No checks were declared"), "{}", n.body);
    assert!(n.body.contains("The actor reported:"), "{}", n.body);
}

/// t1 under actor-a, delivered and sent back twice below the cap,
/// then once past it — the third `changes_requested` lands `at_cap`
/// (cap 2). The below-cap reviews' seqs are 6 and 8, the
/// cap-crosser's 10.
fn at_cap_state() -> StudioState {
    state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
            ),
            ("actor", delivered("t1", 2, "a", 1)),
            (
                "director",
                reviewed("t1", 2, Verdict::ChangesRequested, vec![]),
            ),
            ("actor", delivered("t1", 3, "a", 1)),
            (
                "director",
                reviewed("t1", 3, Verdict::ChangesRequested, vec![]),
            ),
        ],
    )
}

/// The review that takes the task to `at_cap` owes the producer
/// exactly one `at-cap` notice — conclusion, rounds and the three
/// ways on — and the actor no `rework` it could never act on; the
/// below-cap rounds' `rework` notices are untouched.
#[test]
fn the_cap_review_owes_the_producer_not_the_actor() {
    let mut state = at_cap_state();
    let owed = notices::owed(&state, dir());
    let at_cap = owed.iter().find(|n| n.label == "at-cap").expect("at-cap");
    assert_eq!(at_cap.to, "producer");
    assert_eq!(at_cap.source_seq, 10);
    let body = &at_cap.body;
    for want in [
        "conclusion on t1 d3",
        "rework cap",
        "--verdict partially-accepted",
        "backlot task abandon --task t1",
        "backlot cast --task t1",
        "decides this with the user",
    ] {
        assert!(body.contains(want), "at-cap body misses {want}: {body}");
    }
    // The actor's rework notices are the two below-cap rounds only —
    // nothing carries the cap review's seq to the actor.
    let reworks: Vec<_> = owed.iter().filter(|n| n.label == "rework").collect();
    assert_eq!(reworks.len(), 2, "{owed:?}");
    assert!(
        reworks
            .iter()
            .all(|n| n.to == "actor-t1-c1" && n.source_seq != 10)
    );

    // A message carrying the cap review's seq is the second pass —
    // nothing is owed again.
    state.messages.push(Message {
        seq: 40,
        from: "stage".into(),
        to: "producer".into(),
        file: Some("messages/10-at-cap.md".into()),
        purpose: None,
        source_seq: Some(10),
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    });
    let owed = notices::owed(&state, dir());
    assert!(owed.iter().all(|n| n.label != "at-cap"), "{owed:?}");
}

/// A `cannot resume` attention owes one `lost` notice routed like a
/// stall: an actor's to its task reviewer, the writer's and the
/// director's to the producer, the producer's to nobody. The actor's
/// body names the role, why, and the ways on — abandon or recast.
#[test]
fn a_cannot_resume_owes_one_lost_notice_on_the_stalled_route() {
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "actor-t1-c1".into(),
                    reason: CANNOT_RESUME.into(),
                    detail: "lost 3 times in 10 minutes".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "writer".into(),
                    reason: CANNOT_RESUME.into(),
                    detail: "no session id to resume".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "director".into(),
                    reason: CANNOT_RESUME.into(),
                    detail: "no session id to resume".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "producer".into(),
                    reason: CANNOT_RESUME.into(),
                    detail: "no session id to resume".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let lost: Vec<_> = owed.iter().filter(|n| n.label == "lost").collect();
    assert_eq!(lost.len(), 3, "the producer tells nobody: {owed:?}");
    let by_to: BTreeMap<&str, _> = lost.iter().map(|n| (n.to.as_str(), n)).collect();
    // The actor's to its task reviewer — the director cast it.
    let actor_notice = by_to["director"];
    assert_eq!(actor_notice.source_seq, 5);
    for want in [
        "actor-t1-c1",
        "lost 3 times in 10 minutes",
        "backlot task abandon --task t1",
        "backlot cast --task t1",
    ] {
        assert!(
            actor_notice.body.contains(want),
            "lost body misses {want}: {}",
            actor_notice.body
        );
    }
    // Writer's and director's to the producer, one each.
    let producers: Vec<u64> = lost
        .iter()
        .filter(|n| n.to == "producer")
        .map(|n| n.source_seq)
        .collect();
    assert_eq!(producers, [6, 7], "{owed:?}");
    assert!(lost.iter().all(|n| n.to != "user"), "{owed:?}");

    // Already queued once: nothing is owed again for any of them.
    let mut state = state;
    for seq in [5, 6, 7, 8] {
        state.messages.push(Message {
            seq: 40 + seq,
            from: "stage".into(),
            to: "x".into(),
            file: Some(format!("messages/{seq}-lost.md")),
            purpose: None,
            source_seq: Some(seq),
            for_role: None,
            delivered: false,
            dropped: false,
            dropped_reason: None,
            ts_ms: 0,
            via: None,
            delivered_ms: None,
            prompt: None,
        });
    }
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "lost")
    );
}

/// A producer that cannot resume is the user's (or Hollywood's) to
/// fix, but a live director is told — once, with the body that says
/// no studio command revives it. No director live means no notice.
#[test]
fn a_cannot_resume_producer_tells_a_live_director() {
    let mut state = state_with(&base_events(), vec![("director", role_started("director"))]);
    state.attention.push(Attention {
        seq: 20,
        role: "producer".into(),
        reason: CANNOT_RESUME.into(),
        detail: "no session id to resume".into(),
        open: true,
        ts_ms: 0,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    });
    let owed = notices::owed(&state, dir());
    let lost: Vec<_> = owed.iter().filter(|n| n.label == "lost").collect();
    assert_eq!(lost.len(), 1, "{owed:?}");
    assert_eq!(lost[0].to, "director");
    assert_eq!(lost[0].source_seq, 20);
    for want in [
        "producer cannot resume",
        "no session id to resume",
        "cannot restart the producer",
        "only the user (or Hollywood) can intervene",
    ] {
        assert!(
            lost[0].body.contains(want),
            "producer lost body misses {want}: {}",
            lost[0].body
        );
    }
    assert!(
        !lost[0].body.contains("backlot tell producer"),
        "{}",
        lost[0].body
    );

    // No director live: the panel and `backlot status` carry it alone.
    let mut state = replay(&base_events());
    state.attention.push(Attention {
        seq: 20,
        role: "producer".into(),
        reason: CANNOT_RESUME.into(),
        detail: "no session id to resume".into(),
        open: true,
        ts_ms: 0,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    });
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "lost")
    );
}

/// A `role.resumed` with reason `recovered` owes the role itself
/// exactly one `recovered` notice — the terminal was lost, the
/// session resumed, anything running then has stopped, a
/// permission-prompted command must be run again. A `reopened`
/// resume owes none.
#[test]
fn a_recovered_resume_owes_the_role_one_notice() {
    let resumed = |seq: u64, role: &str, reason: &str| {
        (
            "stage",
            EventKind::RoleResumed {
                role: role.into(),
                terminal: Some(format!("t{seq}")),
                actor: Some(actor("a")),
                session_id: Some("sess-1".into()),
                reason: Some(reason.into()),
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
                conversation_db_bytes: None,
            },
        )
    };
    let mut state = state_with(
        &base_events(),
        vec![
            (
                "stage",
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some("t4".into()),
                    actor: Some(actor("a")),
                    session_id: Some("sess-1".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            resumed(5, "producer", "recovered"),
        ],
    );
    let owed = notices::owed(&state, dir());
    let recovered: Vec<_> = owed.iter().filter(|n| n.label == "recovered").collect();
    assert_eq!(recovered.len(), 1, "{owed:?}");
    let n = recovered[0];
    assert_eq!(n.to, "producer");
    assert_eq!(n.source_seq, 5);
    for want in [
        "terminal was lost",
        "resumed its session",
        "has stopped",
        "backlot status",
        "permission prompt",
        "run again",
    ] {
        assert!(
            n.body.contains(want),
            "recovered body misses {want}: {}",
            n.body
        );
    }

    // Queued once: nothing is owed again — a restart repeats nothing.
    state.messages.push(Message {
        seq: 40,
        from: "stage".into(),
        to: "producer".into(),
        file: Some("messages/5-recovered.md".into()),
        purpose: None,
        source_seq: Some(5),
        for_role: None,
        delivered: false,
        dropped: false,
        dropped_reason: None,
        ts_ms: 0,
        via: None,
        delivered_ms: None,
        prompt: None,
    });
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "recovered")
    );

    // A `reopened` resume owes none.
    let state = state_with(
        &base_events(),
        vec![
            (
                "stage",
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some("t4".into()),
                    actor: Some(actor("a")),
                    session_id: Some("sess-1".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            resumed(5, "producer", "reopened"),
        ],
    );
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "recovered")
    );
}

/// A `changes_requested` review below the cap still owes the actor
/// its rework notice, unchanged.
#[test]
fn below_the_cap_the_rework_notice_is_unchanged() {
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let rework = owed.iter().find(|n| n.label == "rework").expect("rework");
    assert_eq!(rework.to, "actor-t1-c1");
    assert_eq!(rework.source_seq, 6);
    assert!(
        rework
            .body
            .contains("Fix what it names and deliver again with `backlot deliver`."),
        "{}",
        rework.body
    );
    assert!(owed.iter().all(|n| n.label != "at-cap"));
}

/// A resume that returns the task to `running` — straight out of
/// `blocked`, or a pause of running work — owes the current actor
/// exactly one `resumed` notice naming who resumed it and the
/// reason. A resume that only restores `delivered` or `blocked`
/// owes none, and a task with no cast owes none either.
#[test]
fn a_resume_to_running_owes_the_actor() {
    // blocked -> running: the resume the S6 loop needs.
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "actor",
                task_state("t1", TaskStateChange::Blocked, "needs an answer"),
            ),
            (
                "director",
                task_state("t1", TaskStateChange::Resumed, "answered"),
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let resumed: Vec<_> = owed.iter().filter(|n| n.label == "resumed").collect();
    assert_eq!(resumed.len(), 1, "{owed:?}");
    let n = resumed[0];
    assert_eq!(n.to, "actor-t1-c1");
    assert_eq!(n.source_seq, 6);
    for want in ["director", "answered", "carry on"] {
        assert!(
            n.body.contains(want),
            "resumed body misses {want}: {}",
            n.body
        );
    }

    // Paused from running -> running: owed the same way.
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "director",
                task_state("t1", TaskStateChange::Paused, "hold"),
            ),
            (
                "director",
                task_state("t1", TaskStateChange::Resumed, "go on"),
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let resumed: Vec<_> = owed.iter().filter(|n| n.label == "resumed").collect();
    assert_eq!(resumed.len(), 1, "{owed:?}");
    assert_eq!(resumed[0].to, "actor-t1-c1");

    // Paused from delivered -> delivered: the review picks back
    // up, the actor has nothing to carry on.
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor", delivered("t1", 1, "a", 1)),
            (
                "director",
                task_state("t1", TaskStateChange::Paused, "hold"),
            ),
            (
                "director",
                task_state("t1", TaskStateChange::Resumed, "go on"),
            ),
        ],
    );
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "resumed")
    );

    // Paused from blocked -> blocked: still waiting.
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "actor",
                task_state("t1", TaskStateChange::Blocked, "needs an answer"),
            ),
            (
                "director",
                task_state("t1", TaskStateChange::Paused, "hold"),
            ),
            (
                "director",
                task_state("t1", TaskStateChange::Resumed, "still waiting"),
            ),
        ],
    );
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "resumed")
    );

    // No cast: nobody to tell.
    let state = state_with(
        &base_events(),
        vec![
            ("actor", task_state("t1", TaskStateChange::Blocked, "stuck")),
            ("director", task_state("t1", TaskStateChange::Resumed, "go")),
        ],
    );
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "resumed")
    );
}

/// A dropped notice still counts as handled: `owed`'s `sent` set
/// reads every queued message's `source_seq`, dropped or not, so a
/// dropped notice is never re-queued — the drop is what stops it,
/// not a delete.
#[test]
fn a_dropped_notice_still_counts_as_handled() {
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)), // seq 5
            (
                "stage",
                EventKind::MessageQueued {
                    to: "director".into(),
                    file: Some("messages/5-delivered.md".into()),
                    purpose: None,
                    source_seq: Some(5),
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
            (
                "stage",
                EventKind::MessageDropped {
                    target: 6,
                    reason: "superseded".into(),
                },
            ),
        ],
    );
    assert!(state.messages[0].dropped, "the drop landed");
    let owed = notices::owed(&state, dir());
    assert!(owed.iter().all(|n| n.source_seq != 5), "{owed:?}");
}

/// A `task.reviewed` whose reviewer field is the producer — the
/// light path, where the producer already knows the verdict it
/// recorded.
fn producer_reviewed(task: &str, n: u32, verdict: Verdict) -> EventKind {
    let mut kind = reviewed(task, n, verdict, vec![]);
    let EventKind::TaskReviewed { reviewer, .. } = &mut kind else {
        unreachable!()
    };
    *reviewer = "producer".into();
    kind
}

/// A queued stage notice, for dedup checks.
fn queued_notice(seq: u64, source_seq: u64, label: &str, to: &str) -> Message {
    Message {
        seq,
        from: "stage".into(),
        to: to.into(),
        file: Some(format!("messages/{source_seq}-{label}.md")),
        purpose: None,
        source_seq: Some(source_seq),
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

/// A director's accepted review owes the producer exactly one
/// `verdict` notice on the review's seq. The body carries the task,
/// verdict, first conclusion line, delivery facts and the accepted
/// count; once that message exists a replay owes nothing again.
#[test]
fn an_accepted_verdict_notice_is_factual_and_replays_nothing() {
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "fix", 1)));
    let mut state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),    // seq 5
            ("actor-t1-c1", delivered("t1", 1, "a", 1)), // seq 6
            (
                "director",
                reviewed("t1", 1, Verdict::Accepted, vec![]), // seq 7
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let verdicts: Vec<_> = owed.iter().filter(|n| n.label == "verdict").collect();
    assert_eq!(verdicts.len(), 1, "{owed:?}");
    let n = verdicts[0];
    assert_eq!(n.to, "producer");
    assert_eq!(n.source_seq, 7);
    for want in [
        "Task `t1`: title t1",
        "Delivery: 1",
        "Verdict: accepted",
        "Conclusion: conclusion on t1 d1",
        "Commits: `a..b`",
        &format!("Report: `{}/reports/t1-d1.md`", DIR),
        "tasks accepted 1/2",
    ] {
        assert!(
            n.body.contains(want),
            "verdict body misses {want}: {}",
            n.body
        );
    }
    assert!(
        n.body.trim_end().ends_with(
            "Brief the person if this changes what they know; routine accepts may wait for the next milestone."
        ),
        "missing the producer guidance: {}",
        n.body
    );

    // Queued once — even dropped or undelivered — a replay or stage
    // restart owes nothing more for the review's seq.
    state
        .messages
        .push(queued_notice(40, 7, "verdict", "producer"));
    assert!(
        notices::owed(&state, dir())
            .iter()
            .all(|n| n.label != "verdict")
    );
}

/// Below the cap, a changes-requested review keeps the actor's
/// `rework` notice exactly where it was and adds the producer's
/// `verdict` notice on the same source seq. The body names the
/// delivery's commit range, report and copied findings file.
#[test]
fn a_changes_requested_review_keeps_rework_and_adds_verdict() {
    let dir = TestDir::new("backlot-verdict-notice");
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    std::fs::write(dir.join("reports/6-findings-review.json"), "[]\n").unwrap();
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed(
                    "t1",
                    1,
                    Verdict::ChangesRequested,
                    vec![finding("f1", Cause::DeliveryDefect)],
                ), // seq 6
            ),
        ],
    );
    let owed = notices::owed(&state, dir.path());
    let rework = owed.iter().find(|n| n.label == "rework").expect("rework");
    assert_eq!(rework.to, "actor-t1-c1");
    assert_eq!(rework.source_seq, 6);
    assert!(
        rework
            .body
            .contains("Fix what it names and deliver again with `backlot deliver`."),
        "the rework notice changed: {}",
        rework.body
    );

    let verdict = owed.iter().find(|n| n.label == "verdict").expect("verdict");
    assert_eq!(verdict.to, "producer");
    assert_eq!(verdict.source_seq, 6);
    assert!(
        verdict.body.contains("Verdict: changes-requested"),
        "{}",
        verdict.body
    );
    for want in [
        "Commits: `a..b`".to_string(),
        format!("Report: `{}/reports/t1-d1.md`", dir.path().display()),
        format!(
            "Findings: `{}/reports/6-findings-review.json`",
            dir.path().display()
        ),
    ] {
        assert!(
            verdict.body.contains(&want),
            "verdict body misses {want}: {}",
            verdict.body
        );
    }
}

/// A blocked verdict tells the producer the block reason — the
/// review conclusion's first line — while the existing blocked-task
/// notice still goes to the task's reviewer unchanged.
#[test]
fn a_blocked_verdict_names_the_reason_and_blocked_routing_is_unchanged() {
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "fix", 1)));
    let mut review = reviewed("t1", 1, Verdict::Blocked, vec![]);
    let EventKind::TaskReviewed { conclusion, .. } = &mut review else {
        unreachable!()
    };
    *conclusion = "waiting on the upstream api\nmore detail".into();
    let state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),    // seq 5
            ("actor-t1-c1", delivered("t1", 1, "a", 1)), // seq 6
            ("director", review),                        // seq 7
            ("director", cast("t2", "actor-b", "b")),    // seq 8
            (
                "actor-t2-c1",
                task_state("t2", TaskStateChange::Blocked, "needs an answer"), // seq 9
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let verdict = owed
        .iter()
        .find(|n| n.label == "verdict" && n.source_seq == 7)
        .expect("verdict");
    assert_eq!(verdict.to, "producer");
    assert!(
        verdict.body.contains("Verdict: blocked"),
        "{}",
        verdict.body
    );
    assert!(
        verdict
            .body
            .contains("Block reason: waiting on the upstream api"),
        "{}",
        verdict.body
    );
    assert!(!verdict.body.contains("more detail"), "{}", verdict.body);

    let blocked = owed
        .iter()
        .find(|n| n.label == "blocked" && n.source_seq == 9)
        .expect("blocked");
    assert_eq!(blocked.to, "director");
    assert!(
        blocked
            .body
            .contains("Task `t2` is blocked: needs an answer"),
        "the blocked notice changed: {}",
        blocked.body
    );
}

/// The light path stays quiet: a review the producer itself recorded
/// owes no verdict notice. A director's review on a sibling task in
/// the same state is the control that still owes one.
#[test]
fn a_producers_own_review_queues_no_verdict() {
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "fix", 1)));
    let state = state_with(
        &base,
        vec![
            ("producer", cast("t1", "actor-a", "a")),    // seq 5
            ("actor-t1-c1", delivered("t1", 1, "a", 1)), // seq 6
            ("producer", producer_reviewed("t1", 1, Verdict::Accepted)), // seq 7
            ("director", cast("t2", "actor-b", "b")),    // seq 8
            ("actor-t2-c1", delivered("t2", 1, "b", 1)), // seq 9
            (
                "director",
                reviewed("t2", 1, Verdict::Accepted, vec![]), // seq 10
            ),
        ],
    );
    let verdicts: Vec<_> = notices::owed(&state, dir())
        .into_iter()
        .filter(|n| n.label == "verdict")
        .collect();
    assert!(
        verdicts.iter().all(|n| n.source_seq != 7),
        "the producer's own review was noticed: {verdicts:?}"
    );
    assert!(
        verdicts.iter().any(|n| n.source_seq == 10),
        "the director control owes a verdict: {verdicts:?}"
    );
}

/// The cap-crossing changes-requested review keeps the existing
/// `at-cap` notice as its one producer notice; the below-cap reviews
/// still owe their own verdict notices.
#[test]
fn the_cap_review_keeps_at_cap_without_a_verdict_duplicate() {
    let state = at_cap_state();
    let owed = notices::owed(&state, dir());
    let cap_notices: Vec<_> = owed
        .iter()
        .filter(|n| n.source_seq == 10 && n.to == "producer")
        .collect();
    assert_eq!(cap_notices.len(), 1, "{owed:?}");
    assert_eq!(cap_notices[0].label, "at-cap");
    assert!(
        owed.iter()
            .all(|n| !(n.label == "verdict" && n.source_seq == 10)),
        "the cap review gained a duplicate verdict: {owed:?}"
    );
    for seq in [6, 8] {
        assert!(
            owed.iter()
                .any(|n| n.label == "verdict" && n.source_seq == seq),
            "below-cap review seq {seq} owes a verdict: {owed:?}"
        );
    }
}

/// Only the conclusion's first line goes into the notice, capped at
/// 200 chars on a char boundary.
#[test]
fn a_long_conclusion_is_capped_in_the_verdict_notice() {
    let long = format!("{}\nsecond line", "x".repeat(240));
    let mut review = reviewed("t1", 1, Verdict::Accepted, vec![]);
    let EventKind::TaskReviewed { conclusion, .. } = &mut review else {
        unreachable!()
    };
    *conclusion = long;
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", review),
        ],
    );
    let verdict = notices::owed(&state, dir())
        .into_iter()
        .find(|n| n.label == "verdict")
        .expect("verdict");
    let capped = "x".repeat(200);
    assert!(
        verdict.body.contains(&format!("Conclusion: {capped}")),
        "{}",
        verdict.body
    );
    assert!(
        !verdict.body.contains(&"x".repeat(201)),
        "the conclusion ran past 200 chars: {}",
        verdict.body
    );
    assert!(
        !verdict.body.contains("second line"),
        "the conclusion's second line leaked: {}",
        verdict.body
    );
}

/// An `over budget` raise owes the director AND the producer one
/// notice each on the same `source_seq` — both queued in the one
/// pass, each naming the task, the role and the ways on.
#[test]
fn an_over_budget_raise_notices_director_and_producer() {
    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "actor-t1-c1".into(),
                    reason: "over budget".into(),
                    detail: "task t1 is over budget: 3s used of 2s".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
        ],
    );
    let owed = notices::owed(&state, dir());
    let over: Vec<_> = owed.iter().filter(|n| n.label == "over budget").collect();
    let mut tos: Vec<&str> = over.iter().map(|n| n.to.as_str()).collect();
    tos.sort();
    assert_eq!(tos, ["director", "producer"], "{owed:?}");
    assert!(over.iter().all(|n| n.source_seq == 5), "{owed:?}");
    for n in &over {
        for want in ["t1", "actor-t1-c1", "3s used of 2s"] {
            assert!(n.body.contains(want), "body misses {want}: {}", n.body);
        }
    }
}

/// Passing supervision emits one `supervision-passed` notice to the
/// reviewer (`director`), dedups across replay via `review_sent`,
/// ignores superseded passes, links report paths without inlining
/// report bodies, and leaves producer hold behavior untouched.
#[test]
fn supervision_passed_emits_once_and_dedups_across_replay() {
    let dir = TestDir::new("backlot-supervision-passed");
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    std::fs::write(
        dir.join("reports/audit-t1-d1.md"),
        "SECRET_AUDIT_BODY\ndetails\n",
    )
    .unwrap();

    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "feature", 1)));
    let mut state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("director", cast("t2", "actor-b", "b")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 8,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t1-d1".into(),
                    verdict: AuditVerdict::Pass,
                    report: "reports/audit-t1-d1.md".into(),
                    findings: vec![],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
        ],
    );

    let owed = notices::owed(&state, &dir);
    let passed: Vec<_> = owed
        .iter()
        .filter(|n| n.label == "supervision-passed")
        .collect();
    assert_eq!(passed.len(), 1, "expected one supervision-passed: {owed:?}");
    let p = passed[0];
    assert_eq!(p.to, "director");
    assert_eq!(p.source_seq, 11);
    assert!(p.body.contains("t1"), "{}", p.body);
    assert!(p.body.contains("delivery 1"), "{}", p.body);
    assert!(p.body.contains("reports/audit-t1-d1.md"), "{}", p.body);
    assert!(
        !p.body.contains("SECRET_AUDIT_BODY"),
        "report body leaked into notice: {}",
        p.body
    );

    // Producer routine hold behavior (`Option 3B`) remains untouched: while t2
    // is still open, t1's factual producer verdict copy still holds.
    let producer_verdicts: Vec<_> = owed
        .into_iter()
        .filter(|n| n.to == "producer" && n.label == "verdict")
        .collect();
    assert_eq!(producer_verdicts.len(), 1);
    let held = crate::producer_inbox::select(&state, &dir, producer_verdicts);
    assert!(held.queue.is_empty(), "{held:?}");
    assert_eq!(held.held.len(), 1);

    // Simulated stage restart: once recorded in `messages/`, replay skips it.
    state
        .messages
        .push(queued_notice(20, 11, "supervision-passed", "director"));
    let after_restart = notices::owed(&state, &dir);
    assert!(
        after_restart
            .iter()
            .all(|n| n.label != "supervision-passed"),
        "supervision-passed re-emitted after restart: {after_restart:?}"
    );

    // A later supervision/delivery/review event supersedes an older pass.
    let superseded_state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 8,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t1-d1".into(),
                    verdict: AuditVerdict::Pass,
                    report: "reports/audit-t1-d1.md".into(),
                    findings: vec![],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
            ("actor-t1-c1", delivered("t1", 2, "a", 1)),
        ],
    );
    let superseded_owed = notices::owed(&superseded_state, &dir);
    assert!(
        superseded_owed
            .iter()
            .all(|n| !(n.label == "supervision-passed" && n.source_seq == 11)),
        "superseded pass still emitted: {superseded_owed:?}"
    );
}

/// A `d >= 2` delivery notice to the director includes `review_delta`
/// (`for_audit = false`, with the fast-path cue when the director already
/// accepted `d1`) and keeps linking the report path without inlining it.
#[test]
fn d2_delivery_notice_includes_review_delta_and_fast_path_without_inlining_report() {
    // Case A: director accepted d1, supervision asked for changes -> d2 fast path.
    let dir = TestDir::new("backlot-d2-delta-fast");
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    std::fs::write(dir.join("reports/t1-d1.md"), "SECRET_D1_REPORT\n").unwrap();
    std::fs::write(dir.join("reports/t1-d2.md"), "SECRET_D2_REPORT\n").unwrap();

    let state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 6,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t1-d1".into(),
                    verdict: AuditVerdict::ChangesRequested,
                    report: "reports/audit-t1-d1.md".into(),
                    findings: vec![finding("F_SUP_A", Cause::DeliveryDefect)],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
            ("actor-t1-c1", delivered("t1", 2, "a", 1)),
        ],
    );
    let owed = notices::owed(&state, &dir);
    let d1 = owed
        .iter()
        .find(|n| n.label == "delivered" && n.source_seq == 5)
        .expect("d1 notice");
    assert!(
        !d1.body.contains("## Rework delta"),
        "d1 should have no delta: {}",
        d1.body
    );

    let d2 = owed
        .iter()
        .find(|n| n.label == "delivered" && n.source_seq == 10)
        .expect("d2 notice");
    assert_eq!(d2.to, "director");
    for want in [
        "## Rework delta (d1 -> d2)",
        "Fast path: director already accepted d1; only remaining findings require verification.",
        "### Open findings from d1",
        "F_SUP_A",
        "- report:",
        "reports/t1-d2.md",
    ] {
        assert!(d2.body.contains(want), "d2 misses {want}: {}", d2.body);
    }
    for secret in ["SECRET_D1_REPORT", "SECRET_D2_REPORT"] {
        assert!(
            !d2.body.contains(secret),
            "report body {secret} leaked into d2 notice: {}",
            d2.body
        );
    }

    // Case B: director rejected d1 -> d2 delta without fast path.
    let rejected = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed(
                    "t1",
                    1,
                    Verdict::ChangesRequested,
                    vec![finding("F_DIR_1", Cause::DeliveryDefect)],
                ),
            ),
            ("actor-t1-c1", delivered("t1", 2, "a", 1)),
        ],
    );
    let rej_d2 = notices::owed(&rejected, &dir)
        .into_iter()
        .find(|n| n.label == "delivered" && n.source_seq == 7)
        .expect("rejected d2 notice");
    assert!(rej_d2.body.contains("## Rework delta (d1 -> d2)"));
    assert!(rej_d2.body.contains("F_DIR_1"));
    assert!(!rej_d2.body.contains("Fast path: director already accepted"));
}

/// Upgrading an existing studio with historic `SupervisionStep::Passed`
/// events records `supervision-passed-horizon` at `state.last_seq`,
/// keeping historic passes quiet while post-horizon passes still emit.
#[test]
fn supervision_passed_horizon_upgrades_existing_studio_without_replaying_historic_passes() {
    let dir = TestDir::new("backlot-sup-pass-upgrade");
    std::fs::write(dir.join("events.jsonl"), "").unwrap();

    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "feature", 1)));
    let mut state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("director", cast("t2", "actor-b", "b")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 8,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t1-d1".into(),
                    verdict: AuditVerdict::Pass,
                    report: "reports/audit-t1-d1.md".into(),
                    findings: vec![],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
        ],
    );

    let first_owed = notices::owed(&state, &dir);
    assert!(
        first_owed.iter().all(|n| n.label != "supervision-passed"),
        "historic supervision pass replayed on upgrade: {first_owed:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("supervision-passed-horizon")).unwrap(),
        "11\n"
    );

    for (seq, by, kind) in [
        (12, "actor-t2-c1", delivered("t2", 1, "b", 1)),
        (
            13,
            "director",
            reviewed_supervised("t2", 1, Verdict::Accepted, vec![]),
        ),
        (14, "stage", task_created("audit-t2-d1", "audit", 1)),
        (
            15,
            "stage",
            EventKind::SupervisionStarted {
                task: "t2".into(),
                delivery: 1,
                review_seq: 13,
                audit_task: "audit-t2-d1".into(),
            },
        ),
        (
            16,
            "stage",
            EventKind::SupervisionVerdict {
                task: "audit-t2-d1".into(),
                verdict: AuditVerdict::Pass,
                report: "reports/audit-t2-d1.md".into(),
                findings: vec![],
                follow_ups: vec![],
                usage: None,
            },
        ),
    ] {
        apply(&mut state, &ev(seq, by, kind));
    }

    let next_owed = notices::owed(&state, &dir);
    let passed: Vec<_> = next_owed
        .iter()
        .filter(|n| n.label == "supervision-passed")
        .collect();
    assert_eq!(passed.len(), 1, "expected post-horizon pass: {next_owed:?}");
    assert_eq!(passed[0].source_seq, 16);
    assert_eq!(passed[0].to, "director");
    assert_eq!(
        std::fs::read_to_string(dir.join("supervision-passed-horizon")).unwrap(),
        "11\n",
        "horizon moved"
    );
}

/// A fresh studio writes `0` to `supervision-passed-horizon` before any
/// supervision pass exists, so its very first pass emits.
#[test]
fn supervision_passed_horizon_fresh_studio_writes_zero_and_emits_first_pass() {
    let dir = TestDir::new("backlot-sup-pass-fresh");
    std::fs::write(dir.join("events.jsonl"), "").unwrap();

    let mut state = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 6,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
        ],
    );

    let _ = notices::owed(&state, &dir);
    assert_eq!(
        std::fs::read_to_string(dir.join("supervision-passed-horizon")).unwrap(),
        "0\n"
    );

    apply(
        &mut state,
        &ev(
            9,
            "stage",
            EventKind::SupervisionVerdict {
                task: "audit-t1-d1".into(),
                verdict: AuditVerdict::Pass,
                report: "reports/audit-t1-d1.md".into(),
                findings: vec![],
                follow_ups: vec![],
                usage: None,
            },
        ),
    );

    let owed = notices::owed(&state, &dir);
    assert!(
        owed.iter()
            .any(|n| n.label == "supervision-passed" && n.source_seq == 9),
        "first supervision pass suppressed: {owed:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("supervision-passed-horizon")).unwrap(),
        "0\n",
        "horizon moved"
    );
}

/// Restarting reads an existing `supervision-passed-horizon` unchanged,
/// suppressing `seq <= horizon` and emitting `seq > horizon`.
#[test]
fn supervision_passed_horizon_restart_preserves_existing_file_and_gates_by_seq() {
    let dir = TestDir::new("backlot-sup-pass-restart");
    std::fs::write(dir.join("events.jsonl"), "").unwrap();
    std::fs::write(dir.join("supervision-passed-horizon"), "11\n").unwrap();

    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "feature", 1)));
    let state = state_with(
        &base,
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("director", cast("t2", "actor-b", "b")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            (
                "director",
                reviewed_supervised("t1", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t1-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t1".into(),
                    delivery: 1,
                    review_seq: 8,
                    audit_task: "audit-t1-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t1-d1".into(),
                    verdict: AuditVerdict::Pass,
                    report: "reports/audit-t1-d1.md".into(),
                    findings: vec![],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
            ("actor-t2-c1", delivered("t2", 1, "b", 1)),
            (
                "director",
                reviewed_supervised("t2", 1, Verdict::Accepted, vec![]),
            ),
            ("stage", task_created("audit-t2-d1", "audit", 1)),
            (
                "stage",
                EventKind::SupervisionStarted {
                    task: "t2".into(),
                    delivery: 1,
                    review_seq: 13,
                    audit_task: "audit-t2-d1".into(),
                },
            ),
            (
                "stage",
                EventKind::SupervisionVerdict {
                    task: "audit-t2-d1".into(),
                    verdict: AuditVerdict::Pass,
                    report: "reports/audit-t2-d1.md".into(),
                    findings: vec![],
                    follow_ups: vec![],
                    usage: None,
                },
            ),
        ],
    );

    let owed = notices::owed(&state, &dir);
    let passed: Vec<_> = owed
        .iter()
        .filter(|n| n.label == "supervision-passed")
        .collect();
    assert_eq!(passed.len(), 1, "expected only post-horizon pass: {owed:?}");
    assert_eq!(passed[0].source_seq, 16);
    assert_eq!(
        std::fs::read_to_string(dir.join("supervision-passed-horizon")).unwrap(),
        "11\n",
        "horizon moved"
    );
}
