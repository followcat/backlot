//! The finish sweep: `studio.finished` releases every role, and the
//! stop path kills its terminal — but a `terminal.rm` the core refused
//! while the kill was still landing leaves a `finished` record behind,
//! and every client keeps drawing its dead pane until someone closes
//! it by hand. The record is the stage's to remove. Only records
//! carrying this studio's `backlot.studio` label move; a shell is the
//! user's own, and a record already gone is clean.

use std::collections::BTreeMap;

use backlot_model::event::*;
use backlot_model::state::*;
use backlot_model::testkit::*;

use super::*;

const STUDIO: &str = "acme-shop";
/// The clock these tests hand the resume guard.
const NOW: u64 = 0;

fn log(events: Vec<Event>) -> StudioState {
    replay(&events)
}

fn started(role: &str, terminal: &str, session: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(terminal.into()),
        actor: Some(actor("a")),
        session_id: Some(session.into()),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

/// Studio, one cast task and its actor started on `t7` — an active
/// studio whose actor is still wanted.
fn active_actor_log() -> Vec<Event> {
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
        ev(3, "director", task_created("t1", "feature", 1)),
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "stage", started("actor-t1-c1", "t7", "sess-1")),
    ]
}

/// The cast is dispatched but no `role.started` has landed yet — the
/// launching role is wanted, so its tombstone must wait for a replacement.
fn cast_only_log() -> Vec<Event> {
    active_actor_log().into_iter().take(4).collect()
}

/// An active studio whose actor was deliberately closed.
fn closed_actor_log() -> Vec<Event> {
    let mut events = active_actor_log();
    events.extend([
        ev(
            6,
            "director",
            task_state("t1", TaskStateChange::Abandoned, "cut"),
        ),
        ev(
            7,
            "stage",
            EventKind::RoleClosed {
                role: "actor-t1-c1".into(),
                reason: Some("no longer desired".into()),
            },
        ),
    ]);
    events
}

/// Studio, one cast task, its actor started and closed, then finished
/// — the state a `studio finish` leaves behind.
fn finished_log() -> Vec<Event> {
    let mut events = closed_actor_log();
    events.push(ev(
        8,
        "producer",
        EventKind::StudioFinished {
            reason: "accepted".into(),
        },
    ));
    events
}

/// The actor was lost and its replacement started on `t98` while the
/// old `t7` record finished — the ledger half of a restart or recast.
fn replaced_actor_log() -> Vec<Event> {
    let mut events = active_actor_log();
    events.extend([
        ev(
            6,
            "stage",
            EventKind::RoleLost {
                role: "actor-t1-c1".into(),
                reason: Some("terminal gone".into()),
            },
        ),
        ev(7, "stage", started("actor-t1-c1", "t98", "sess-2")),
    ]);
    events
}

/// A terminal record as the inventory reports it: labels it launched
/// with, no distinction here between the live and finished vectors.
fn term(name: &str, address: &str, labels: &[(&str, &str)]) -> LiveTerminal {
    LiveTerminal {
        name: name.into(),
        address: address.into(),
        labels: labels
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
        ..Default::default()
    }
}

fn owned_role(name: &str, address: &str, role: &str) -> LiveTerminal {
    term(
        name,
        address,
        &[("backlot.studio", STUDIO), ("backlot.role", role)],
    )
}

fn sweep(
    studio: &str,
    state: &StudioState,
    live: &[LiveTerminal],
    finished: &[LiveTerminal],
) -> Vec<Action> {
    finish_sweep(studio, state, live, finished, NOW)
}

fn removed(actions: &[Action]) -> Vec<(&str, &str)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::RemoveFinished { terminal, address } => {
                Some((terminal.as_str(), address.as_str()))
            }
            _ => None,
        })
        .collect()
}

/// A finished studio's leftover records are removed: the actor's tab
/// and pane leave every client's layout without a click.
#[test]
fn a_finished_studio_removes_its_own_records() {
    let state = log(finished_log());
    let dead = [
        term(
            "bl-acme-shop-t1",
            "t7",
            &[
                ("backlot.studio", STUDIO),
                ("backlot.role", "actor-t1-c1"),
                ("herdr.tab", "actor-a t1"),
            ],
        ),
        term(
            "bl-acme-shop-producer",
            "t2",
            &[("backlot.studio", STUDIO), ("backlot.role", "producer")],
        ),
    ];
    let actions = sweep(STUDIO, &state, &[], &dead);
    assert_eq!(
        removed(&actions),
        [("bl-acme-shop-t1", "t7"), ("bl-acme-shop-producer", "t2")]
    );
}

/// An active studio never removes a wanted role's unreplaced record:
/// an unexpected exit is `role.lost` first, and the tombstone leaves
/// only after the replacement exists.
#[test]
fn an_unreplaced_wanted_tombstone_stays() {
    let state = log(active_actor_log());
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert!(sweep(STUDIO, &state, &[], &dead).is_empty());
}

/// A paused task keeps its live role wanted, so its unreplaced
/// tombstone is no different from any other active role's.
#[test]
fn a_paused_roles_unreplaced_tombstone_stays() {
    let mut events = active_actor_log();
    events.push(ev(
        6,
        "user",
        task_state("t1", TaskStateChange::Paused, "hold"),
    ));
    let state = log(events);
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert!(sweep(STUDIO, &state, &[], &dead).is_empty());
}

/// A desired role whose start is still landing is never swept before
/// its replacement can appear.
#[test]
fn a_launching_wanted_roles_tombstone_stays() {
    let state = log(cast_only_log());
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert!(sweep(STUDIO, &state, &[], &dead).is_empty());
}

/// A live terminal under the same name at a new address is already
/// the replacement, even before the ledger catch-up is visible.
#[test]
fn a_tombstone_replaced_by_a_live_same_name_terminal_leaves() {
    let state = log(active_actor_log());
    let live = [owned_role("bl-acme-shop-t1", "t98", "actor-t1-c1")];
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &live, &dead)),
        [("bl-acme-shop-t1", "t7")]
    );
}

/// A restarted role's ledger terminal moving to the replacement also
/// retires the old record — the live vector need not carry it first.
#[test]
fn a_tombstone_replaced_in_the_ledger_leaves() {
    let state = log(replaced_actor_log());
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &[], &dead)),
        [("bl-acme-shop-t1", "t7")]
    );
}

/// A deliberately closed role is done in an active studio too: its
/// session stays in the ledger for reopen, while its dead pane leaves.
#[test]
fn a_closed_roles_tombstone_leaves() {
    let state = log(closed_actor_log());
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &[], &dead)),
        [("bl-acme-shop-t1", "t7")]
    );
}

/// Without a role label, the terminal's recorded address still ties
/// the tombstone to its closed role.
#[test]
fn a_closed_role_without_a_role_label_leaves_by_address() {
    let state = log(closed_actor_log());
    let dead = [term("bl-acme-shop-t1", "t7", &[("backlot.studio", STUDIO)])];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &[], &dead)),
        [("bl-acme-shop-t1", "t7")]
    );
}

/// A studio-owned finished record no ledger state or desired role
/// explains is stale by definition.
#[test]
fn an_unwanted_unknown_roles_tombstone_leaves() {
    let state = log(active_actor_log());
    let dead = [owned_role("bl-acme-shop-t9", "t97", "actor-t9-c1")];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &[], &dead)),
        [("bl-acme-shop-t9", "t97")]
    );
}

/// Ownership is the label, never the name: another studio's record,
/// a stranger's, and the studio's own shell are all untouched.
#[test]
fn another_studios_and_the_users_own_records_stay() {
    let state = log(finished_log());
    let dead = [
        term(
            "bl-acme-shop-t1",
            "t7",
            &[
                ("backlot.studio", "other-shop"),
                ("backlot.role", "actor-t1-c1"),
            ],
        ),
        term("bl-acme-shop-t2", "t8", &[]),
        term(
            "bl-acme-shop-sh1",
            "t9",
            &[("backlot.studio", STUDIO), ("backlot.shell", "1")],
        ),
        term("vim", "t10", &[("herdr.tab", "notes")]),
    ];
    assert!(sweep(STUDIO, &state, &[], &dead).is_empty());
}

/// Active-studio sweeps use the same ownership boundary: shells,
/// plain terminals, other studios, Hollywood's grace tombstones and
/// same-name live records owned elsewhere are never evidence or targets.
#[test]
fn active_sweep_preserves_unowned_records_and_grace_tombstones() {
    let state = log(active_actor_log());
    let live = [term(
        "bl-acme-shop-t1",
        "t98",
        &[
            ("backlot.studio", "other-shop"),
            ("backlot.role", "actor-t1-c1"),
        ],
    )];
    let dead = [
        owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1"),
        term(
            "bl-acme-shop-sh1",
            "t9",
            &[("backlot.studio", STUDIO), ("backlot.shell", "1")],
        ),
        term(
            "bl-hollywood",
            "t10",
            &[
                ("backlot.role", "hollywood-previous"),
                ("backlot.previous_until_ms", "99999999"),
            ],
        ),
        term("vim", "t11", &[("herdr.tab", "notes")]),
    ];
    assert!(sweep(STUDIO, &state, &live, &dead).is_empty());
}

/// The cleanup removes the record, not the studio: the panel still
/// lists it as finished, and a person reopened from it comes back
/// into the recorded session — the reopen then re-creates whatever
/// terminal it needs.
#[test]
fn the_studio_stays_listed_and_still_reopens() {
    let state = log(finished_log());
    let body = backlot_model::summary::summary(
        &[(STUDIO.to_string(), state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        0,
    );
    assert_eq!(body.studios[0].state, "finished");
    assert_eq!(body.studios[0].id, STUDIO);

    let mut events = finished_log();
    events.push(ev(
        9,
        "user",
        EventKind::RoleReopen {
            role: "actor-t1-c1".into(),
        },
    ));
    let state = log(events);
    let actions = reconcile(STUDIO, &state, &BTreeMap::new(), NOW);
    let start = actions
        .iter()
        .find_map(|a| match a {
            Action::Start(s) if s.role == "actor-t1-c1" => Some(s),
            _ => None,
        })
        .expect("a reopened person is desired");
    assert_eq!(
        start
            .resume
            .as_ref()
            .map(|r| (r.session.as_str(), r.reason)),
        Some(("sess-1", REOPENED))
    );

    // The old record still goes: the reopen launches a fresh terminal
    // under the same name.
    let dead = [owned_role("bl-acme-shop-t1", "t7", "actor-t1-c1")];
    assert_eq!(
        removed(&sweep(STUDIO, &state, &[], &dead)),
        [("bl-acme-shop-t1", "t7")]
    );
}
