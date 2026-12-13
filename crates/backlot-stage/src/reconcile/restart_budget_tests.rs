//! A `role.restart` budget, per `(studio, role)`: three explicit
//! `role.closed(restarted)` inside ten minutes withhold the relaunch
//! and raise one `cannot resume` attention until the window ages out.
//! Only `restarted` closes count — ordinary releases, replans and
//! crash recoveries never feed the budget.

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
/// session, carrying the request's reason (which clears it), exactly
/// as the stage records it.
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

/// A producer restarted twice inside ten minutes still relaunches;
/// the third one withholds the start and raises `cannot resume` with
/// the count.
#[test]
fn the_third_restart_in_ten_minutes_withholds_the_relaunch() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 400_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 500_000));
    let actions = reconcile(STUDIO, &log(events.clone()), &live(&[]), 550_000);
    assert!(
        start_for(&actions, "producer").is_some(),
        "two restarts inside the window still relaunch: {actions:?}"
    );

    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 600_000));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 650_000);
    assert!(
        start_for(&actions, "producer").is_none(),
        "a spent restart budget withholds the start: {actions:?}"
    );
    assert_eq!(
        attention_for(&actions, "producer"),
        Some("restarted 3 times in 10 minutes"),
        "{actions:?}"
    );
}

/// A restart older than the window does not count: two recent ones
/// and an old third still relaunch.
#[test]
fn a_restart_outside_the_window_does_not_count() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 1_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 650_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 660_000));
    // Only the last two restarts are inside ten minutes of now.
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 700_000);
    let start = start_for(&actions, "producer").expect("still relaunched");
    assert_eq!(start.resume.as_ref().map(|r| r.reason), Some(RESTARTED));
    assert!(attention_for(&actions, "producer").is_none(), "{actions:?}");
}

/// The restart times replay from the ledger into `RoleState`, so a
/// freshly reduced state — a simulated stage restart — still holds
/// the same role shut.
#[test]
fn the_restart_history_replays_from_the_ledger() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 100_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 200_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 300_000));
    let state = log(events.clone());
    assert_eq!(
        state.roles["producer"].restarts,
        [100_000, 200_000, 300_000]
    );
    // A stage restart replays the same log into a new state; the gate
    // reads the rebuilt history, not an in-memory count.
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 310_000);
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
    assert_eq!(
        attention_for(&actions, "producer"),
        Some("restarted 3 times in 10 minutes"),
        "{actions:?}"
    );
}

/// The gate auto-clears: once the oldest restarts leave the window
/// the pending request relaunches the role, and the open attention
/// clears `role live`.
#[test]
fn the_gate_clears_once_the_window_ages_out() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 100_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 200_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 300_000));
    events.push(attention(12, "producer", CANNOT_RESUME));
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
/// `cannot resume` open and starts nothing.
#[test]
fn a_restart_owed_role_stays_wanted_while_the_gate_holds_it() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 100_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 200_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 300_000));
    events.push(attention(12, "producer", CANNOT_RESUME));
    events.push(parked(13));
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

/// Closes that are not restarts — replan, consult, recovered, an
/// ordinary release — never feed the budget and never hold a start.
#[test]
fn a_close_that_is_not_a_restart_never_counts() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(closed(4, "producer", "replan"));
    events.push(closed(5, "producer", "consult"));
    events.push(closed(6, "producer", "recovered"));
    events.push(closed(7, "producer", "no longer desired"));
    let state = log(events);
    assert!(state.roles["producer"].restarts.is_empty(), "{state:?}");
    let actions = reconcile(STUDIO, &state, &live(&[]), 310_000);
    assert!(start_for(&actions, "producer").is_some(), "{actions:?}");
    assert!(attention_for(&actions, "producer").is_none(), "{actions:?}");
}

/// The gate withholds the relaunch, not the stop: a live role a
/// restart names is still stopped with reason `restarted`, and the
/// next pass — now closed with the spent budget — raises the
/// attention instead of the start.
#[test]
fn the_live_stop_still_happens_when_the_budget_is_spent() {
    let mut events = studio();
    events.push(started(3, "producer", "sess-p"));
    events.push(restart(4, "producer"));
    events.push(restarted_at(5, "producer", 100_000));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart(7, "producer"));
    events.push(restarted_at(8, "producer", 200_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart(10, "producer"));
    events.push(restarted_at(11, "producer", 300_000));
    events.push(resumed(12, "producer", "sess-p"));
    events.push(restart(13, "producer"));
    let state = log(events.clone());
    let view = live(&[("bl-acme-shop-producer", "t12")]);
    let actions = reconcile(STUDIO, &state, &view, 310_000);
    assert!(
        actions.iter().any(|a| matches!(a,
            Action::Stop { role, close, reason, .. }
            if role == "producer" && *close && reason == RESTARTED)),
        "the deliberate stop is not gated: {actions:?}"
    );
    assert!(attention_for(&actions, "producer").is_none(), "{actions:?}");

    events.push(restarted_at(14, "producer", 320_000));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 330_000);
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
    // The detail names every restart the window holds — the fourth
    // one the stop just added.
    assert_eq!(
        attention_for(&actions, "producer"),
        Some("restarted 4 times in 10 minutes"),
        "{actions:?}"
    );
}
