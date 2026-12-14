//! Tests for the pure pieces of `act`: the role-terminal
//! environment and the attention a refused launch owes.

use std::collections::BTreeMap;

use backlot_model::event::ActorIdentity;
use backlot_model::state::{Attention, StudioState};

use crate::act::{
    attention_open, labels, launch_cleared_events, role_env, start_event, work_area_cleared_events,
};
use crate::launch_telemetry::LaunchTelemetry;
use crate::reconcile::{RoleKind, Start};
use crate::runners::{Launch, Session};

fn start() -> Start {
    Start {
        role: "producer".into(),
        kind: RoleKind::Producer,
        task: None,
        terminal: "bl-acme-producer".into(),
        actor: ActorIdentity {
            runner: "devin".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
        },
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

/// `runner_env` values reach the terminal env — and nothing
/// else: not the labels, which are all the ledger and summary
/// could ever see.
#[test]
fn runner_env_reaches_env_and_nothing_else() {
    let start = start();
    let runner_env = BTreeMap::from([("HTTPS_PROXY".into(), "http://proxy:8080".into())]);
    let env = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/bin",
        BTreeMap::from([("ADAPTER".into(), "1".into())]),
        runner_env,
    );
    assert_eq!(env["HTTPS_PROXY"], "http://proxy:8080");
    assert_eq!(env["BACKLOT_ROLE"], "producer");
    // Structural variables still win over the runner's map.
    let runner_env = BTreeMap::from([("BACKLOT_ROLE".into(), "evil".into())]);
    let env = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/bin",
        BTreeMap::new(),
        runner_env,
    );
    assert_eq!(env["BACKLOT_ROLE"], "producer");
    let labels = serde_json::to_string(&labels("acme", &StudioState::default(), &start)).unwrap();
    assert!(!labels.contains("proxy"), "{labels}");
}

/// S9g: `BACKLOT_ROLE` is the ledger key — `actor-<task>-c<n>`, the
/// name the role's own appends record under — never the bare kind
/// name. A fresh cast gets `c1`, a recast `c2`, a resumed or
/// reopened `c1` keeps its key; `BACKLOT_TASK` stays the task.
#[test]
fn an_actor_terminal_gets_its_ledger_key() {
    let env_of = |start: &Start| {
        role_env(
            "acme-shop",
            start,
            "/state",
            "/exe",
            "/bin",
            BTreeMap::new(),
            BTreeMap::new(),
        )
    };
    let actor = |role: &str| Start {
        role: role.into(),
        kind: RoleKind::Actor,
        task: Some("t1".into()),
        terminal: "bl-acme-shop-t1".into(),
        ..start()
    };
    let env = env_of(&actor("actor-t1-c1"));
    assert_eq!(env["BACKLOT_ROLE"], "actor-t1-c1");
    assert_eq!(env["BACKLOT_TASK"], "t1");
    // A recast starts c2 under the same terminal name.
    assert_eq!(env_of(&actor("actor-t1-c2"))["BACKLOT_ROLE"], "actor-t1-c2");
    // A resume — recovered or reopened — keeps the recorded cast's key.
    for reason in ["recovered", "reopened"] {
        let mut held = actor("actor-t1-c1");
        held.resume = Some(crate::reconcile::Resume {
            session: "sess-1".into(),
            reason,
        });
        assert_eq!(
            env_of(&held)["BACKLOT_ROLE"],
            "actor-t1-c1",
            "a {reason} launch must keep the key"
        );
    }
    // A fixed role keeps its name.
    assert_eq!(env_of(&start())["BACKLOT_ROLE"], "producer");
}

/// `PATH` is the one structural variable a config may bend: a
/// configured value leads, the exe's own directory stays first;
/// no configured PATH keeps the stage's usual one.
#[test]
fn runner_env_path_leads_but_keeps_the_exe_dir() {
    let start = start();
    let runner_env = BTreeMap::from([("PATH".into(), "/opt/nvm/bin".into())]);
    let env = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/exe:/usr/bin",
        BTreeMap::new(),
        runner_env,
    );
    assert_eq!(
        env["PATH"],
        "/state/studios/acme/roles/producer/bin:/exe:/opt/nvm/bin"
    );
    let env = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/exe:/usr/bin",
        BTreeMap::new(),
        BTreeMap::new(),
    );
    assert_eq!(
        env["PATH"],
        "/state/studios/acme/roles/producer/bin:/exe:/usr/bin"
    );
}

#[test]
fn role_env_appends_git_config_without_clobbering() {
    let start = start();
    let fresh = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/exe:/usr/bin",
        BTreeMap::new(),
        BTreeMap::new(),
    );
    assert_eq!(fresh["GIT_CONFIG_COUNT"], "1");
    assert_eq!(fresh["GIT_CONFIG_KEY_0"], "core.hooksPath");
    assert_eq!(
        fresh["GIT_CONFIG_VALUE_0"],
        "/state/studios/acme/roles/producer/git-hooks"
    );

    let runner_env = BTreeMap::from([
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "user.name".into()),
        ("GIT_CONFIG_VALUE_0".into(), "alice".into()),
    ]);
    let appended = role_env(
        "acme",
        &start,
        "/state",
        "/exe",
        "/exe:/usr/bin",
        BTreeMap::new(),
        runner_env,
    );
    assert_eq!(appended["GIT_CONFIG_COUNT"], "2");
    assert_eq!(appended["GIT_CONFIG_KEY_0"], "user.name");
    assert_eq!(appended["GIT_CONFIG_VALUE_0"], "alice");
    assert_eq!(appended["GIT_CONFIG_KEY_1"], "core.hooksPath");
    assert_eq!(
        appended["GIT_CONFIG_VALUE_1"],
        "/state/studios/acme/roles/producer/git-hooks"
    );
}

/// A PATH the user config sets — where `hollywood setup` writes one —
/// reaches the launch env after the exe's directory, exactly as a
/// per-core `[runner_env]` PATH does.
#[test]
fn a_user_configs_runner_path_reaches_the_launch() {
    let dir = crate::test_support::TestDir::new("backlot-act-user-path");
    let user = "[runner_env.cmd]\nPATH = \"/opt/nvm/bin\"\n";
    let merged =
        crate::config::runner_env_layered_home(dir.path(), "", user, "cmd", dir.path()).unwrap();
    let env = role_env(
        "acme",
        &start(),
        "/state",
        "/exe",
        "/exe:/usr/bin",
        BTreeMap::new(),
        merged,
    );
    assert_eq!(
        env["PATH"],
        "/state/studios/acme/roles/producer/bin:/exe:/opt/nvm/bin"
    );
}

/// `launch refused` and every other raiser share the one open
/// attention per role and reason: a second identical raise is
/// suppressed, a different role or reason is not, and a cleared
/// attention never blocks the next raise.
#[test]
fn attention_is_deduped_per_role_and_reason() {
    let mut state = StudioState::default();
    state.attention.push(Attention {
        seq: 1,
        role: "producer".into(),
        reason: "launch refused".into(),
        detail: "terminal.run: taken: bl-acme-producer".into(),
        open: true,
        ts_ms: 0,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    });
    assert!(attention_open(&state, "producer", "launch refused"));
    assert!(!attention_open(&state, "director", "launch refused"));
    assert!(!attention_open(&state, "producer", "unknown runner"));
    state.attention[0].open = false;
    assert!(!attention_open(&state, "producer", "launch refused"));
}

/// A resume launch appends `role.resumed` with the requested session
/// — post-launch runners report no id on a resume, so `launch` has
/// none to give. A fresh start records `role.started` with whatever
/// the adapter chose.
#[test]
fn a_resume_launch_records_role_resumed_with_the_asked_session() {
    // Nothing to record: the same telemetry the adopt arms default to.
    let no_counts = LaunchTelemetry::default();
    let mut held = start();
    held.resume = Some(crate::reconcile::Resume {
        session: "sess-1".into(),
        reason: "reopened",
    });
    let launch = Launch {
        argv: vec!["runner".into()],
        env: BTreeMap::new(),
        // Codex and devin stay PostLaunch even on a resume.
        session: Session::PostLaunch,
        hooks: None,
        prep: None,
    };
    match start_event(&held, &launch, "t7", None, None, no_counts) {
        backlot_model::EventKind::RoleResumed {
            role,
            terminal,
            actor,
            session_id,
            reason,
            prompt_hash,
            prompt_bytes,
            compact_tokens,
            conversation_db_bytes,
            ..
        } => {
            assert_eq!(role, "producer");
            assert_eq!(terminal.as_deref(), Some("t7"));
            assert!(actor.is_some());
            assert_eq!(session_id.as_deref(), Some("sess-1"));
            assert_eq!(reason.as_deref(), Some("reopened"));
            assert_eq!(prompt_hash, None);
            // Default telemetry records nothing, as the adopt arms do.
            assert_eq!(prompt_bytes, None);
            assert_eq!(compact_tokens, None);
            assert_eq!(conversation_db_bytes, None);
        }
        other => panic!("a resume must record role.resumed, got {other:?}"),
    }

    let fresh = start();
    let launch = Launch {
        argv: vec!["runner".into()],
        env: BTreeMap::new(),
        session: Session::Chosen("chosen-1".into()),
        hooks: None,
        prep: None,
    };
    match start_event(
        &fresh,
        &launch,
        "t7",
        None,
        Some("deadbeef".into()),
        no_counts,
    ) {
        backlot_model::EventKind::RoleStarted {
            session_id,
            reason,
            prompt_hash,
            prompt_bytes,
            compact_tokens,
            ..
        } => {
            assert_eq!(session_id.as_deref(), Some("chosen-1"));
            assert_eq!(reason, None);
            assert_eq!(prompt_hash.as_deref(), Some("deadbeef"));
            assert_eq!(prompt_bytes, None);
            assert_eq!(compact_tokens, None);
        }
        other => panic!("a fresh start must record role.started, got {other:?}"),
    }

    // A fresh restart's start carries its own word.
    match start_event(&fresh, &launch, "t7", Some("restarted"), None, no_counts) {
        backlot_model::EventKind::RoleStarted { reason, .. } => {
            assert_eq!(reason.as_deref(), Some("restarted"));
        }
        other => panic!("a fresh restart must record role.started, got {other:?}"),
    }
}

/// When `workareas::ensure` succeeds on a later tick, any open
/// `work area failed` or `not a git repository` attention for that role
/// clears while unrelated roles or reasons stay open.
#[test]
fn work_area_cleared_events_clears_matching_open_attention() {
    let state = StudioState {
        attention: vec![
            Attention {
                seq: 3,
                role: "actor-t1-c1".into(),
                reason: crate::reasons::WORK_AREA_FAILED.into(),
                detail: "already exists".into(),
                open: true,
                ts_ms: 0,
                needs_user: false,
                cleared_reason: None,
                account: None,
                reset_at_ms: None,
            },
            Attention {
                seq: 4,
                role: "actor-t1-c1".into(),
                reason: "launch refused".into(),
                detail: "taken".into(),
                open: true,
                ts_ms: 0,
                needs_user: false,
                cleared_reason: None,
                account: None,
                reset_at_ms: None,
            },
            Attention {
                seq: 5,
                role: "actor-t2-c1".into(),
                reason: crate::reasons::WORK_AREA_FAILED.into(),
                detail: "other role".into(),
                open: true,
                ts_ms: 0,
                needs_user: false,
                cleared_reason: None,
                account: None,
                reset_at_ms: None,
            },
        ],
        ..StudioState::default()
    };
    let events = work_area_cleared_events(&state, "actor-t1-c1");
    assert_eq!(events.len(), 1);
    match &events[0] {
        backlot_model::EventKind::AttentionCleared { target, reason } => {
            assert_eq!(*target, 3);
            assert_eq!(reason.as_deref(), Some("work area ready"));
        }
        other => panic!("unexpected event {other:?}"),
    }
}

/// When a role finally starts or resumes after launch/prep refusals, open
/// launch/prep refusal attentions clear while unrelated runtime attentions stay
/// open.
#[test]
fn launch_cleared_events_clears_launch_and_prep_refusals_and_keeps_others() {
    let att = |seq: u64, role: &str, reason: &str| Attention {
        seq,
        role: role.into(),
        reason: reason.into(),
        detail: "d".into(),
        open: true,
        ts_ms: 0,
        needs_user: false,
        cleared_reason: None,
        account: None,
        reset_at_ms: None,
    };
    let state = StudioState {
        attention: vec![
            att(3, "actor-t1-c1", crate::reasons::LAUNCH_REFUSED),
            att(4, "actor-t1-c1", crate::reasons::PI_PREP_FAILED),
            att(5, "actor-t1-c1", crate::reasons::PERMISSION_PROMPT),
            att(6, "actor-t2-c1", crate::reasons::LAUNCH_REFUSED),
        ],
        ..StudioState::default()
    };
    let events = launch_cleared_events(&state, "actor-t1-c1", "role started");
    let targets: Vec<(u64, Option<&str>)> = events
        .iter()
        .map(|ev| match ev {
            backlot_model::EventKind::AttentionCleared { target, reason } => {
                (*target, reason.as_deref())
            }
            other => panic!("unexpected event {other:?}"),
        })
        .collect();
    assert_eq!(
        targets,
        vec![(3, Some("role started")), (4, Some("role started"))]
    );
}

/// S-02 regression: a non-fresh `role.restart` on a role with `session_id: None`
/// (e.g. a `PostLaunch` runner before session discovery) must stamp
/// `RoleStarted { reason: Some("restarted") }` so reducing it clears
/// `entry.restart` instead of entering an infinite close/start loop.
#[test]
fn non_fresh_restart_without_session_id_stamps_restarted_and_clears_request() {
    use backlot_model::event::{EventKind, RESTARTED};
    use backlot_model::state::{apply, replay};
    use backlot_model::testkit::{actor, ev, studio_kind};

    let mut state = replay(&[
        ev(1, "user", studio_kind()),
        ev(
            2,
            "stage",
            EventKind::RoleStarted {
                role: "producer".into(),
                terminal: Some("bl-acme-producer".into()),
                actor: Some(actor("a")),
                session_id: None,
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
        ev(
            3,
            "user",
            EventKind::RoleRestart {
                role: "producer".into(),
                fresh: false,
                reason: Some("stuck".into()),
            },
        ),
        ev(
            4,
            "stage",
            EventKind::RoleClosed {
                role: "producer".into(),
                reason: Some(RESTARTED.into()),
            },
        ),
    ]);
    assert!(state.roles["producer"].restart.is_some());
    assert!(state.roles["producer"].session_id.is_none());

    let reason = crate::act::start_reason_for(&state, "producer");
    assert_eq!(reason, Some(RESTARTED));

    let launch = Launch {
        argv: vec!["codex".into()],
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        prep: None,
        hooks: None,
    };
    let kind = start_event(
        &start(),
        &launch,
        "t2",
        reason,
        None,
        LaunchTelemetry::default(),
    );
    assert!(
        matches!(&kind, EventKind::RoleStarted { reason: Some(r), .. } if r == RESTARTED),
        "{kind:?}"
    );
    apply(&mut state, &ev(5, "stage", kind));
    assert!(
        state.roles["producer"].restart.is_none(),
        "RoleStarted(restarted) must clear entry.restart"
    );
}
