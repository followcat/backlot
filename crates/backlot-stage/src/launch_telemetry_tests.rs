//! Launch telemetry population (req v8 item 4, AD-73): the prompt byte
//! length, the effective compaction threshold, and the resume-only
//! conversation database size — counts only, never a path or prompt text.

use std::collections::BTreeMap;

use backlot_model::event::ActorIdentity;
use backlot_model::state::StudioState;

use crate::act::{hub_prompt, launch_counts, start_event};
use crate::launch_telemetry::{LaunchTelemetry, conversation_db_bytes};
use crate::reconcile::{RoleKind, Start};
use crate::runners::{Launch, Session};
use crate::test_support::TestDir;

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

fn launch(session: Session) -> Launch {
    Launch {
        argv: vec!["runner".into()],
        env: BTreeMap::new(),
        session,
        hooks: None,
        prep: None,
    }
}

/// A temp home holding one agy conversation database.
fn canary_home(id: &str) -> TestDir {
    let home = TestDir::new("backlot-launch-telemetry");
    let conversations = home.join(".gemini/antigravity-cli/conversations");
    std::fs::create_dir_all(&conversations).unwrap();
    std::fs::write(conversations.join(format!("{id}.db")), vec![0u8; 4_096]).unwrap();
    home
}

#[test]
fn a_resumed_agy_conversation_db_records_its_byte_length() {
    let home = canary_home("conv-1");
    assert_eq!(
        conversation_db_bytes("agy", Some(&home), Some("conv-1")),
        Some(4_096)
    );
}

#[test]
fn a_missing_conversation_db_records_none() {
    let home = canary_home("conv-1");
    assert_eq!(
        conversation_db_bytes("agy", Some(&home), Some("conv-2")),
        None
    );
}

#[test]
fn another_runner_records_no_conversation_db() {
    let home = canary_home("conv-1");
    assert_eq!(
        conversation_db_bytes("pi", Some(&home), Some("conv-1")),
        None
    );
    assert_eq!(conversation_db_bytes("agy", None, Some("conv-1")), None);
    assert_eq!(conversation_db_bytes("agy", Some(&home), None), None);
}

#[test]
fn an_unsupported_conversation_db_records_none() {
    let home = canary_home("conv-1");
    // The id must be a plain stem: no separator and no `..`.
    assert_eq!(
        conversation_db_bytes("agy", Some(&home), Some("../conv-1")),
        None
    );
    assert_eq!(
        conversation_db_bytes("agy", Some(&home), Some("nested/conv-1")),
        None
    );
    // A directory named like the database is no readable database.
    let conversations = home.join(".gemini/antigravity-cli/conversations");
    std::fs::create_dir(conversations.join("conv-2.db")).unwrap();
    assert_eq!(
        conversation_db_bytes("agy", Some(&home), Some("conv-2")),
        None
    );
}

/// The launch events carry the counts already known at launch: the
/// rendered prompt's byte length and the effective compaction threshold.
#[test]
fn a_launch_records_prompt_and_compaction_counts() {
    let fresh = start();
    let telemetry = LaunchTelemetry {
        prompt_bytes: Some(2_048),
        compact_tokens: Some(220_000),
        conversation_db_bytes: None,
    };
    match start_event(
        &fresh,
        &launch(Session::Chosen("chosen-1".into())),
        "t7",
        None,
        None,
        telemetry,
    ) {
        backlot_model::EventKind::RoleStarted {
            prompt_bytes,
            compact_tokens,
            ..
        } => {
            assert_eq!(prompt_bytes, Some(2_048));
            assert_eq!(compact_tokens, Some(220_000));
        }
        other => panic!("a fresh start must record role.started, got {other:?}"),
    }
}

/// A resume additionally records the resumed conversation database's
/// byte length; a fresh start has no such database.
#[test]
fn a_resumed_launch_records_its_conversation_db_bytes() {
    let mut held = start();
    held.resume = Some(crate::reconcile::Resume {
        session: "sess-1".into(),
        reason: "recovered",
    });
    let telemetry = LaunchTelemetry {
        prompt_bytes: Some(512),
        compact_tokens: Some(160_000),
        conversation_db_bytes: Some(3_400_000),
    };
    match start_event(
        &held,
        &launch(Session::PostLaunch),
        "t7",
        None,
        None,
        telemetry,
    ) {
        backlot_model::EventKind::RoleResumed {
            prompt_bytes,
            compact_tokens,
            conversation_db_bytes,
            ..
        } => {
            assert_eq!(prompt_bytes, Some(512));
            assert_eq!(compact_tokens, Some(160_000));
            assert_eq!(conversation_db_bytes, Some(3_400_000));
        }
        other => panic!("a resume must record role.resumed, got {other:?}"),
    }
}

/// A resume whose prompt render fails keeps every prompt count `None` —
/// the launch still proceeds, and no telemetry claims a prompt that was
/// never rendered.
#[test]
fn a_resume_whose_prompt_render_fails_records_no_prompt_counts() {
    let dir = TestDir::new("backlot-act-prompt");
    // A file where the render wants its directory makes the render fail.
    std::fs::write(dir.join("prompts"), b"occupied").unwrap();
    let mut held = start();
    held.role = "actor-t1-c1".into();
    held.kind = RoleKind::Actor;
    held.resume = Some(crate::reconcile::Resume {
        session: "sess-1".into(),
        reason: "reopened",
    });
    let hub = hub_prompt(&dir, "acme", &held, &StudioState::default()).unwrap();
    assert_eq!(hub.bytes, None);
    assert_eq!(hub.hash, None);
    let telemetry = LaunchTelemetry {
        prompt_bytes: hub.bytes,
        compact_tokens: Some(160_000),
        conversation_db_bytes: None,
    };
    match start_event(
        &held,
        &launch(Session::PostLaunch),
        "t7",
        None,
        hub.hash,
        telemetry,
    ) {
        backlot_model::EventKind::RoleResumed { prompt_bytes, .. } => {
            assert_eq!(prompt_bytes, None)
        }
        other => panic!("a resume must record role.resumed, got {other:?}"),
    }
}

/// A hub resume reads the resumed agy conversation database under the
/// resolved home; a machine role's database lives on the machine and is
/// never read from the hub.
#[test]
fn a_hub_resume_records_its_agy_conversation_db_bytes() {
    let home = canary_home("sess-1");
    let mut held = start();
    held.actor.runner = "agy".into();
    held.resume = Some(crate::reconcile::Resume {
        session: "sess-1".into(),
        reason: "recovered",
    });
    let counts = launch_counts(&held, Some(512), Some(160_000), false, Some(home.path()));
    assert_eq!(counts.prompt_bytes, Some(512));
    assert_eq!(counts.compact_tokens, Some(160_000));
    assert_eq!(counts.conversation_db_bytes, Some(4_096));

    let on_machine = launch_counts(&held, Some(512), Some(160_000), true, Some(home.path()));
    assert_eq!(on_machine.conversation_db_bytes, None);

    held.resume = None;
    let fresh = launch_counts(&held, Some(512), Some(160_000), false, Some(home.path()));
    assert_eq!(fresh.conversation_db_bytes, None);
    // A runner with no compaction control records no threshold.
    let no_control = launch_counts(&held, Some(512), None, false, Some(home.path()));
    assert_eq!(no_control.compact_tokens, None);
}

/// The counts are event-only telemetry: they never change the role a
/// replay reduces from the launch event.
#[test]
fn launch_telemetry_counts_do_not_alter_the_reduced_role() {
    let fresh = start();
    let plain = start_event(
        &fresh,
        &launch(Session::Chosen("chosen-1".into())),
        "t7",
        None,
        None,
        LaunchTelemetry::default(),
    );
    let counted = start_event(
        &fresh,
        &launch(Session::Chosen("chosen-1".into())),
        "t7",
        None,
        None,
        LaunchTelemetry {
            prompt_bytes: Some(2_048),
            compact_tokens: Some(160_000),
            conversation_db_bytes: Some(3_400_000),
        },
    );
    let without_counts =
        backlot_model::reduce::replay(&[backlot_model::testkit::ev(4, "stage", plain)]);
    let with_counts =
        backlot_model::reduce::replay(&[backlot_model::testkit::ev(4, "stage", counted)]);
    assert_eq!(without_counts, with_counts);
}
