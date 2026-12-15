//! Summary document tests: shape, caps, closed roles staying listed
//! and the finished-studio drop-off.

use std::collections::BTreeMap;

use crate::event::{ActorIdentity, Event, EventKind, Priority, Verdict};
use crate::state::{StudioState, replay};
use crate::summary::*;
use crate::testkit::*;

fn started(role: &str, terminal: &str, tag: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: Some(terminal.into()),
        actor: Some(actor(tag)),
        session_id: Some(format!("sess-{role}")),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

fn closed(role: &str) -> EventKind {
    EventKind::RoleClosed {
        role: role.into(),
        reason: Some("no longer desired".into()),
    }
}

fn live_view() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("t1".into(), "writing the plan".into()),
        ("t2".into(), "reading the repo".into()),
    ])
}

/// S9f: a live role whose last hook signal was a StopFailure
/// carries its error in `failed`; a closed role drops it, like
/// `work`.
#[test]
fn a_stop_failed_role_carries_its_error() {
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("stage", started("director", "t2", "dir")),
            ("stage", closed("director")),
        ],
    );
    let failed = BTreeMap::from([
        (
            ("acme-shop".to_string(), "producer".to_string()),
            "rate_limit".to_string(),
        ),
        (
            ("acme-shop".to_string(), "director".to_string()),
            "overloaded".to_string(),
        ),
    ]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &live_view(),
        &BTreeMap::new(),
        &failed,
        &BTreeMap::new(),
        42,
    );
    let roles = &s.studios[0].roles;
    let producer = roles.iter().find(|r| r.role == "producer").unwrap();
    assert_eq!(producer.failed.as_deref(), Some("rate_limit"));
    let director = roles.iter().find(|r| r.role == "director").unwrap();
    assert_eq!(director.failed, None, "a closed role shows nothing");
}

/// The document carries the schema and per-studio fields.
#[test]
fn summary_shape_and_live_doing() {
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("stage", started("director", "t2", "dir")),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &live_view(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        42,
    );
    assert_eq!(s.schema, SUMMARY_SCHEMA);
    assert_eq!(s.updated_ms, 42);
    assert_eq!(s.studios.len(), 1);
    let st = &s.studios[0];
    assert_eq!(st.id, "acme-shop");
    assert_eq!(st.title, "acme-shop");
    assert_eq!(st.state, "live");
    assert_eq!(st.requirement_version, 1);
    assert_eq!(st.open_reviews, 0);
    assert_eq!(st.waiting, 0);
    assert_eq!(st.roles.len(), 3);
    let p = st.roles.iter().find(|r| r.role == "producer").unwrap();
    assert_eq!(p.state, "live");
    assert_eq!(p.terminal.as_deref(), Some("t1"));
    assert_eq!(p.runner.as_deref(), Some("runner-prod"));
    assert_eq!(p.model.as_deref(), Some("model-prod"));
    assert_eq!(p.effort.as_deref(), Some("high"));
    assert_eq!(p.doing.as_deref(), Some("writing the plan"));
    assert_eq!(p.running, None);
}

/// A closed role stays listed, with no `doing`, keeping actor and
/// name — and its session id never reaches the document.
#[test]
fn a_closed_role_stays_listed_without_doing() {
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("stage", started("writer", "t9", "wri")),
            ("stage", closed("writer")),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let w = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "writer")
        .unwrap();
    assert_eq!(w.state, "closed");
    assert_eq!(w.doing, None);
    assert_eq!(w.running, None);
    assert_eq!(w.model.as_deref(), Some("model-wri"));
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("sess-writer"), "{json}");
    assert!(!json.contains("session"), "{json}");
}

/// An actor role names its candidate and falls back to the task as
/// `doing` when the terminal reports nothing.
#[test]
fn an_actor_names_its_candidate_and_task() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let state = state_with(&base, vec![("stage", started("actor-t1-c1", "t7", "a"))]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let a = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert_eq!(a.name, "actor-a");
    assert_eq!(a.doing.as_deref(), Some("task t1"));
}

/// A `permission prompt` the director may not answer — flagged
/// `needs_user`, or any prompt on a role that is not an actor — is
/// marked as the user's on the role's `attention` line (S9b); an
/// ordinary actor prompt keeps the plain reason.
#[test]
fn a_user_owned_prompt_marks_the_attention_line() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let flag = |role: &str, needs_user: bool| {
        (
            "stage",
            EventKind::AttentionRaised {
                role: role.into(),
                reason: crate::event::PERMISSION_PROMPT.into(),
                detail: String::new(),
                needs_user,
                account: None,
                reset_at_ms: None,
            },
        )
    };
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            ("stage", started("writer", "t8", "w")),
            flag("actor-t1-c1", true),
            flag("writer", false),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let role = |name: &str| s.studios[0].roles.iter().find(|r| r.role == name).unwrap();
    assert_eq!(
        role("actor-t1-c1").attention.as_deref(),
        Some("permission prompt — needs the user")
    );
    assert_eq!(
        role("writer").attention.as_deref(),
        Some("permission prompt — needs the user")
    );
    // Unflagged on an actor: the plain reason — the director's.
    let state = state_with(
        &base_events()
            .into_iter()
            .chain([ev(4, "director", cast("t1", "actor-a", "a"))])
            .collect::<Vec<_>>(),
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            flag("actor-t1-c1", false),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let a = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert_eq!(a.attention.as_deref(), Some("permission prompt"));
}

/// An actor whose task `is_behind` the current requirement says so
/// on its `doing` line — the panel draws it verbatim.
#[test]
fn a_behind_actor_marks_its_doing_line() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            (
                "producer",
                EventKind::ReqVersion {
                    version: 2,
                    file: "req/v2.md".into(),
                    summary: "new".into(),
                },
            ),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let a = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert_eq!(a.doing.as_deref(), Some("task t1 · behind v2"));
}

/// Open reviews count delivered tasks; waiting counts open attention.
#[test]
fn counters_follow_the_ledger() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let state = state_with(
        &base,
        vec![
            ("actor", delivered("t1", 1, "a", 1)),
            (
                "stage",
                EventKind::AttentionRaised {
                    role: "actor-t1-c1".into(),
                    reason: "permission".into(),
                    detail: "wants to write".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios[0].open_reviews, 1);
    assert_eq!(s.studios[0].waiting, 1);
}

/// The studio's `next` names the first owed step — label and owner —
/// and stays `None` while the ledger owes nothing (S9a). It also
/// keeps out of `same_as` churn: the text holds no clock.
#[test]
fn the_first_owed_step_names_label_and_owner() {
    // base_events leaves t1 created and uncast — the director's step.
    let state = state_with(&base_events(), vec![]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios[0].next.as_deref(), Some("cast t1 — director"));

    // Publish both plan documents and the owed step is the
    // producer's dispatch — on its own the only step in this ledger.
    let mut events = vec![
        ev(1, "user", studio_kind()),
        ev(
            2,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        ev(
            3,
            "producer",
            EventKind::MessageQueued {
                to: "writer".into(),
                file: None,
                purpose: Some("plan".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        ev(
            4,
            "writer",
            EventKind::PlanPublished {
                plan_kind: crate::event::PlanKind::Plan,
                file: "plan/4-plan.md".into(),
                requirement_version: 1,
            },
        ),
        ev(
            5,
            "writer",
            EventKind::PlanPublished {
                plan_kind: crate::event::PlanKind::Acceptance,
                file: "plan/5-acc.md".into(),
                requirement_version: 1,
            },
        ),
    ];
    let s = summary(
        &[("acme-shop".into(), state_with(&events, vec![]))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios[0].next.as_deref(), Some("dispatch — producer"));

    // A finished studio owes nothing: `next` never serializes.
    events.push(ev(
        6,
        "user",
        EventKind::StudioFinished {
            reason: "done".into(),
        },
    ));
    let s = summary(
        &[("acme-shop".into(), state_with(&events, vec![]))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios[0].next, None);
    let json = serde_json::to_string(&s.studios[0]).unwrap();
    assert!(!json.contains("\"next\""), "{json}");
}

/// `n` casts on t1, each started then closed: `actor-t1-c1..cN` all
/// end up recorded closed people. Appends to `events` in seq order.
fn closed_actors(events: &mut Vec<Event>, tag: &str, n: usize) {
    let mut seq = events.len() as u64;
    for i in 1..=n {
        let role = format!("actor-t1-c{i}");
        seq += 1;
        events.push(ev(
            seq,
            "director",
            cast("t1", &format!("{tag}-cand-{i}"), "a"),
        ));
        seq += 1;
        events.push(ev(seq, "stage", started(&role, "t9", "a")));
        seq += 1;
        events.push(ev(seq, "stage", closed(&role)));
    }
}

/// `can_answer_prompt` follows the runner's caps: false for a runner
/// with no approval key (opencode, cline, agy), true for cmd and
/// claude. A document an older stage wrote has no field and reads
/// `true`.
#[test]
fn can_answer_prompt_follows_the_runner_caps() {
    let state_for = |runner: &str| {
        state_with(
            &base_events(),
            vec![(
                "stage",
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some("t1".into()),
                    actor: Some(ActorIdentity {
                        runner: runner.into(),
                        runner_version: None,
                        model: "m".into(),
                        effort: Some("high".into()),
                        permission_profile: "standard".into(),
                    }),
                    session_id: Some("s1".into()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            )],
        )
    };
    let answers = |runner: &str| {
        let s = summary(
            &[("acme-shop".into(), state_for(runner))],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            1,
        );
        s.studios[0]
            .roles
            .iter()
            .find(|r| r.role == "producer")
            .unwrap()
            .can_answer_prompt
    };
    for runner in ["opencode", "cline", "agy"] {
        assert!(!answers(runner), "{runner} cannot answer");
    }
    for runner in ["cmd", "claude"] {
        assert!(answers(runner), "{runner} can answer");
    }

    // An old document without the field reads `true`.
    let role: RoleSummary = serde_json::from_value(serde_json::json!({
        "role": "producer", "name": "producer", "state": "live"
    }))
    .unwrap();
    assert!(role.can_answer_prompt, "a legacy document keeps y/d");
    // And `false` round-trips through serde.
    let mut off = role.clone();
    off.can_answer_prompt = false;
    let back: RoleSummary = serde_json::from_value(serde_json::to_value(&off).unwrap()).unwrap();
    assert!(!back.can_answer_prompt);
}

/// Fixed roles lead the panel list and every recorded person is in
/// it — forty closed actors do not push the producer out.
#[test]
fn fixed_roles_come_first_and_every_role_is_listed() {
    let mut events = base_events();
    let mut seq = events.len() as u64;
    for kind in [
        started("producer", "t1", "prod"),
        started("director", "t2", "dir"),
    ] {
        seq += 1;
        events.push(ev(seq, "stage", kind));
    }
    closed_actors(&mut events, "many", 40);
    let state = replay(&events);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let roles = &s.studios[0].roles;
    assert_eq!(roles.len(), 43, "{roles:?}");
    assert_eq!(roles[0].role, "producer");
    assert_eq!(roles[1].role, "director");
    assert_eq!(roles[2].role, "writer");
    assert_eq!(roles[2].state, "standby");
    assert!(roles[3].role.starts_with("actor-"), "{roles:?}");
    for i in 1..=40 {
        let role = format!("actor-t1-c{i}");
        assert!(roles.iter().any(|r| r.role == role), "missing {role}");
    }
}

/// Over the size target, finished studios drop; a live studio stays
/// — and stays even when it alone is over the target.
#[test]
fn finished_studios_drop_for_size_but_live_stay() {
    let big_finished = |tag: &str| {
        let mut events = base_events();
        closed_actors(&mut events, tag, 80);
        let seq = events.len() as u64 + 1;
        events.push(ev(
            seq,
            "director",
            EventKind::TaskState {
                task: "t1".into(),
                state: crate::event::TaskStateChange::Abandoned,
                reason: "done".into(),
            },
        ));
        replay(&events)
    };
    let mut studios = vec![("live-0".to_string(), base_state())];
    for i in 0..6 {
        studios.push((format!("done-{i}"), big_finished(&format!("d{i}"))));
    }
    let total = studios.len();
    let s = summary(
        &studios,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert!(s.studios.iter().any(|st| st.id == "live-0"), "{s:?}");
    assert!(s.studios.len() < total, "{}", s.studios.len());
    assert!(
        serde_json::to_vec(&s.studios).unwrap().len() <= 60_000,
        "{}",
        serde_json::to_vec(&s.studios).unwrap().len()
    );

    // One live studio far over the target is written anyway.
    let mut events = base_events();
    closed_actors(&mut events, "huge", 350);
    let s = summary(
        &[("big-live".into(), replay(&events))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios.len(), 1);
    assert_eq!(s.studios[0].id, "big-live");
    assert_eq!(s.studios[0].roles.len(), 353);
}

/// A parked studio whose tasks are all done has no live role — parking
/// closed its fixed seats — yet it is not finished: it reads `live`,
/// carries its parked mark, and stays in a document trimmed for size.
#[test]
fn a_parked_studio_with_every_task_done_stays_live_and_listed() {
    let big_finished = |tag: &str| {
        let mut events = base_events();
        closed_actors(&mut events, tag, 80);
        let seq = events.len() as u64 + 1;
        events.push(ev(
            seq,
            "director",
            EventKind::TaskState {
                task: "t1".into(),
                state: crate::event::TaskStateChange::Abandoned,
                reason: "done".into(),
            },
        ));
        replay(&events)
    };
    let mut events = base_events();
    for (role, tag) in [("producer", "p"), ("director", "d")] {
        let seq = events.len() as u64 + 1;
        events.push(ev(seq, "stage", started(role, "t1", tag)));
    }
    let seq = events.len() as u64 + 1;
    events.push(ev(
        seq,
        "director",
        EventKind::TaskState {
            task: "t1".into(),
            state: crate::event::TaskStateChange::Abandoned,
            reason: "done".into(),
        },
    ));
    let seq = events.len() as u64 + 1;
    events.push(ev(
        seq,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(1),
            reason: Some("stage".into()),
        },
    ));
    for role in ["producer", "director"] {
        let seq = events.len() as u64 + 1;
        events.push(ev(
            seq,
            "stage",
            EventKind::RoleClosed {
                role: role.into(),
                reason: Some(crate::park::PARKED.into()),
            },
        ));
    }
    let parked = replay(&events);
    assert!(parked.parked.is_some());
    let mut studios = vec![("parked-0".to_string(), parked)];
    for i in 0..6 {
        studios.push((format!("done-{i}"), big_finished(&format!("d{i}"))));
    }
    let s = summary(
        &studios,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let st = s
        .studios
        .iter()
        .find(|st| st.id == "parked-0")
        .unwrap_or_else(|| panic!("parked studio dropped: {:?}", s.studios.len()));
    assert_eq!(st.state, "live");
    assert!(st.parked.is_some());
    assert!(s.studios.len() < studios.len(), "{}", s.studios.len());
}

/// A studio that never created a task still reads `finished` once
/// `studio.finished` is in the ledger — the marker wins; the
/// all-terminal-tasks predicate only covers ledgers that predate
/// it. `ready_to_finish` stays false so the studio menu shows the
/// finished rows, not the finish row.
#[test]
fn a_taskless_studio_with_the_marker_is_finished() {
    let state = replay(&[
        ev(1, "user", studio_kind()),
        ev(
            2,
            "user",
            EventKind::StudioFinished {
                reason: "done".into(),
            },
        ),
    ]);
    let s = summary(
        &[("taskless".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios[0].state, "finished");
    assert!(!s.studios[0].ready_to_finish);
}

/// Finished studios fill only the slots live ones leave.
#[test]
fn finished_studios_drop_off_after_live_ones() {
    let mut studios = Vec::new();
    // 2 live studios first.
    for i in 0..2 {
        studios.push((format!("live-{i}"), base_state()));
    }
    // Then many finished ones (a terminal task, no live roles).
    for i in 0..MAX_STUDIOS + 3 {
        let state = state_with(
            &base_events(),
            vec![
                ("director", cast("t1", "actor-a", "a")),
                ("actor", delivered("t1", 1, "a", 1)),
                ("director", reviewed("t1", 1, Verdict::Accepted, Vec::new())),
            ],
        );
        studios.push((format!("done-{i}"), state));
    }
    let s = summary(
        &studios,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s.studios.len(), MAX_STUDIOS);
    assert_eq!(s.studios[0].id, "live-0");
    assert_eq!(s.studios[1].id, "live-1");
    assert!(s.studios[2].id.starts_with("done-"));
    assert_eq!(s.studios[2].state, "finished");
    assert_eq!(s.studios[2].open_reviews, 0);
}

/// The watch pass's `(studio, role)` sample shows only on a live
/// role — a stale entry for a closed one is dropped.
#[test]
fn work_is_sampled_into_live_roles_only() {
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("stage", started("writer", "t9", "wri")),
            ("stage", closed("writer")),
        ],
    );
    let work = BTreeMap::from([
        (("acme-shop".into(), "producer".into()), Work::Working),
        (("acme-shop".into(), "writer".into()), Work::Blocked),
    ]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &work,
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let find = |role: &str| s.studios[0].roles.iter().find(|r| r.role == role).unwrap();
    assert_eq!(find("producer").work, Some(Work::Working));
    assert_eq!(find("writer").work, None);
    // Serialization is `working`/`waiting`/`blocked`.
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"work\":\"working\""), "{json}");
}

/// An actor carries its task and the task's priority; fixed roles
/// carry neither.
#[test]
fn actors_carry_task_and_priority() {
    let mut base = base_events();
    base.push(ev(
        4,
        "user",
        EventKind::TaskPriority {
            task: "t1".into(),
            priority: Priority::High,
        },
    ));
    base.push(ev(5, "director", cast("t1", "actor-a", "a")));
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            ("stage", started("producer", "t1", "prod")),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let find = |role: &str| s.studios[0].roles.iter().find(|r| r.role == role).unwrap();
    let a = find("actor-t1-c1");
    assert_eq!(a.task.as_deref(), Some("t1"));
    assert_eq!(a.priority, Some(Priority::High));
    let p = find("producer");
    assert_eq!(p.task, None);
    assert_eq!(p.priority, None);
}

/// `resumable` is a closed person with a session id that nothing
/// holds — live people are not it, session-less closed people are
/// not it, and a held person is already taken.
#[test]
fn resumable_is_a_closed_person_with_a_session_and_no_hold() {
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("writer", "t9", "wri")),
            ("stage", closed("writer")),
            (
                "stage",
                EventKind::RoleStarted {
                    role: "director".into(),
                    terminal: Some("t2".into()),
                    actor: Some(actor("dir")),
                    session_id: None,
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            ("stage", closed("director")),
            ("stage", started("producer", "t8", "prod")),
            ("stage", started("actor-t1-c1", "t7", "a")),
            ("stage", closed("actor-t1-c1")),
            (
                "user",
                EventKind::RoleReopen {
                    role: "actor-t1-c1".into(),
                },
            ),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let find = |role: &str| s.studios[0].roles.iter().find(|r| r.role == role).unwrap();
    assert!(find("writer").resumable); // closed with a session id
    assert!(!find("director").resumable); // closed without one
    assert!(!find("actor-t1-c1").resumable); // held — already taken
    assert!(!find("producer").resumable); // live
    // And no session id reaches the document at all.
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("sess-"), "{json}");
    assert!(!json.contains("session"), "{json}");
}

/// Open actors sort by priority high-first, then role key; closed
/// people follow, ordered the same way. Fixed roles still lead.
#[test]
fn actors_order_by_priority_then_key_with_closed_last() {
    let mut events = base_events();
    for (seq, t) in [(4, "t2"), (5, "t3"), (6, "t4")] {
        events.push(ev(seq, "director", task_created(t, "fix", 1)));
    }
    let state = state_with(
        &events,
        vec![
            (
                "user",
                EventKind::TaskPriority {
                    task: "t2".into(),
                    priority: Priority::High,
                },
            ),
            (
                "user",
                EventKind::TaskPriority {
                    task: "t3".into(),
                    priority: Priority::Low,
                },
            ),
            ("director", cast("t1", "actor-a", "a")), // t1 normal
            ("director", cast("t2", "actor-b", "b")), // t2 high
            ("director", cast("t3", "actor-a", "a")), // t3 low, c1
            ("director", cast("t3", "actor-b", "b")), // t3 low, c2
            ("director", cast("t4", "actor-b", "b")), // t4 normal
            ("stage", started("actor-t3-c1", "t7", "a")),
            ("stage", started("actor-t1-c1", "t8", "a")),
            ("stage", started("actor-t2-c1", "t9", "b")),
            ("stage", started("producer", "t1", "prod")),
            ("stage", started("actor-t4-c1", "t10", "b")),
            ("stage", closed("actor-t4-c1")),
            ("stage", started("actor-t3-c2", "t11", "a")),
            ("stage", closed("actor-t3-c2")),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let order: Vec<&str> = s.studios[0].roles.iter().map(|r| r.role.as_str()).collect();
    assert_eq!(
        order,
        [
            "producer",
            "director",
            "writer",
            "actor-t2-c1", // open, high
            "actor-t1-c1", // open, normal
            "actor-t3-c1", // open, low
            "actor-t4-c1", // closed, normal
            "actor-t3-c2", // closed, low
        ],
        "{order:?}"
    );
}

/// A studio in the errors map carries it on the row — capped — and
/// a studio whose state never loaded still gets a stub row so the
/// panel can say why.
#[test]
fn a_broken_studio_shows_its_error_even_unloaded() {
    let long = "e".repeat(200);
    let errors = BTreeMap::from([
        ("good".to_string(), "act failed".to_string()),
        ("dead".to_string(), long),
    ]);
    let s = summary(
        &[
            ("good".into(), base_state()),
            ("dead".into(), StudioState::default()),
        ],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &errors,
        1,
    );
    assert_eq!(s.studios.len(), 2);
    let good = s.studios.iter().find(|st| st.id == "good").unwrap();
    assert_eq!(good.error.as_deref(), Some("act failed"));
    assert_eq!(good.state, "live");
    let dead = s.studios.iter().find(|st| st.id == "dead").unwrap();
    assert_eq!(dead.error.as_ref().map(String::len), Some(96));
    assert_eq!(dead.state, "live");
    assert!(dead.roles.is_empty());
}

/// Long fields are capped and the document stays small.
#[test]
fn strings_are_capped() {
    let long = "x".repeat(500);
    let mut state = base_state();
    state.studio.as_mut().unwrap().title = long.clone();
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert!(s.studios[0].title.len() <= 96);
    let bytes = serde_json::to_vec(&s).unwrap().len();
    assert!(bytes < 64 * 1024, "{bytes}");
}

/// The pill's urgent count reads `attention_user` — the flag mirrors
/// the `needs the user` marker on `attention` (S9b): a flagged screen,
/// or any prompt on a non-actor role.
#[test]
fn attention_user_marks_the_users_prompts() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let flag = |role: &str, needs_user: bool| {
        (
            "stage",
            EventKind::AttentionRaised {
                role: role.into(),
                reason: crate::event::PERMISSION_PROMPT.into(),
                detail: String::new(),
                needs_user,
                account: None,
                reset_at_ms: None,
            },
        )
    };
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            ("stage", started("writer", "t8", "w")),
            flag("actor-t1-c1", true),
            flag("writer", false),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let role = |name: &str| s.studios[0].roles.iter().find(|r| r.role == name).unwrap();
    assert!(role("actor-t1-c1").attention_user, "flagged prompt");
    assert!(role("writer").attention_user, "a non-actor's prompt");
    assert_eq!(
        s.studios[0]
            .roles
            .iter()
            .filter(|r| r.attention_user)
            .count(),
        2
    );

    // An unflagged prompt on an actor is the director's to answer.
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            flag("actor-t1-c1", false),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let a = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert!(!a.attention_user);
}

/// `ready_to_finish` holds while every task is terminal and
/// `studio.finished` was never written; a finished studio and one
/// with live tasks read `false`.
#[test]
fn ready_to_finish_waits_on_the_user() {
    let abandon = (
        "user",
        task_state("t1", crate::event::TaskStateChange::Abandoned, "dropped"),
    );
    let state = state_with(&base_events(), vec![abandon.clone()]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert!(s.studios[0].ready_to_finish);

    // A live task is not ready.
    let state = state_with(&base_events(), vec![]);
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert!(!s.studios[0].ready_to_finish);

    // A finished studio is past ready.
    let state = state_with(
        &base_events(),
        vec![
            abandon,
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert!(!s.studios[0].ready_to_finish);
}

/// A document an older stage wrote — no `attention_user`, no
/// `ready_to_finish` — parses with defaults; a document a newer stage
/// wrote parses in an older reader because nothing is denied.
#[test]
fn summary_fields_parse_old_and_new() {
    let old = r#"{
        "schema": "backlot/1",
        "updated_ms": 7,
        "studios": [{
            "id": "acme-shop",
            "title": "acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "roles": [{
                "role": "director",
                "name": "director",
                "state": "live",
                "doing": "watching",
                "since_ms": 3
            }]
        }]
    }"#;
    let s: Summary = serde_json::from_str(old).unwrap();
    assert!(!s.studios[0].ready_to_finish);
    assert!(!s.studios[0].roles[0].attention_user);

    // A newer writer's keys read as values here; an older reader
    // would simply ignore them.
    let new = r#"{
        "schema": "backlot/1",
        "updated_ms": 7,
        "studios": [{
            "id": "acme-shop",
            "title": "acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "ready_to_finish": true,
            "roles": [{
                "role": "director",
                "name": "director",
                "state": "live",
                "doing": "watching",
                "since_ms": 3,
                "attention_user": true
            }]
        }]
    }"#;
    let s: Summary = serde_json::from_str(new).unwrap();
    assert!(s.studios[0].ready_to_finish);
    assert!(s.studios[0].roles[0].attention_user);
}

/// S1: an open attention publishes its seq and its display detail —
/// the `"; [needs the user; ]screen saved to attention/<seq>.txt"`
/// tail trimmed; a cleared one publishes neither.
#[test]
fn attention_seq_and_detail_follow_the_open_attention() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let raise = |seq: u64, role: &str, detail: String| Event {
        v: crate::event::LEDGER_VERSION,
        seq,
        ts_ms: 0,
        by: crate::event::EventBy::role("stage"),
        kind: EventKind::AttentionRaised {
            role: role.into(),
            reason: crate::event::PERMISSION_PROMPT.into(),
            detail,
            needs_user: true,
            account: None,
            reset_at_ms: None,
        },
    };
    let state = state_with(
        &base,
        vec![
            ("stage", started("actor-t1-c1", "t7", "a")),
            ("stage", started("writer", "t8", "w")),
            ("stage", started("tester", "t9", "t")),
        ],
    );
    let mut state = state;
    crate::state::apply(
        &mut state,
        &raise(
            9,
            "actor-t1-c1",
            "Bash: env -i cargo metadata --no-deps; needs the user; screen saved to attention/9.txt"
                .into(),
        ),
    );
    crate::state::apply(
        &mut state,
        &raise(
            10,
            "writer",
            "needs the user; screen saved to attention/10.txt".into(),
        ),
    );
    let s = summary(
        &[("acme-shop".into(), state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let role = |name: &str| s.studios[0].roles.iter().find(|r| r.role == name).unwrap();
    let actor = role("actor-t1-c1");
    assert_eq!(actor.attention_seq, Some(9));
    assert_eq!(
        actor.attention_detail.as_deref(),
        Some("Bash: env -i cargo metadata --no-deps")
    );
    // No tool line at all: the detail is only the saved-screen tail.
    let writer = role("writer");
    assert_eq!(writer.attention_seq, Some(10));
    assert_eq!(
        writer.attention_detail.as_deref(),
        Some("unbound prompt — peek screen")
    );
    // A role with no open attention carries neither field.
    let tester = role("tester");
    assert_eq!(tester.attention_seq, None);
    assert_eq!(tester.attention_detail, None);

    // Once cleared both fields drop.
    let mut cleared = state;
    crate::state::apply(
        &mut cleared,
        &Event {
            v: crate::event::LEDGER_VERSION,
            seq: 11,
            ts_ms: 0,
            by: crate::event::EventBy::role("stage"),
            kind: EventKind::AttentionCleared {
                target: 9,
                reason: Some("sent y".into()),
            },
        },
    );
    let s = summary(
        &[("acme-shop".into(), cleared)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let actor = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert_eq!(actor.attention_seq, None);
    assert_eq!(actor.attention_detail, None);
}

/// Regression: if a role still carries an older `launch refused` attention
/// alongside a newer user-owned `permission prompt`, `role_open_attention` must
/// select the user prompt so `attention_user`, `attention_seq`, `attention`,
/// and `attention_detail` never split across two different events.
#[test]
fn user_permission_prompt_outranks_older_launch_refusal() {
    let mut base = base_events();
    base.push(ev(4, "director", cast("t1", "actor-a", "a")));
    let mut state = state_with(&base, vec![("stage", started("actor-t1-c1", "t7", "a"))]);
    crate::state::apply(
        &mut state,
        &Event {
            v: crate::event::LEDGER_VERSION,
            seq: 9,
            ts_ms: 0,
            by: crate::event::EventBy::role("stage"),
            kind: EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: "launch refused".into(),
                detail: "terminal.run: spawn_failed".into(),
                needs_user: false,
                account: None,
                reset_at_ms: None,
            },
        },
    );
    crate::state::apply(
        &mut state,
        &Event {
            v: crate::event::LEDGER_VERSION,
            seq: 10,
            ts_ms: 1,
            by: crate::event::EventBy::role("stage"),
            kind: EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: crate::event::PERMISSION_PROMPT.into(),
                detail: "Bash: cargo test; needs the user; screen saved to attention/10.txt".into(),
                needs_user: true,
                account: None,
                reset_at_ms: None,
            },
        },
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let actor = s.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "actor-t1-c1")
        .unwrap();
    assert!(actor.attention_user);
    assert_eq!(actor.attention_seq, Some(10));
    assert_eq!(
        actor.attention.as_deref(),
        Some("permission prompt — needs the user")
    );
    assert_eq!(actor.attention_detail.as_deref(), Some("Bash: cargo test"));
}

/// S1: `tasks_done` counts accepted and partially accepted tasks;
/// `tasks_total` every recorded task.
#[test]
fn task_counts_follow_the_ledger() {
    let mut base = base_events();
    base.push(ev(4, "director", task_created("t2", "feature", 1)));
    base.push(ev(5, "director", task_created("t3", "feature", 1)));
    let state = state_with(
        &base,
        vec![
            ("producer", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
            ("producer", delivered("t2", 1, "b", 1)),
            (
                "director",
                reviewed("t2", 1, Verdict::PartiallyAccepted, vec![]),
            ),
        ],
    );
    let s = summary(
        &[("acme-shop".into(), state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    let studio = &s.studios[0];
    assert_eq!(studio.tasks_done, 2);
    assert_eq!(studio.tasks_total, 3);
}

/// S1: documents an older stage wrote — no `attention_seq`, no
/// `attention_detail`, no `tasks_*` — parse with defaults, and a
/// serialised current summary parses them back.
#[test]
fn s1_fields_parse_old_and_new() {
    let old = r#"{
        "schema": "backlot/1",
        "updated_ms": 7,
        "studios": [{
            "id": "acme-shop",
            "title": "acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 1,
            "roles": [{
                "role": "director",
                "name": "director",
                "state": "live",
                "since_ms": 3,
                "attention": "permission prompt — needs the user",
                "attention_user": true
            }]
        }]
    }"#;
    let s: Summary = serde_json::from_str(old).unwrap();
    let studio = &s.studios[0];
    assert_eq!(studio.tasks_done, 0);
    assert_eq!(studio.tasks_total, 0);
    let role = &studio.roles[0];
    assert_eq!(role.attention_seq, None);
    assert_eq!(role.attention_detail, None);

    // A newer writer's keys read back; absent keys still default.
    let new = r#"{
        "schema": "backlot/1",
        "updated_ms": 7,
        "studios": [{
            "id": "acme-shop",
            "title": "acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 1,
            "tasks_done": 2,
            "tasks_total": 3,
            "roles": [{
                "role": "director",
                "name": "director",
                "state": "live",
                "since_ms": 3,
                "attention_user": true,
                "attention_seq": 9,
                "attention_detail": "Bash: env -i cargo metadata --no-deps"
            }]
        }]
    }"#;
    let s: Summary = serde_json::from_str(new).unwrap();
    let studio = &s.studios[0];
    assert_eq!(studio.tasks_done, 2);
    assert_eq!(studio.tasks_total, 3);
    let role = &studio.roles[0];
    assert_eq!(role.attention_seq, Some(9));
    assert_eq!(
        role.attention_detail.as_deref(),
        Some("Bash: env -i cargo metadata --no-deps")
    );

    // Serialised defaults stay absent — a zero count and a missing
    // attention write nothing.
    let s: Summary = serde_json::from_str(old).unwrap();
    let json = serde_json::to_value(&s).unwrap();
    let studio = &json["studios"][0];
    assert!(studio.get("tasks_done").is_none());
    assert!(studio.get("tasks_total").is_none());
    assert!(studio["roles"][0].get("attention_seq").is_none());
    assert!(studio["roles"][0].get("attention_detail").is_none());
}

/// `steady` drops a status line's ticking parts — the elapsed times,
/// percents, counts and spinner frames a live runner appends — so the
/// document carries the words, not the clock.
#[test]
fn steady_drops_ticking_tails() {
    // Elapsed tails go; the words stay.
    assert_eq!(steady("writing the plan · 3m12s"), "writing the plan");
    assert_eq!(steady("editing src/x.rs (1:23)"), "editing src/x.rs");
    assert_eq!(steady("Cogitating… (2m 12s)"), "Cogitating…");
    assert_eq!(steady("compacting · 47%"), "compacting");
    assert_eq!(steady("retry ×7"), "retry");
    // Spinner frames go wherever they sit.
    assert_eq!(steady("✻ Cogitating…"), "Cogitating…");
    assert_eq!(steady("working⠹"), "working");
    // A message of nothing but ticking reads as nothing.
    assert_eq!(steady("3m12s"), "");
    assert_eq!(steady("✻"), "");
    // Everything else is verbatim — semantic digits keep.
    assert_eq!(steady("writing the plan"), "writing the plan");
    assert_eq!(steady("esc to interrupt"), "esc to interrupt");
    assert_eq!(steady("task t1 · review v2"), "task t1 · review v2");
    assert_eq!(
        steady("waiting for a claude slot"),
        "waiting for a claude slot"
    );
}

/// Two views whose only difference is a ticking status line are the
/// same view — the throttle sees no change to publish.
#[test]
fn an_elapsed_only_diff_is_not_a_change() {
    let state = state_with(
        &base_events(),
        vec![("stage", started("producer", "t1", "prod"))],
    );
    let build = |msg: &str| {
        summary(
            &[("acme-shop".into(), state.clone())],
            &BTreeMap::from([("t1".into(), msg.to_string())]),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            0,
        )
    };
    let a = build("writing the plan · 3m12s");
    let b = build("writing the plan · 3m19s");
    assert!(a.same_as(&b), "elapsed seconds are not a change");
    // The published text is the stable line either way.
    let role = &a.studios[0].roles[0];
    assert_eq!(role.doing.as_deref(), Some("writing the plan"));
    // A semantic change still counts.
    let c = build("waiting for the user");
    assert!(!a.same_as(&c));
}

#[test]
fn summary_exposes_current_requirement_file_when_present() {
    let mut no_req = state_with(&[], vec![]);
    no_req.studio = Some(crate::state::StudioConfig {
        title: "acme-shop".into(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        mode: crate::event::StudioMode::Experimental,
        roles: crate::event::RoleConfigs {
            producer: actor("prod"),
            director: actor("dir"),
            writer: actor("wri"),
            supervisor: None,
        },
        candidates: Vec::new(),
        rework_cap: 3,
        stall_limit_s: 300,
        nudge_after_s: 120,
        escalate_after_s: 300,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        protected_paths: Vec::new(),
        evidence_budget_per_req: None,
        limits: BTreeMap::new(),
        compaction: BTreeMap::new(),
        park_after_s: crate::park::default_park_after_s(),
        max_actors: crate::event::default_max_actors(),
        push: Default::default(),
        design_gate: crate::event::DesignGate::Off,
        machine: None,
        worker_dir: None,
    });
    let s0 = summary(
        &[("acme-shop".into(), no_req)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(s0.studios[0].requirement_version, 0);
    assert_eq!(s0.studios[0].req_file, None);

    let s1_state = state_with(&base_events(), vec![]);
    let s1 = summary(
        &[("acme-shop".into(), s1_state.clone())],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        2,
    );
    assert_eq!(s1.studios[0].req_file.as_deref(), Some("req/v1.md"));

    let s2_state = state_with(
        &base_events(),
        vec![(
            "user",
            EventKind::ReqVersion {
                version: 2,
                file: "req/v2-checkout.md".into(),
                summary: "slugged".into(),
            },
        )],
    );
    let s2 = summary(
        &[("acme-shop".into(), s2_state)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        3,
    );
    assert_eq!(s2.studios[0].requirement_version, 2);
    assert_eq!(
        s2.studios[0].req_file.as_deref(),
        Some("req/v2-checkout.md")
    );
}

#[test]
fn legacy_backlot_1_summary_without_exchange_metadata_deserializes_to_none() {
    let legacy = r#"{
        "schema": "backlot/1",
        "updated_ms": 100,
        "studios": [{
            "id": "acme-shop",
            "title": "acme-shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "exchange": [{
                "seq": 7,
                "who": "producer",
                "text": "shipped v1",
                "file": "reports/7.md"
            }]
        }],
        "hollywood": {
            "state": "live",
            "cards": [{
                "id": "c3",
                "studio": "acme-shop",
                "action": "pause t2",
                "why": "looping"
            }],
            "exchange": [{
                "seq": 9,
                "who": "hollywood",
                "text": "triage ready",
                "has_body": true
            }]
        }
    }"#;
    let parsed: Summary = serde_json::from_str(legacy).unwrap();
    let st_ex = &parsed.studios[0].exchange[0];
    assert_eq!(st_ex.to, None);
    assert_eq!(st_ex.kind, None);
    assert_eq!(st_ex.task, None);
    assert_eq!(st_ex.ts_ms, None);

    let hw = parsed.hollywood.as_ref().unwrap();
    assert_eq!(hw.cards[0].ts_ms, None);
    assert_eq!(hw.exchange[0].to, None);
    assert_eq!(hw.exchange[0].kind, None);
    assert_eq!(hw.exchange[0].task, None);
    assert_eq!(hw.exchange[0].ts_ms, None);
}

/// A plain `tell user` is a report in the exchange, never a question;
/// only the explicit `ask` purpose opens `RoleSummary.asks`.
#[test]
fn a_report_is_not_a_question_and_an_explicit_ask_is() {
    let tell = |seq, purpose: Option<&str>| EventKind::MessageQueued {
        to: "user".into(),
        file: Some(format!("messages/{seq}.md")),
        purpose: purpose.map(str::to_string),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    };
    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("producer", tell(10, None)),
        ],
    );
    assert_eq!(open_ask(&state, "producer"), None);

    let state = state_with(
        &base_events(),
        vec![
            ("stage", started("producer", "t1", "prod")),
            ("producer", tell(10, Some("ask"))),
        ],
    );
    let ask = open_ask(&state, "producer").expect("explicit ask is open");
    let exchange = crate::studio_exchange::studio_exchange(&state, &BTreeMap::new());
    assert!(exchange.iter().any(|e| e.seq == ask.seq && e.ask));
}

/// `ask.acknowledged` clears the open question without removing the
/// exchange turn; a later role action still answers it too.
#[test]
fn acknowledge_clears_the_question_and_keeps_the_exchange() {
    let ask = EventKind::MessageQueued {
        to: "user".into(),
        file: Some("messages/10-q.md".into()),
        purpose: Some("ask".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    };
    let mut events = base_events();
    events.push(ev(8, "stage", started("producer", "t1", "prod")));
    events.push(ev(10, "producer", ask));
    events.push(ev(
        11,
        "user",
        EventKind::AskAcknowledged {
            role: "producer".into(),
            target: 10,
        },
    ));
    let state = replay(&events);
    assert_eq!(open_ask(&state, "producer"), None);
    let exchange = crate::studio_exchange::studio_exchange(&state, &BTreeMap::new());
    assert!(exchange.iter().any(|e| e.seq == 10 && e.ask));
}

#[test]
fn director_handled_actor_prompt_has_waiting_zero_and_escalated_has_waiting_one() {
    let mut events = base_events();
    events.push(ev(4, "director", cast("t1", "actor-a", "a")));
    events.push(ev(
        10,
        "stage",
        EventKind::AttentionRaised {
            role: "actor-t1-c1".into(),
            reason: crate::event::PERMISSION_PROMPT.into(),
            detail: "Bash: ls; screen saved to attention/10.txt".into(),
            needs_user: false,
            account: None,
            reset_at_ms: None,
        },
    ));
    let unescalated = summary(
        &[("acme-shop".into(), replay(&events))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(unescalated.studios[0].waiting, 0);

    events.push(ev(
        11,
        "stage",
        EventKind::AttentionEscalated {
            target: 10,
            detail: "the director is rate-limited; waiting 1m; screen saved to attention/10.txt"
                .into(),
        },
    ));
    let escalated = summary(
        &[("acme-shop".into(), replay(&events))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(escalated.studios[0].waiting, 1);
}

fn blocked_unblock_events() -> Vec<Event> {
    let mut events = base_events();
    events.extend([
        ev(4, "director", cast("t1", "actor-a", "a")),
        ev(5, "actor-t1-c1", delivered("t1", 1, "a", 1)),
        ev(6, "director", reviewed("t1", 1, Verdict::Blocked, vec![])),
    ]);
    events
}

fn ask_user(seq: u64, role: &str) -> Event {
    ev(
        seq,
        role,
        EventKind::MessageQueued {
            to: "user".into(),
            file: Some(format!("messages/{seq}-ask.md")),
            purpose: Some("ask".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

/// The summary's `next` names the open ask that holds a step: the
/// producer is the person-facing relay for the director's question.
#[test]
fn the_next_step_says_it_waits_on_the_producers_ask() {
    let mut events = blocked_unblock_events();
    events.push(ask_user(7, "producer"));
    let summary = summary(
        &[("acme-shop".into(), replay(&events))],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        1,
    );
    assert_eq!(
        summary.studios[0].next.as_deref(),
        Some("unblock t1 — director, waiting on your answer to ask #7")
    );
}

/// A bare `role.progress` is not the answer to the role's own ask —
/// including the progress a nudge-forced turn writes while it is
/// still waiting on the person.
#[test]
fn a_directors_progress_after_its_ask_leaves_the_ask_open() {
    let mut events = blocked_unblock_events();
    events.push(ask_user(7, "director"));
    events.push(ev(
        8,
        "director",
        EventKind::RoleProgress {
            role: "director".into(),
            task: Some("t1".into()),
            text: "still blocked, waiting for the user".into(),
            progress_kind: Default::default(),
        },
    ));
    let state = replay(&events);
    assert_eq!(open_ask(&state, "director").map(|m| m.seq), Some(7));
    assert!(
        crate::summary_build::role_asks("acme-shop", &state, "director", &BTreeMap::new())
            .is_some()
    );
    assert!(!is_ask_answered(&state, "director", 7));
}

/// Real role actions still answer the role's ask: a resume command,
/// a review, a dispatch or a new tell are not progress noise.
#[test]
fn real_role_actions_still_answer_the_roles_ask() {
    for kind in [
        EventKind::TaskState {
            task: "t1".into(),
            state: crate::event::TaskStateChange::Resumed,
            reason: "access granted".into(),
        },
        EventKind::MessageQueued {
            to: "user".into(),
            file: Some("messages/8-note.md".into()),
            purpose: Some("ask".into()),
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    ] {
        let mut events = blocked_unblock_events();
        events.push(ask_user(7, "director"));
        events.push(ev(8, "director", kind));
        let state = replay(&events);
        assert!(is_ask_answered(&state, "director", 7), "{state:?}");
    }
}
