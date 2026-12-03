//! Studio kinds at the CLI: `studio new --kind` records the kind and
//! `status` shows it; `studio.kind` is the person's or the producer's,
//! and a writer or an actor is refused.

use backlot_model::event::{EventKind, StudioKind};

use crate::cli_testkit::*;

#[test]
fn studio_new_kind_records_it_and_status_shows_it() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast} --kind fix"),
    );
    let (events, _) =
        crate::store::load_events(&crate::store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    match &events[0].kind {
        EventKind::StudioCreated { studio_kind, .. } => {
            assert_eq!(*studio_kind, Some(StudioKind::Fix))
        }
        other => panic!("wrong event: {other:?}"),
    }
    let status = ok(&env, "status");
    assert!(status.contains("kind fix"), "{status}");
}

#[test]
fn a_bad_kind_is_a_usage_error() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    let msg = usage(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast} --kind bogus"),
    );
    assert!(msg.contains("bad --kind"), "{msg}");
}

#[test]
fn studio_kind_is_the_persons_or_the_producers() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );

    // The person changes it.
    ok(&env, "studio kind --kind feature --reason agreed --as user");
    let status = ok(&env, "status");
    assert!(status.contains("kind feature"), "{status}");

    // The producer writes down what the person agreed, citing it.
    let args: Vec<String> = [
        "studio",
        "kind",
        "--kind",
        "investigate",
        "--reason",
        "Binding: #12 the person chose investigate",
        "--as",
        "producer",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    match crate::cli_testkit::run_no_role_ancestor(&args, &env) {
        Ok(_) => {}
        Err(e) => panic!("producer studio kind refused: {e:?}"),
    }
    let status = ok(&env, "status");
    assert!(status.contains("kind investigate"), "{status}");

    // The producer chooses the kind itself: no citation of the person's
    // agreement is needed.
    ok(
        &env,
        "studio kind --kind fix --reason the-ask-is-a-bug --as producer",
    );
    let status = ok(&env, "status");
    assert!(status.contains("kind fix"), "{status}");

    // A writer and an actor may not.
    let writer = refused(
        &env,
        "studio kind --kind review --reason agreed --as writer",
    );
    assert!(writer.contains("cannot do this"), "{writer}");
    let actor = refused(
        &env,
        "studio kind --kind review --reason agreed --as actor-t1-c1",
    );
    assert!(actor.contains("cannot do this"), "{actor}");

    let (events, _) =
        crate::store::load_events(&crate::store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(events.iter().any(|e| matches!(
        e.kind,
        EventKind::StudioKindSet {
            studio_kind: StudioKind::Investigate,
            ..
        }
    )));
    assert!(!events.iter().any(|e| matches!(
        e.kind,
        EventKind::StudioKindSet {
            studio_kind: StudioKind::Review,
            ..
        }
    )));
}
