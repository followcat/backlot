//! Clearing the restart budget gate's `cannot resume`: the window
//! aging out relaunches the role (`role live`), a plain close
//! cancels the pending request (`role closed`), and a held role
//! keeps its attention open across ticks instead of flapping. The
//! shared helper's `no longer wanted` branch is unreachable for a
//! restart-owed role — while `RoleState.restart` is set,
//! `wanted_roles` always lists it — and stays covered for lost roles
//! in `recover_tests.rs`.

use std::collections::BTreeMap;

use backlot_model::event::*;
use backlot_model::state::*;
use backlot_model::testkit::*;

use super::*;

const STUDIO: &str = "acme-shop";

fn log(events: Vec<Event>) -> StudioState {
    replay(&events)
}

fn studio() -> Vec<Event> {
    vec![
        ev(1, "user", studio_kind()),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "s".into(),
            },
        ),
    ]
}

fn started(seq: u64, role: &str, sess: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: Some(actor("a")),
            session_id: Some(sess.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

/// The start a `restarted` close asks for: a resume into the recorded
/// session, carrying the request's reason (which clears it).
fn resumed(seq: u64, role: &str, sess: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleResumed {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: Some(actor("a")),
            session_id: Some(sess.into()),
            reason: Some(RESTARTED.into()),
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
            conversation_db_bytes: None,
        },
    )
}

/// A `role.closed` with reason `restarted` at an exact time — the
/// gate reads `ts_ms`, so a restart's place in the window is a test
/// input, not its seq.
fn restarted_at(seq: u64, role: &str, ts_ms: u64) -> Event {
    let mut e = ev(
        seq,
        "stage",
        EventKind::RoleClosed {
            role: role.into(),
            reason: Some(RESTARTED.into()),
        },
    );
    e.ts_ms = ts_ms;
    e
}

fn closed(seq: u64, role: &str, reason: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleClosed {
            role: role.into(),
            reason: Some(reason.into()),
        },
    )
}

fn restart(seq: u64, role: &str) -> Event {
    ev(
        seq,
        "user",
        EventKind::RoleRestart {
            role: role.into(),
            fresh: false,
            reason: None,
        },
    )
}

fn attention(seq: u64, role: &str, reason: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::AttentionRaised {
            role: role.into(),
            reason: reason.into(),
            detail: "restarted 3 times in 10 minutes".into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    )
}

fn cleared(seq: u64, target: u64, reason: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::AttentionCleared {
            target,
            reason: Some(reason.into()),
        },
    )
}

fn parked(seq: u64) -> Event {
    ev(
        seq,
        "user",
        EventKind::StudioParked {
            quiet_since_ms: None,
            reason: Some("manual".into()),
        },
    )
}

fn live(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(n, a)| (n.to_string(), a.to_string()))
        .collect()
}

fn start_for<'a>(actions: &'a [Action], role: &str) -> Option<&'a Start> {
    actions.iter().find_map(|a| match a {
        Action::Start(s) if s.role == role => Some(s),
        _ => None,
    })
}

fn attention_for<'a>(actions: &'a [Action], role: &str) -> Option<&'a str> {
    actions.iter().find_map(|a| match a {
        Action::Attention {
            role: r, detail, ..
        } if r == role => Some(detail.as_str()),
        _ => None,
    })
}

/// Three restarted closes and a pending request, with one open
/// `cannot resume` attention: the state every recovery test starts
/// from. The third restart's start is exactly the one the budget
/// holds, so no resume clears its request.
fn gated_state(extra: Vec<Event>) -> Vec<Event> {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    for (restart_seq, close, ts_ms) in [(4, 5, 100_000), (7, 8, 200_000)] {
        events.push(restart(restart_seq, "producer"));
        events.push(restarted_at(close, "producer", ts_ms));
        events.push(resumed(close + 1, "producer", "sess-p"));
    }
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 300_000));
    events.extend(extra);
    events
}

/// The gate auto-clears: once the oldest restarts leave the window
/// the pending request relaunches the role, and the open attention
/// clears `role live`.
#[test]
fn the_gate_clears_once_the_window_ages_out() {
    let mut events = gated_state(vec![attention(12, "producer", CANNOT_RESUME)]);
    let state = log(events.clone());
    let held = reconcile(STUDIO, &state, &live(&[]), 310_000);
    assert!(start_for(&held, "producer").is_none(), "{held:?}");

    // Ten minutes after the newest restart the budget is empty again.
    let expired = reconcile(STUDIO, &state, &live(&[]), 1_000_000);
    let start = start_for(&expired, "producer").expect("relaunched after the window");
    assert_eq!(start.resume.as_ref().map(|r| r.reason), Some(RESTARTED));

    // The start lands; the open attention clears `role live`.
    events.push(resumed(13, "producer", "sess-p"));
    let view = live(&[("bl-acme-shop-producer", "t13")]);
    let cleared = reconcile(STUDIO, &log(events), &view, 1_010_000);
    assert!(
        cleared.iter().any(|a| matches!(a,
            Action::ClearAttention { target: 12, reason } if reason == "role live")),
        "{cleared:?}"
    );
}

/// A gated role stays wanted: a `role.restart` request puts the role
/// in `wanted_roles` even in a parked studio, so parking does not
/// silently drop the relaunch the budget holds — the gate keeps its
/// `cannot resume` open and starts nothing. (`no longer wanted` is
/// therefore unreachable here; see the module comment.)
#[test]
fn a_restart_owed_role_stays_wanted_while_the_gate_holds_it() {
    let events = gated_state(vec![attention(12, "producer", CANNOT_RESUME), parked(13)]);
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 310_000);
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
    assert_eq!(
        attention_for(&actions, "producer"),
        Some("restarted 3 times in 10 minutes"),
        "{actions:?}"
    );
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, Action::ClearAttention { .. })),
        "the held attention stays open while the role is wanted: {actions:?}"
    );
}

/// Steady state: a closed role the budget holds keeps its open
/// `cannot resume` across ticks. The closed-role sweep still clears
/// the role's other stale attentions (here a permission prompt, left
/// over from the terminal that closed), but not the gate's, so the
/// pass neither clears the gate nor flaps it clear/re-raise.
#[test]
fn a_gated_closed_role_keeps_its_attention_open_across_ticks() {
    let mut events = gated_state(vec![
        attention(12, "producer", CANNOT_RESUME),
        attention(13, "producer", PERMISSION_PROMPT),
    ]);
    let tick = reconcile(STUDIO, &log(events.clone()), &live(&[]), 310_000);
    let clears: Vec<(u64, &str)> = tick
        .iter()
        .filter_map(|a| match a {
            Action::ClearAttention { target, reason } => Some((*target, reason.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        clears,
        [(13, "role closed")],
        "the stale permission prompt clears; the gate's stays: {tick:?}"
    );
    assert!(start_for(&tick, "producer").is_none(), "{tick:?}");

    // The clear lands; the next tick is steady and clears nothing.
    events.push(cleared(14, 13, "role closed"));
    let steady = reconcile(STUDIO, &log(events), &live(&[]), 320_000);
    assert!(
        !steady
            .iter()
            .any(|a| matches!(a, Action::ClearAttention { .. })),
        "a held role's attention must not flap clear: {steady:?}"
    );
    assert!(start_for(&steady, "producer").is_none(), "{steady:?}");
}

/// A plain close — not a restart — cancels the held request: the
/// reduced state drops `RoleState.restart`, the closed-role sweep
/// clears the gate's `cannot resume` with `role closed`, and the
/// wanted role relaunches normally with no resume.
#[test]
fn a_plain_close_cancels_the_held_restart_and_clears_role_closed() {
    let mut events = gated_state(vec![attention(12, "producer", CANNOT_RESUME)]);
    // Still gated: the open attention is not cleared yet.
    let held = reconcile(STUDIO, &log(events.clone()), &live(&[]), 310_000);
    assert!(
        !held
            .iter()
            .any(|a| matches!(a, Action::ClearAttention { .. })),
        "{held:?}"
    );

    // The person closes the role: the pending request goes with it, so
    // the closed-role sweep clears the gate's attention.
    events.push(closed(13, "producer", "no longer desired"));
    let state = log(events);
    assert!(state.roles["producer"].restart.is_none(), "{state:?}");
    let actions = reconcile(STUDIO, &state, &live(&[]), 320_000);
    assert!(
        actions.iter().any(|a| matches!(a,
            Action::ClearAttention { target: 12, reason } if reason == "role closed")),
        "{actions:?}"
    );
    let start = start_for(&actions, "producer").expect("relaunches normally");
    assert!(
        start.resume.is_none(),
        "a cancelled restart resumes nothing: {start:?}"
    );
}
