//! Tests for coaching signals (`hcoach`), `hnotice` wiring, and `hnotice_stale` drops.

use std::collections::BTreeMap;

use backlot_model::event::*;
use backlot_model::hollywood::{HMessage, HollywoodState};
use backlot_model::state::{StudioState, TaskStatus, apply, replay};
use backlot_model::testkit as tk;

use crate::config::HollywoodCoachCfg;
use crate::hcoach;
use crate::hnotice;
use crate::hnotice_stale;
use crate::store;
use crate::test_support::TestDir;

fn coach_ev(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> backlot_model::Event {
    backlot_model::NewEvent::new(tk::by(role), kind).stamp(seq, ts_ms)
}

fn studio_created(cap: u32, checks: Vec<CheckDecl>) -> EventKind {
    let mut kind = tk::studio_kind();
    if let EventKind::StudioCreated {
        rework_cap,
        checks: chk,
        ..
    } = &mut kind
    {
        *rework_cap = cap;
        *chk = checks;
    }
    kind
}

fn studio_with_cap(cap: u32, checks: Vec<CheckDecl>) -> Vec<backlot_model::Event> {
    vec![
        tk::ev(1, "user", studio_created(cap, checks)),
        tk::ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        tk::ev(3, "director", tk::task_created("t1", "feature", 1)),
        tk::ev(4, "director", tk::cast("t1", "actor-a", "a")),
    ]
}

#[test]
fn unverified_delivery_fires_and_respects_skips_and_muted() {
    let tmp = TestDir::new("backlot-hcoach-unverified");
    let mut log = studio_with_cap(3, vec![]);
    log.push(tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)));
    let state = replay(&log);
    let sdir = store::studio_dir(tmp.path(), "acme");
    let n = hcoach::notices_for_studio(
        "acme",
        &state,
        Some(&sdir),
        HollywoodCoachCfg::default(),
        10_000,
    );
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].label, "coach");
    assert_eq!(n[0].signal, Some("unverified_delivery"));
    assert_eq!(n[0].role.as_deref(), Some("director"));
    assert_eq!(n[0].source_seq, Some(5));
    let expected_path = sdir.join("reports/t1-d1.md").display().to_string();
    assert!(n[0].body.contains(&expected_path), "{}", n[0].body);

    // Muted studio raises no coach notices.
    let mut muted = state.clone();
    apply(
        &mut muted,
        &tk::ev(
            6,
            "user",
            EventKind::StudioCoach {
                muted: true,
                reason: None,
            },
        ),
    );
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &muted,
            Some(&sdir),
            HollywoodCoachCfg::default(),
            10_000
        )
        .is_empty()
    );

    // Declared check still missing -> waits; once TaskChecked passes -> skipped (`checked_of` non-empty).
    let mut log_decl = studio_with_cap(3, vec![tk::check_decl("lint", "true", 10)]);
    log_decl.push(tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)));
    let pending_check = replay(&log_decl);
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &pending_check,
            None,
            HollywoodCoachCfg::default(),
            10_000
        )
        .is_empty()
    );
    let mut checked = pending_check;
    apply(
        &mut checked,
        &tk::ev(
            6,
            "stage",
            EventKind::TaskChecked {
                task: "t1".into(),
                delivery: 1,
                name: "lint".into(),
                exit_code: Some(0),
                timed_out: false,
                expect_failed: None,
                output: "checks/lint.log".into(),
                duration_ms: 10,
            },
        ),
    );
    assert!(
        hcoach::notices_for_studio("acme", &checked, None, HollywoodCoachCfg::default(), 10_000)
            .is_empty()
    );

    // Delivery with runner-attached checks -> skipped.
    let mut log_checks = studio_with_cap(3, vec![]);
    let mut del_with_checks = tk::delivered("t1", 1, "a", 1);
    if let EventKind::TaskDelivered { checks, .. } = &mut del_with_checks {
        checks.push(Check {
            name: "cargo test".into(),
            passed: true,
        });
    }
    log_checks.push(tk::ev(5, "actor-t1-c1", del_with_checks));
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &replay(&log_checks),
            None,
            HollywoodCoachCfg::default(),
            10_000
        )
        .is_empty()
    );

    // Audit task cast by producer -> skipped.
    let mut log_audit = studio_with_cap(3, vec![]);
    log_audit.push(tk::ev(5, "director", tk::task_created("t2", "audit", 1)));
    log_audit.push(tk::ev(6, "producer", tk::cast("t2", "actor-a", "a")));
    log_audit.push(tk::ev(7, "actor-t2-c1", tk::delivered("t2", 1, "a", 1)));
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &replay(&log_audit),
            None,
            HollywoodCoachCfg::default(),
            10_000
        )
        .is_empty()
    );
}

#[test]
fn rework_spiral_uses_current_cast_reviews_not_lifetime_rounds() {
    let mut log = studio_with_cap(2, vec![]);
    log.push(tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)));
    log.push(tk::ev(
        6,
        "director",
        tk::reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
    ));
    // Round 1 of cap 2 -> not yet at spiral.
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &replay(&log),
            None,
            HollywoodCoachCfg::default(),
            10_000
        )
        .is_empty()
    );

    log.push(tk::ev(7, "actor-t1-c1", tk::delivered("t1", 2, "b", 1)));
    log.push(tk::ev(
        8,
        "director",
        tk::reviewed("t1", 2, Verdict::ChangesRequested, vec![]),
    ));
    let at_cap_round = replay(&log);
    assert_eq!(at_cap_round.tasks["t1"].status, TaskStatus::Running);
    let n = hcoach::notices_for_studio(
        "acme",
        &at_cap_round,
        None,
        HollywoodCoachCfg::default(),
        10_000,
    );
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].signal, Some("rework_spiral"));
    assert_eq!(n[0].role.as_deref(), Some("director"));
    assert_eq!(n[0].source_seq, Some(8));

    // Newer delivery after the review suppresses rework_spiral.
    let mut after_deliver = at_cap_round.clone();
    apply(
        &mut after_deliver,
        &tk::ev(9, "actor-t1-c1", tk::delivered("t1", 3, "c", 1)),
    );
    // (Will emit unverified_delivery for d3, NOT rework_spiral.)
    let n2 = hcoach::notices_for_studio(
        "acme",
        &after_deliver,
        None,
        HollywoodCoachCfg::default(),
        10_000,
    );
    assert!(
        n2.iter().all(|x| x.signal != Some("rework_spiral")),
        "{n2:?}"
    );

    // Recast after 2 rounds resets current-cast count even though `rework_rounds` == 2!
    let mut recast = at_cap_round;
    apply(
        &mut recast,
        &tk::ev(9, "director", tk::cast("t1", "actor-a", "a")),
    );
    assert_eq!(recast.tasks["t1"].rework_rounds, 2);
    assert!(
        hcoach::notices_for_studio("acme", &recast, None, HollywoodCoachCfg::default(), 10_000)
            .is_empty()
    );
}

#[test]
fn open_producer_ask_respects_bootstrap_exemption_and_timeout() {
    // 1. Fresh studio (`requirement_version == 0` and no user tell): bootstrap ask is exempt.
    let mut state = replay(&[
        coach_ev(1, 1_000, "user", studio_created(0, vec![])),
        coach_ev(
            2,
            2_000,
            "producer",
            EventKind::MessageQueued {
                to: "user".into(),
                file: Some("messages/ask1.md".into()),
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    ]);
    assert!(
        hcoach::notices_for_studio(
            "acme",
            &state,
            None,
            HollywoodCoachCfg::default(),
            1_000_000
        )
        .is_empty()
    );

    // 2. Once a user message arrives AND producer asks again later -> NOT exempt.
    apply(
        &mut state,
        &coach_ev(
            3,
            3_000,
            "user",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some("messages/u1.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    apply(
        &mut state,
        &coach_ev(
            4,
            10_000,
            "producer",
            EventKind::MessageQueued {
                to: "user".into(),
                file: Some("messages/ask2.md".into()),
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    // Just below 5m (10_000 + 299_999) -> silent.
    assert!(
        hcoach::notices_for_studio("acme", &state, None, HollywoodCoachCfg::default(), 309_999)
            .is_empty()
    );
    // At exact 5m -> fires.
    let n = hcoach::notices_for_studio("acme", &state, None, HollywoodCoachCfg::default(), 310_000);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].signal, Some("open_producer_ask"));
    assert_eq!(n[0].role.as_deref(), Some("producer"));
    assert_eq!(n[0].source_seq, Some(4));

    // Answered -> disappears.
    apply(
        &mut state,
        &coach_ev(
            5,
            320_000,
            "user",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some("messages/u2.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    );
    assert!(
        hcoach::notices_for_studio("acme", &state, None, HollywoodCoachCfg::default(), 400_000)
            .is_empty()
    );
}

#[test]
fn hnotice_owed_coalesces_distinct_tasks_dedups_and_stale_drops() {
    let mut log = studio_with_cap(2, vec![]);
    log.push(tk::ev(5, "actor-t1-c1", tk::delivered("t1", 1, "a", 1)));
    log.push(tk::ev(6, "director", tk::task_created("t2", "feature", 1)));
    log.push(tk::ev(7, "director", tk::cast("t2", "actor-a", "a")));
    log.push(tk::ev(8, "actor-t2-c1", tk::delivered("t2", 1, "a", 1)));
    let state = replay(&log);
    let mut map: BTreeMap<String, StudioState> = [("acme".into(), state.clone())].into();
    let mut h = HollywoodState::default();

    // Two different tasks' unverified deliveries stay distinct (not coalesced away).
    let owed = hnotice::owed(&map, &BTreeMap::new(), &h, 10_000);
    assert_eq!(owed.len(), 2);
    assert_eq!(owed[0].source_seq, Some(5));
    assert_eq!(owed[1].source_seq, Some(8));

    // Once seq 5 is queued in Hollywood ledger, only seq 8 stays owed.
    let m5 = HMessage {
        seq: 1,
        ts_ms: 10_000,
        from: "stage".into(),
        to: "hollywood".into(),
        studio: Some("acme".into()),
        about: None,
        text: None,
        file: Some("messages/1-coach.md".into()),
        source_seq: Some(5),
        purpose: None,
        signal: Some("unverified_delivery".into()),
        delivered: false,
        dropped: false,
        seen: false,
    };
    h.messages.push(m5.clone());
    let owed2 = hnotice::owed(&map, &BTreeMap::new(), &h, 11_000);
    assert_eq!(owed2.len(), 1);
    assert_eq!(owed2[0].source_seq, Some(8));

    // Pending `m5` stays live while unreviewed, becomes "delivery reviewed" on
    // changes-requested, and "task closed" once accepted.
    assert_eq!(
        hnotice_stale::stale_reason(&m5, &map, &BTreeMap::new(), &h),
        None
    );
    let mut cr_map = map.clone();
    apply(
        cr_map.get_mut("acme").unwrap(),
        &tk::ev(
            9,
            "director",
            tk::reviewed("t1", 1, Verdict::ChangesRequested, vec![]),
        ),
    );
    assert_eq!(
        hnotice_stale::stale_reason(&m5, &cr_map, &BTreeMap::new(), &h).as_deref(),
        Some("delivery reviewed")
    );
    apply(
        map.get_mut("acme").unwrap(),
        &tk::ev(
            9,
            "director",
            tk::reviewed("t1", 1, Verdict::Accepted, vec![]),
        ),
    );
    assert_eq!(
        hnotice_stale::stale_reason(&m5, &map, &BTreeMap::new(), &h).as_deref(),
        Some("task closed")
    );
}
