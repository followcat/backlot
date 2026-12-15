//! Tests for the watch pass's pure pieces: trust-dialog reads,
//! session-event timing, discovery throttling and the cross-studio
//! `taken`/`blocked` sets.

use backlot_model::event::{ActorIdentity, EventKind, RoleConfigs, StudioMode};
use backlot_model::state::{Attention, RoleState, StudioConfig, StudioState};
use std::collections::BTreeSet;

use crate::watch::{
    DISCOVERY_STOP_MS, SESSION_NOT_FOUND, SESSION_WAIT_MS, TRUST_KEY_GAP_MS, TRUST_SETTLE_MS,
    TrustPace, WORK_SAMPLE_EVERY_MS, discovery_age, discovery_blocked, discovery_due,
    discovery_due_for, session_event, structured_state, taken_ids, trust_dialog, trust_key,
    trust_step, work_due,
};

fn actor(runner: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// A minimal studio whose roles only need a repo and entries.
fn studio(repo: &str) -> StudioState {
    StudioState {
        studio: Some(StudioConfig {
            title: "t".into(),
            repo: repo.into(),
            members: Vec::new(),
            no_git: false,
            mode: StudioMode::Standard,
            roles: RoleConfigs {
                producer: actor("codex"),
                director: actor("codex"),
                writer: actor("codex"),
                supervisor: None,
            },
            candidates: Vec::new(),
            rework_cap: 2,
            stall_limit_s: 600,
            nudge_after_s: 180,
            escalate_after_s: 600,
            check_env: Vec::new(),
            checks: Vec::new(),
            task_budget_s: None,
            check_timeout_s: None,
            verify_auto_allow: false,
            readonly_roots: Vec::new(),
            protected_paths: Vec::new(),
            evidence_budget_per_req: None,
            limits: Default::default(),
            max_actors: backlot_model::event::default_max_actors(),
            push: Default::default(),
            design_gate: backlot_model::event::DesignGate::Off,
            machine: None,
            worker_dir: None,
            compaction: Default::default(),
            park_after_s: backlot_model::park::default_park_after_s(),
        }),
        ..StudioState::default()
    }
}

fn live(runner: &str, session: Option<&str>) -> RoleState {
    RoleState {
        live: true,
        actor: Some(actor(runner)),
        session_id: session.map(str::to_string),
        ..RoleState::default()
    }
}

fn raised(role: &str) -> Attention {
    Attention {
        seq: 1,
        role: role.into(),
        reason: SESSION_NOT_FOUND.into(),
        detail: String::new(),
        open: true,
        ts_ms: 0,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    }
}

/// A live post-launch role with no id blocks its (runner,
/// folder) pair — across studios — until it has the id or hit
/// the attention; chosen-id runners and dead roles never block.
/// The folder is the role's work area: the producer blocks the
/// repo itself, the director its integration worktree.
#[test]
fn discovery_blocked_while_an_id_is_outstanding() {
    let dir_of = |name: &str| std::path::PathBuf::from(format!("/state/{name}"));
    let mut states = std::collections::BTreeMap::new();
    let mut one = studio("/repo");
    one.roles.insert("producer".into(), live("codex", None));
    states.insert("one".into(), one);
    let blocked = discovery_blocked(&states, &dir_of);
    assert!(
        blocked.contains(&("codex".into(), "/repo".into())),
        "{blocked:?}"
    );
    // A second studio's pending role blocks only its own pair.
    let mut two = studio("/other");
    two.roles.insert("director".into(), live("devin", None));
    states.insert("two".into(), two);
    let blocked = discovery_blocked(&states, &dir_of);
    assert_eq!(blocked.len(), 2, "{blocked:?}");
    assert!(blocked.contains(&("devin".into(), "/state/two/work/integration".into())));
    // The id arriving — or the attention giving up — frees it.
    states
        .get_mut("one")
        .unwrap()
        .roles
        .get_mut("producer")
        .unwrap()
        .session_id = Some("s1".into());
    let blocked = discovery_blocked(&states, &dir_of);
    assert!(!blocked.contains(&("codex".into(), "/repo".into())));
    states
        .get_mut("one")
        .unwrap()
        .roles
        .get_mut("producer")
        .unwrap()
        .session_id = None;
    states
        .get_mut("one")
        .unwrap()
        .attention
        .push(raised("producer"));
    let blocked = discovery_blocked(&states, &dir_of);
    assert!(!blocked.contains(&("codex".into(), "/repo".into())));
    // A chosen-id runner or a dead role blocks nothing.
    let mut three = studio("/third");
    three.roles.insert("writer".into(), live("claude", None));
    let mut dead = live("codex", None);
    dead.live = false;
    three.roles.insert("actor-t1-c1".into(), dead);
    states.insert("three".into(), three);
    let blocked = discovery_blocked(&states, &dir_of);
    assert_eq!(blocked.len(), 1, "{blocked:?}");
}

/// A look happens at most every five seconds per role and keeps
/// happening — the 60 second attention never pauses it — until the
/// ten-minute hard stop. The injected clock makes the cadence
/// testable.
#[test]
fn discovery_is_throttled_and_stops_only_at_the_stop() {
    // First look always; again only after five seconds.
    assert!(discovery_due(1_000, None, 1_000));
    assert!(!discovery_due(1_000, Some(1_000), 2_000));
    assert!(!discovery_due(1_000, Some(1_000), 5_999));
    assert!(discovery_due(1_000, Some(1_000), 6_000));
    // The looks continue past the attention's minute — the watch
    // consults no attention here at all.
    assert!(discovery_due(61_000, None, 200_000));
    // And nothing looks past the hard stop.
    assert!(!discovery_due(DISCOVERY_STOP_MS + 1, None, 700_000));
}

/// A stage (re)start gives every still session-less live role a
/// fresh discovery window: the age is measured from the later of the
/// role's start and this process's start. A role older than the stop
/// is due again in a stage started a minute ago — while the old
/// age rule, reading `role.since_ms` alone, never looks for it again.
#[test]
fn a_restart_reopens_the_discovery_window() {
    let role_started = 1_000_000;
    let stage_started = role_started + DISCOVERY_STOP_MS + 3_600_000;
    let now = stage_started + 60_000;
    // The role is over an hour older than the stop by its own clock.
    let old_age = now - role_started;
    assert!(old_age > DISCOVERY_STOP_MS);
    assert!(!discovery_due(old_age, None, now), "the old rule gave up");
    assert!(
        !discovery_due_for(role_started, 0, None, now),
        "stage born at 0"
    );
    // Measured from the stage's start, it is a minute old and due.
    let age = discovery_age(role_started, stage_started, now);
    assert_eq!(age, 60_000);
    assert!(discovery_due_for(role_started, stage_started, None, now));
    // The five-second throttle and the stop still apply to that
    // fresh window, measured from the stage.
    assert!(!discovery_due_for(
        role_started,
        stage_started,
        Some(now - 1_000),
        now
    ));
    assert!(!discovery_due_for(
        role_started,
        stage_started,
        None,
        stage_started + DISCOVERY_STOP_MS + 1
    ));
    // Within the role's own life the stage floor never shortens the
    // age: a stage older than the role measures from the role.
    assert_eq!(discovery_age(now, role_started - 1, now), 0);
    assert_eq!(
        discovery_age(role_started, role_started - 1, now),
        now - role_started
    );
}

/// Claimed ids pool across every studio and the ids this pass
/// already recorded — a session found a second ago is never
/// handed out again.
#[test]
fn taken_ids_pool_every_studio_and_the_pass() {
    let mut states = std::collections::BTreeMap::new();
    let mut one = studio("/a");
    one.roles
        .insert("producer".into(), live("codex", Some("s1")));
    states.insert("one".into(), one);
    let mut two = studio("/b");
    two.roles.insert("writer".into(), live("devin", Some("s2")));
    two.roles.insert("actor-t1-c1".into(), live("codex", None));
    states.insert("two".into(), two);
    let found = BTreeSet::from(["s3".to_string()]);
    let taken = taken_ids(&states, &found);
    assert_eq!(
        taken,
        BTreeSet::from(["s1".into(), "s2".into(), "s3".into()])
    );
}

/// A work sample reads the screen at most once a second per role —
/// always the first time, then only when the gap has passed.
#[test]
fn work_sample_is_throttled_to_once_a_second() {
    assert!(work_due(None, 1_000));
    assert!(!work_due(Some(1_000), 1_999));
    assert!(work_due(Some(1_000), 1_000 + WORK_SAMPLE_EVERY_MS));
    // A clock going backwards never re-samples early.
    assert!(!work_due(Some(5_000), 4_000));
}

/// The dialog is its two marker lines together — either alone,
/// and any other prompt, is left alone.
#[test]
fn trust_dialog_needs_both_markers() {
    let screen = "Quick safety check\nDo you trust the files in this folder?\n  Yes, I trust this folder\n  No, exit\n";
    assert!(trust_dialog(screen));
    assert!(!trust_dialog("Yes, I trust this folder\n"));
    assert!(!trust_dialog("Quick safety check\n"));
    assert!(!trust_dialog("Allow edit to src/main.rs? [y/n]\n"));
    assert!(!trust_dialog(""));
}

/// The key follows the `❯`: on `No, exit` it is `down`, on
/// `Yes, I trust this folder` it is `enter`; an option without
/// the cursor, a cursor elsewhere or another prompt sends
/// nothing — Enter only ever goes out on Yes.
#[test]
fn trust_key_follows_the_cursor() {
    let on_no = "Quick safety check\nDo you trust the files in this folder?\n❯ No, exit\n  Yes, I trust this folder\n";
    assert_eq!(trust_key(on_no), Some("down"));
    let on_yes = "Quick safety check\nDo you trust the files in this folder?\n  No, exit\n❯ Yes, I trust this folder\n";
    assert_eq!(trust_key(on_yes), Some("enter"));
    // Options drawn with the cursor elsewhere, or not at all.
    let cursor_elsewhere =
        "Quick safety check\n❯ Continue\n  No, exit\n  Yes, I trust this folder\n";
    assert_eq!(trust_key(cursor_elsewhere), None);
    let no_cursor = "Quick safety check\n  No, exit\n  Yes, I trust this folder\n";
    assert_eq!(trust_key(no_cursor), None);
    // Not the dialog at all.
    assert_eq!(trust_key("❯ allow edit? [y/n]\n"), None);
    assert_eq!(trust_key(""), None);
}

/// The exchange's clock: nothing goes out before the dialog has
/// been seen for two seconds — an early `down` is lost on the real
/// runner — the first key sends at the settle, the next only after
/// the key gap; the state resets when the dialog leaves the screen
/// and a returning dialog settles again.
#[test]
fn trust_step_paces_the_exchange() {
    // First sighting records the clock, sends nothing.
    let (pace, key) = trust_step(None, Some("down"), 1_000);
    assert_eq!(key, None);
    let pace = pace.unwrap();
    assert_eq!(
        pace,
        TrustPace {
            seen_ms: 1_000,
            sent_ms: None
        }
    );
    // Inside the settle: nothing.
    let (p, key) = trust_step(Some(pace), Some("down"), 1_999);
    assert_eq!(key, None);
    assert_eq!(p, Some(pace));
    // At the settle the first key goes out.
    let (p, key) = trust_step(Some(pace), Some("down"), 1_000 + TRUST_SETTLE_MS);
    assert_eq!(key, Some("down"));
    let sent = p.unwrap().sent_ms.unwrap();
    assert_eq!(sent, 1_000 + TRUST_SETTLE_MS);
    // A key inside the gap waits; after it, whatever the screen asks.
    let (p, key) = trust_step(p, Some("enter"), sent + TRUST_KEY_GAP_MS - 1);
    assert_eq!(key, None);
    assert!(p.is_some());
    let (_, key) = trust_step(p, Some("enter"), sent + TRUST_KEY_GAP_MS);
    assert_eq!(key, Some("enter"));
    // The dialog gone resets the exchange.
    let (pace, key) = trust_step(p, None, sent + 9_999);
    assert_eq!((pace, key), (None, None));
    // And a returning dialog settles again from scratch.
    let (pace, key) = trust_step(None, Some("down"), sent + 10_000);
    assert_eq!(key, None);
    assert!(pace.is_some());
}

/// A found id records `role.session`; under the wait nothing
/// happens; past it, one attention per life — and never a
/// second in the same life, even after the first resolved.
#[test]
fn session_event_timing() {
    let state = StudioState::default();
    let found = session_event("producer", "codex", Some("s1".into()), &state, 0, 5_000);
    assert_eq!(
        found,
        vec![EventKind::RoleSession {
            role: "producer".into(),
            session_id: "s1".into(),
        }]
    );
    // Inside the wait a miss stays quiet.
    assert!(session_event("producer", "codex", None, &state, 0, SESSION_WAIT_MS - 1).is_empty());
    // Past it the attention raises, once.
    let raised = session_event("producer", "codex", None, &state, 0, SESSION_WAIT_MS);
    assert!(
        matches!(raised.as_slice(), [EventKind::AttentionRaised { reason, .. }] if reason == SESSION_NOT_FOUND),
        "{raised:?}"
    );
    // A prior attention for the same role and reason in this life —
    // open or resolved — means never again; a different role's does
    // not count.
    let mut state = StudioState::default();
    for (role, open) in [("producer", true), ("other", false)] {
        state.attention.push(Attention {
            seq: 1,
            role: role.into(),
            reason: SESSION_NOT_FOUND.into(),
            detail: String::new(),
            open,
            ts_ms: 0,
            needs_user: false,
            cleared_reason: None,
            account: None,
            reset_at_ms: None,
        });
    }
    assert!(session_event("producer", "codex", None, &state, 0, SESSION_WAIT_MS + 1).is_empty());
    state.attention[0].open = false;
    assert!(
        session_event("producer", "codex", None, &state, 0, SESSION_WAIT_MS + 1).is_empty(),
        "resolved stays answered"
    );
    assert!(
        session_event("other", "codex", None, &state, 0, SESSION_WAIT_MS + 1).is_empty(),
        "a different role's resolved attention does not fire again"
    );
    assert!(!session_event("director", "codex", None, &state, 0, SESSION_WAIT_MS + 1).is_empty());
}

/// The discovery window is per-runner (S12d): cmd's `.jsonl` lands
/// late — measured ~175s — so it waits 240s while every other
/// runner keeps the 60s default. Inside its window a cmd miss
/// stays quiet; past it the attention names the real window.
#[test]
fn session_wait_is_per_runner() {
    let state = StudioState::default();
    for age in [SESSION_WAIT_MS, 120_000, 239_999] {
        assert!(
            session_event("actor-t1", "cmd", None, &state, 0, age).is_empty(),
            "cmd at {age}ms stays quiet"
        );
    }
    let raised = session_event("actor-t1", "cmd", None, &state, 0, 240_000);
    match raised.as_slice() {
        [EventKind::AttentionRaised { reason, detail, .. }] => {
            assert_eq!(reason, SESSION_NOT_FOUND);
            assert!(detail.contains("240s"), "{detail}");
        }
        other => panic!("expected one attention, got {other:?}"),
    }
    // A late find still clears an open attention as before.
    let cleared = session_event("actor-t1", "cmd", Some("s2".into()), &state, 0, 300_000);
    assert!(matches!(
        cleared.as_slice(),
        [EventKind::RoleSession { .. }]
    ));
}

/// The structured word (S12d): `waiting_for_person` is blocked —
/// the prompt kind is the markers' business, not the map's — a
/// `status.state` word maps straight, `error` is not a work state
/// (the rate-limit pass reads it), and a core that reports nothing
/// leaves the whole answer to the screen.
#[test]
fn structured_state_maps_the_reported_words() {
    use backlot_model::summary::Work;
    use hc_proto::terminal::Status;
    let st = |state: &str| crate::reconcile::LiveTerminal {
        status: Some(Status {
            state: state.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(structured_state(&st("working")), Some(Work::Working));
    assert_eq!(structured_state(&st("blocked")), Some(Work::Blocked));
    assert_eq!(structured_state(&st("idle")), Some(Work::Waiting));
    assert_eq!(structured_state(&st("error")), None);
    assert_eq!(structured_state(&st("something-new")), None);
    // The blocked flag wins even over a `working` word.
    let mut t = st("working");
    t.waiting_for_person = true;
    assert_eq!(structured_state(&t), Some(Work::Blocked));
    // A terminal reporting nothing leaves it to the screen.
    assert_eq!(structured_state(&Default::default()), None);
}

/// An attention from before `since_ms` — a previous life's — neither
/// unblocks a pending `(runner, folder)` pair nor suppresses this
/// life's own raise; the same attention raised in this life does
/// both.
#[test]
fn a_previous_lifes_attention_counts_for_nothing() {
    let dir_of = |name: &str| std::path::PathBuf::from(format!("/state/{name}"));
    let mut states = std::collections::BTreeMap::new();
    let mut one = studio("/repo");
    let mut relaunched = live("codex", None);
    relaunched.since_ms = 200;
    one.roles.insert("producer".into(), relaunched);
    one.attention.push(Attention {
        seq: 3,
        role: "producer".into(),
        reason: SESSION_NOT_FOUND.into(),
        detail: String::new(),
        open: false,
        ts_ms: 50,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    });
    states.insert("one".into(), one);
    // A previous life's raise never unblocks the pair…
    let blocked = discovery_blocked(&states, &dir_of);
    assert!(
        blocked.contains(&("codex".into(), "/repo".into())),
        "{blocked:?}"
    );
    // …nor suppresses this life's own raise.
    let state = &states["one"];
    let events = session_event("producer", "codex", None, state, 200, SESSION_WAIT_MS + 1);
    assert!(
        matches!(events.as_slice(), [EventKind::AttentionRaised { reason, .. }] if reason == SESSION_NOT_FOUND),
        "{events:?}"
    );
    // The same attention raised in this life does both.
    states.get_mut("one").unwrap().attention[0].ts_ms = 250;
    let blocked = discovery_blocked(&states, &dir_of);
    assert!(!blocked.contains(&("codex".into(), "/repo".into())));
    let state = &states["one"];
    assert!(session_event("producer", "codex", None, state, 200, SESSION_WAIT_MS + 1).is_empty());
}

/// The id turning up after the attention records `role.session` and
/// clears the open `session not found` in the same pass.
#[test]
fn a_late_found_id_clears_the_open_attention() {
    let mut state = StudioState::default();
    state.attention.push(Attention {
        seq: 7,
        role: "producer".into(),
        reason: SESSION_NOT_FOUND.into(),
        detail: String::new(),
        open: true,
        ts_ms: 100,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    });
    let events = session_event("producer", "codex", Some("s9".into()), &state, 0, 120_000);
    assert_eq!(
        events,
        vec![
            EventKind::RoleSession {
                role: "producer".into(),
                session_id: "s9".into(),
            },
            EventKind::AttentionCleared {
                target: 7,
                reason: Some("session found".into()),
            },
        ]
    );
}

#[tokio::test]
async fn watch_shared_cwd_agy_never_steals_producers_recorded_session() {
    use backlot_model::{EventBy, NewEvent};
    use hc_proto::client::Client;
    use hc_proto::codec::Reader;
    use hc_proto::frame::{Frame, Kind};
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let req: serde_json::Value = serde_json::from_slice(&hello).unwrap();
        assert_eq!(req["method"], "hello");
        write
            .write_all(
                serde_json::to_string(&json!({
                    "jsonrpc": "2.0", "id": 0,
                    "result": {
                        "generation": 1, "version": "fake-core 0.0",
                        "framed": true,
                        "core": {"id": "core-fake-1", "name": "fake-core"},
                        "methods": ["terminal.read", "terminal.keys", "terminal.send"],
                        "features": [],
                    }
                }))
                .unwrap()
                .as_bytes(),
            )
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        while let Ok(Some(frame)) = reader.read_frame().await {
            if frame.channel != 0 || frame.kind != Kind::Data {
                continue;
            }
            let req: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
            let result = match req["method"].as_str().unwrap_or("") {
                "terminal.read" => json!({"text": "", "complete": true, "how": "screen"}),
                _ => json!({}),
            };
            let reply = serde_json::to_vec(&json!({
                "jsonrpc": "2.0", "id": req["id"], "result": result,
            }))
            .unwrap();
            write
                .write_all(&Frame::data(0, reply).encode())
                .await
                .unwrap();
        }
    });
    let (r, w) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(r), Box::pin(w), None).await.unwrap();

    let dir = crate::test_support::TestDir::new("bl-watch-agy-shared");
    let home = dir.join("home");
    let repo = dir.join("repo");
    let sdir = crate::store::studio_dir(dir.path(), "acme-shop");
    let conv = home.join(".gemini/antigravity-cli/conversations");
    let cache = home.join(".gemini/antigravity-cli/cache");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&conv).unwrap();
    std::fs::create_dir_all(&cache).unwrap();

    let prod_id = "prod-conv-1111";
    let writer_id = "writer-conv-2222";
    let repo_str = repo.to_string_lossy().into_owned();
    std::fs::write(
        cache.join("last_conversations.json"),
        serde_json::json!({ repo_str.clone(): prod_id }).to_string(),
    )
    .unwrap();
    let prod_db = conv.join(format!("{prod_id}.db"));
    std::fs::write(&prod_db, format!("blob file://{repo_str}/ blob")).unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;

    let agy_actor = actor("agy");
    for (by, kind) in [
        (
            "user",
            EventKind::StudioCreated {
                studio_kind: None,
                title: "acme-shop".into(),
                repo: repo_str.clone(),
                members: Vec::new(),
                no_git: false,
                mode: StudioMode::Standard,
                roles: Box::new(RoleConfigs {
                    producer: agy_actor.clone(),
                    director: agy_actor.clone(),
                    writer: agy_actor.clone(),
                    supervisor: None,
                }),
                candidates: Vec::new(),
                rework_cap: 2,
                stall_limit_s: 600,
                nudge_after_s: 180,
                escalate_after_s: 600,
                check_env: Vec::new(),
                checks: Vec::new(),
                task_budget_s: None,
                check_timeout_s: None,
                verify_auto_allow: false,
                readonly_roots: Vec::new(),
                limits: Default::default(),
                max_actors: backlot_model::event::default_max_actors(),
                push: Default::default(),
                design_gate: backlot_model::event::DesignGate::Off,
                machine: None,
                compaction: Default::default(),
                park_after_s: backlot_model::park::default_park_after_s(),
            },
        ),
        (
            "stage",
            EventKind::RoleStarted {
                role: "producer".into(),
                terminal: Some("t-prod".into()),
                actor: Some(agy_actor.clone()),
                session_id: None,
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
        (
            "stage",
            EventKind::RoleSession {
                role: "producer".into(),
                session_id: prod_id.into(),
            },
        ),
        (
            "stage",
            EventKind::RoleStarted {
                role: "writer".into(),
                terminal: Some("t-writer".into()),
                actor: Some(agy_actor.clone()),
                session_id: None,
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
    ] {
        crate::store::append(&sdir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: NewEvent::new(EventBy::role(by), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }

    let mut stage = crate::daemon::Stage::for_test(client);
    stage.base = dir.path().to_path_buf();
    stage.state_dir = dir.path().to_string_lossy().into_owned();
    stage
        .env_vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());

    let term = |role: &str, addr: &str| crate::reconcile::LiveTerminal {
        name: format!("bl-acme-shop-{role}"),
        address: addr.into(),
        cwd: repo_str.clone(),
        labels: std::collections::BTreeMap::from([
            ("backlot.studio".into(), "acme-shop".into()),
            ("backlot.role".into(), role.into()),
        ]),
        ..Default::default()
    };
    let live = vec![term("producer", "t-prod"), term("writer", "t-writer")];

    // Before writer's own conversation exists, watch must return none (never steal prod_id).
    let state = crate::store::load_state(&sdir).unwrap();
    stage
        .watch("acme-shop", &sdir, &state, &live, now_ms + 500)
        .await
        .unwrap();
    let after_first = crate::store::load_state(&sdir).unwrap();
    assert_eq!(
        after_first.roles["writer"].session_id, None,
        "writer must never steal producer's recorded session id"
    );

    // Once writer's own conversation db lands later, watch discovers writer_id.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(
        conv.join(format!("{writer_id}.db")),
        format!("blob file://{repo_str}/ writer"),
    )
    .unwrap();
    stage
        .watch(
            "acme-shop",
            &sdir,
            &after_first,
            &live,
            now_ms + 500 + crate::watch::DISCOVERY_EVERY_MS,
        )
        .await
        .unwrap();
    let after_second = crate::store::load_state(&sdir).unwrap();
    assert_eq!(
        after_second.roles["writer"].session_id.as_deref(),
        Some(writer_id)
    );
}
