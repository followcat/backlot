//! End-to-end CLI tests for manual studio parking and its role guards.

use std::fs;
use std::path::Path;

use backlot_model::event::{DesignGate, EventKind};
use backlot_model::testkit as tk;
use backlot_model::{EventBy, NewEvent};

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store::{self, Pending};

fn free(env: &Env) -> Env {
    let mut vars = env.vars.clone();
    vars.remove("BACKLOT_STUDIO");
    Env { vars }
}

fn append_studio(base: &Path, studio: &str, role: &str, kind: EventKind) {
    let dir = store::studio_dir(base, studio);
    fs::create_dir_all(&dir).unwrap();
    store::append(&dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn seed_quiet(scratch: &Scratch) {
    let mut kind = tk::studio_kind();
    if let EventKind::StudioCreated {
        roles,
        candidates,
        design_gate,
        ..
    } = &mut kind
    {
        for r in [&mut roles.producer, &mut roles.director, &mut roles.writer] {
            r.runner = "fake".into();
        }
        for c in candidates.iter_mut() {
            c.runner = "fake".into();
        }
        *design_gate = DesignGate::Off;
    }
    append_studio(&scratch.dir, "acme-shop", "user", kind);
    append_studio(
        &scratch.dir,
        "acme-shop",
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "v1".into(),
        },
    );
}

fn state(scratch: &Scratch) -> backlot_model::state::StudioState {
    store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap()
}

#[test]
fn user_and_hollywood_park_and_unpark_while_roles_and_stage_are_refused() {
    let (scratch, env) = scratch();
    seed_quiet(&scratch);
    let cli = free(&env);

    let out = ok(
        &cli,
        "studio park --studio acme-shop --reason offline --as hollywood",
    );
    assert!(out.contains("studio.parked"), "{out}");
    let parked = state(&scratch).parked.expect("parked");
    assert_eq!(parked.by, "hollywood");
    assert_eq!(parked.reason.as_deref(), Some("offline"));
    assert_eq!(parked.quiet_since_ms, None);

    let out = ok(&cli, "studio unpark --studio acme-shop --as user");
    assert!(out.contains("studio.unparked"), "{out}");
    assert!(state(&scratch).parked.is_none());

    ok(&cli, "studio park --studio acme-shop");
    assert!(state(&scratch).parked.is_some());
    ok(&cli, "studio unpark --studio acme-shop");
    assert!(state(&scratch).parked.is_none());

    for role in [
        "producer",
        "director",
        "writer",
        "supervisor",
        "actor-t1-c1",
        "stage",
    ] {
        for sub in ["park --reason no", "unpark"] {
            let msg = refused(
                &cli,
                &format!("studio {sub} --studio acme-shop --as {role}"),
            );
            assert!(msg.contains("user or hollywood"), "{role} {sub}: {msg}");
        }
    }
}

#[test]
fn manual_park_refuses_a_running_actor_by_name_but_not_a_person_step() {
    let (scratch, env) = scratch();
    seed_quiet(&scratch);
    let cli = free(&env);
    append_studio(
        &scratch.dir,
        "acme-shop",
        "director",
        tk::task_created("t1", "feature", 1),
    );
    let mut cast_actor = tk::actor("a");
    cast_actor.runner = "fake".into();
    append_studio(
        &scratch.dir,
        "acme-shop",
        "director",
        EventKind::TaskCast {
            task: "t1".into(),
            candidate: "actor-a".into(),
            actor: cast_actor,
            reason: "picked".into(),
            priority: None,
            tier_override: false,
        },
    );
    let msg = refused(&cli, "studio park --studio acme-shop");
    assert!(msg.contains("actor-t1-c1"), "{msg}");

    // With no cast the task owes the director, so that role-owned step also refuses.
    let (scratch2, env2) = crate::cli_testkit::scratch();
    seed_quiet(&scratch2);
    let cli2 = free(&env2);
    append_studio(
        &scratch2.dir,
        "acme-shop",
        "director",
        tk::task_created("t1", "feature", 1),
    );
    let msg = refused(&cli2, "studio park --studio acme-shop");
    assert!(msg.contains("cast t1"), "{msg}");
}

#[test]
fn cast_idle_zero_lists_in_dry_run_and_bad_values_refuse() {
    let (scratch, env) = scratch();
    seed_quiet(&scratch);
    let cli = free(&env);

    let shown = ok(&cli, "studio cast show --studio acme-shop");
    assert!(shown.contains("park_after_s = 1800"), "{shown}");
    let off = shown.replacen("park_after_s = 1800", "park_after_s = 0", 1);
    let off_path = fixture(&scratch, "cast-off.toml", &off);
    let before = store::load_events(&store::studio_dir(&scratch.dir, "acme-shop"))
        .unwrap()
        .0
        .len();
    let out = ok(
        &cli,
        &format!("studio cast set --studio acme-shop --file {off_path} --dry-run"),
    );
    assert!(
        out.contains("idle.park_after_s 1800 → 0"),
        "dry-run diff: {out}"
    );
    let after = store::load_events(&store::studio_dir(&scratch.dir, "acme-shop"))
        .unwrap()
        .0
        .len();
    assert_eq!(before, after, "dry run records nothing");

    for bad in [1, 299, 86_401] {
        let text = shown.replacen("park_after_s = 1800", &format!("park_after_s = {bad}"), 1);
        let path = fixture(&scratch, &format!("cast-bad-{bad}.toml"), &text);
        let msg = usage(
            &cli,
            &format!("studio cast set --studio acme-shop --file {path} --dry-run"),
        );
        assert!(msg.contains("idle.park_after_s"), "{bad}: {msg}");
    }
}
