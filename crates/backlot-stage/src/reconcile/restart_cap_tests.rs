//! The restart guard (#465 item 2): one role restarted
//! `recover::RESTART_MAX` times inside the window is held back with
//! exactly one `restart capped` attention instead of a close-and-
//! resume pair every tick. The first deliberate restart still lands,
//! a below-cap run is unchanged, the deferred request lands once an
//! older restart leaves the window, and a recast to a new identity is
//! never held.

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

fn started(seq: u64, role: &str, sess: Option<&str>) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-{STUDIO}-{role}")),
            actor: Some(actor("a")),
            session_id: sess.map(String::from),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn resumed(seq: u64, role: &str, sess: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleResumed {
            role: role.into(),
            terminal: Some(format!("bl-{STUDIO}-{role}")),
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

/// A `role.restart` at an exact time — the guard reads `ts_ms`, so a
/// request's place in the window is a test input, not its seq.
fn restart_at(seq: u64, role: &str, fresh: bool, ts_ms: u64) -> Event {
    let mut e = ev(
        seq,
        "user",
        EventKind::RoleRestart {
            role: role.into(),
            fresh,
            reason: None,
        },
    );
    e.ts_ms = ts_ms;
    e
}

fn lost(seq: u64, role: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::RoleLost {
            role: role.into(),
            reason: None,
        },
    )
}

fn attention(seq: u64, role: &str, reason: &str, detail: &str) -> Event {
    ev(
        seq,
        "stage",
        EventKind::AttentionRaised {
            role: role.into(),
            reason: reason.into(),
            detail: detail.into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    )
}

fn newer(tag: &str) -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: format!("new-{tag}"),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn recast(seq: u64, role: &str) -> Event {
    ev(
        seq,
        "user",
        EventKind::RoleRecast {
            role: role.into(),
            actor: newer("d"),
            reason: Some("stuck".into()),
            card: None,
        },
    )
}

fn live(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(n, a)| (n.to_string(), a.to_string()))
        .collect()
}

fn stops(actions: &[Action]) -> Vec<(&str, &str, bool, &str)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Stop {
                role,
                terminal,
                close,
                reason,
                ..
            } => Some((role.as_str(), terminal.as_str(), *close, reason.as_str())),
            _ => None,
        })
        .collect()
}

fn start_for<'a>(actions: &'a [Action], role: &str) -> Option<&'a Start> {
    actions.iter().find_map(|a| match a {
        Action::Start(s) if s.role == role => Some(s),
        _ => None,
    })
}

fn capped_for<'a>(actions: &'a [Action], role: &str) -> Vec<&'a str> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Attention {
                role: r,
                reason,
                detail,
            } if r == role && reason == RESTART_CAPPED => Some(detail.as_str()),
            _ => None,
        })
        .collect()
}

/// Two completed restart cycles and a third pending request inside
/// the window: the role stays live, the request stays owed, and one
/// `restart capped` replaces the close-and-resume pair. Before the
/// cap this test saw a `restarted` stop and no attention.
#[test]
fn the_third_restart_in_the_window_waits_with_one_attention() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 30_000));
    let state = log(events);
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        30_000,
    );
    assert_eq!(
        capped_for(&actions, "producer"),
        ["restarted 3 times in 10 minutes"],
        "{actions:?}"
    );
    assert!(
        stops(&actions).is_empty(),
        "the capped role stays live: {actions:?}"
    );
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
    assert!(
        !actions.iter().any(|a| matches!(a, Action::Lost { .. })),
        "{actions:?}"
    );
}

/// The raised attention is the only one: exec dedups one open
/// attention per role and reason, so a second tick adds no stop, no
/// start and no new ledger event.
#[test]
fn the_capped_attention_is_the_only_one() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 30_000));
    events.push(attention(
        11,
        "producer",
        RESTART_CAPPED,
        "restarted 3 times in 10 minutes",
    ));
    let state = log(events);
    assert!(
        crate::act::attention_open(&state, "producer", RESTART_CAPPED),
        "the raised attention is open"
    );
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        30_000,
    );
    assert_eq!(capped_for(&actions, "producer").len(), 1, "{actions:?}");
    assert!(stops(&actions).is_empty(), "{actions:?}");
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
}

/// The first deliberate restart is never blocked: one request inside
/// the window still stops the role on purpose and starts it again.
#[test]
fn the_first_restart_still_goes() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    let state = log(events);
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        10_000,
    );
    assert_eq!(
        stops(&actions),
        [("producer", "bl-acme-shop-producer", true, RESTARTED)]
    );
    assert!(capped_for(&actions, "producer").is_empty(), "{actions:?}");
}

/// A below-cap run reads exactly as before: the second request inside
/// the window still stops and starts the role.
#[test]
fn two_restarts_inside_the_window_still_go() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    let state = log(events);
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        20_000,
    );
    assert_eq!(
        stops(&actions),
        [("producer", "bl-acme-shop-producer", true, RESTARTED)]
    );
    assert!(capped_for(&actions, "producer").is_empty(), "{actions:?}");
}

/// The cap is a rolling window, not a drop: a request deferred at the
/// guard lands once the oldest restart leaves the ten minutes.
#[test]
fn a_deferred_restart_lands_after_the_window_slides() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 1_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 2_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 3_000));
    let state = log(events);
    // Three requests inside the window: the pending one is held.
    let held = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        3_000,
    );
    assert!(stops(&held).is_empty(), "{held:?}");
    assert_eq!(capped_for(&held, "producer").len(), 1, "{held:?}");
    // Ten minutes later the oldest leaves the window; the pending
    // request is carried out, so the deferral was never a drop.
    let go = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        recover::RESTART_WINDOW_MS + 3_000,
    );
    assert_eq!(
        stops(&go),
        [("producer", "bl-acme-shop-producer", true, RESTARTED)],
        "{go:?}"
    );
    assert!(capped_for(&go, "producer").is_empty(), "{go:?}");
}

/// A lost role's restart waits at the cap too: the pending request
/// stays owed and one attention says why, with no start.
#[test]
fn a_lost_restart_at_the_cap_waits() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(lost(7, "producer"));
    events.push(restart_at(8, "producer", false, 20_000));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(lost(10, "producer"));
    events.push(restart_at(11, "producer", false, 30_000));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 30_000);
    assert_eq!(
        capped_for(&actions, "producer"),
        ["restarted 3 times in 10 minutes"],
        "{actions:?}"
    );
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
}

/// A recast to a new identity is the way out: the cap never holds a
/// recast back, and the fresh start belongs to the new person.
#[test]
fn a_recast_identity_still_bypasses_the_cap() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 30_000));
    events.push(recast(11, "producer"));
    let state = log(events);
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        30_000,
    );
    assert_eq!(
        stops(&actions),
        [("producer", "bl-acme-shop-producer", true, "recast")],
        "a recast is never held at the cap: {actions:?}"
    );
    assert!(capped_for(&actions, "producer").is_empty(), "{actions:?}");

    // The recast's close lands; the new identity starts fresh.
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 30_000));
    events.push(recast(11, "producer"));
    events.push(closed(12, "producer", "recast"));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 30_000);
    let start = start_for(&actions, "producer").expect("the recast starts");
    assert_eq!(start.actor, newer("d"));
    assert!(start.resume.is_none(), "a recast never resumes: {start:?}");
}

/// A gone terminal is still a loss at the cap: the guard never
/// hides a vanished terminal behind the held request.
#[test]
fn a_capped_restart_still_records_a_gone_terminal() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(restart_at(7, "producer", false, 20_000));
    events.push(closed(8, "producer", RESTARTED));
    events.push(resumed(9, "producer", "sess-p"));
    events.push(restart_at(10, "producer", false, 30_000));
    let actions = reconcile(STUDIO, &log(events), &live(&[]), 30_000);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, Action::Lost { role, .. } if role == "producer")),
        "{actions:?}"
    );
    assert_eq!(capped_for(&actions, "producer").len(), 1, "{actions:?}");
}

/// The cap's attention clears once the request it held back is gone.
#[test]
fn the_capped_attention_clears_when_the_request_is_done() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    events.push(attention(
        7,
        "producer",
        RESTART_CAPPED,
        "restarted 1 times in 10 minutes",
    ));
    let state = log(events);
    let actions = reconcile(
        STUDIO,
        &state,
        &live(&[("bl-acme-shop-producer", "t1")]),
        10_000,
    );
    let cleared: Vec<&Action> = actions
        .iter()
        .filter(|a| matches!(a, Action::ClearAttention { .. }))
        .collect();
    assert_eq!(
        cleared,
        [&Action::ClearAttention {
            target: 7,
            reason: "restart done".into(),
        }],
        "{actions:?}"
    );
    assert!(start_for(&actions, "producer").is_none(), "{actions:?}");
    assert!(stops(&actions).is_empty(), "{actions:?}");
}

/// An old ledger replays to the same state it always derived — the
/// guard only reads the `role.restart` list the reducer already kept,
/// and no event kind or wire field changed (AC-11). A ledger written
/// before `v` was stamped parses with the schema default.
#[test]
fn an_old_ledger_replays_the_same_restart_history() {
    let mut events = studio();
    events.push(started(3, "producer", Some("sess-p")));
    events.push(restart_at(4, "producer", false, 10_000));
    events.push(closed(5, "producer", RESTARTED));
    events.push(resumed(6, "producer", "sess-p"));
    let before = log(events.clone());
    // The wire shape an old ledger wrote: no `v` field at all.
    let parsed: Vec<Event> = events
        .iter()
        .map(|e| {
            let mut v = serde_json::to_value(e).expect("serialize");
            v.as_object_mut().expect("event object").remove("v");
            serde_json::from_value(v).expect("an old ledger parses")
        })
        .collect();
    let after = log(parsed);
    assert_eq!(after, before, "an old ledger derives the same state");
    assert_eq!(after.restarts.len(), 1, "the restart history survives");
    assert_eq!(after.restarts[0].role, "producer");
    assert_eq!(after.restarts[0].ts_ms, 10_000);
    assert!(after.roles["producer"].restart.is_none());
    assert_eq!(
        after.roles["producer"].session_id.as_deref(),
        Some("sess-p")
    );
}
