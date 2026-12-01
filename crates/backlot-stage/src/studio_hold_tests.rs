//! End-to-end stage tests for `studio hold`/`unhold` CLI, role refusals,
//! `finish-studio` card proposal/apply/refusals/staleness, and scorecard write.

use std::fs;
use std::path::Path;

use backlot_model::event::{DesignGate, EventKind, TaskStateChange};
use backlot_model::hollywood::{CardAction, CardBase, CardState, HollywoodState};
use backlot_model::testkit as tk;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::daemon::Stage;
use crate::draft_tests::FAKE_CAST;
use crate::store::{self, Pending};

fn free(env: &Env) -> Env {
    let mut vars = env.vars.clone();
    vars.remove("BACKLOT_STUDIO");
    Env { vars }
}

fn fake_studio(scratch: &Scratch, env: &Env) {
    let cast = fixture(scratch, "studio.toml", FAKE_CAST);
    ok(
        env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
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

fn seed_ready_studio(scratch: &Scratch) {
    let mut kind = tk::studio_kind();
    if let EventKind::StudioCreated {
        roles, design_gate, ..
    } = &mut kind
    {
        for r in [&mut roles.producer, &mut roles.director, &mut roles.writer] {
            r.runner = "fake".into();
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
    append_studio(
        &scratch.dir,
        "acme-shop",
        "director",
        tk::task_created("t1", "feature", 1),
    );
    append_studio(
        &scratch.dir,
        "acme-shop",
        "user",
        tk::task_state("t1", TaskStateChange::Abandoned, "done"),
    );
}

fn hstate(scratch: &Scratch) -> HollywoodState {
    store::load_hstate(&store::hollywood_dir(&scratch.dir)).unwrap()
}

fn run_hcards(base: &Path) {
    let hdir = store::hollywood_dir(base);
    let rt = crate::link::runtime().unwrap();
    let stage = rt.block_on(async {
        let (core_side, client_side) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(core_side);
            let mut reader = Reader::new(read);
            let hello = reader.read_line().await.unwrap().unwrap();
            let request: Value = serde_json::from_slice(&hello).unwrap();
            let reply = serde_json::to_vec(&json!({
                "jsonrpc": "2.0", "id": request["id"],
                "result": {
                    "generation": 1, "version": "fake-core 0.0",
                    "framed": true,
                    "core": {"id": "core-fake-1", "name": "fake-core"},
                    "methods": [], "features": [],
                }
            }))
            .unwrap();
            write.write_all(&reply).await.unwrap();
            write.write_all(b"\n").await.unwrap();
            while let Ok(Some(_)) = reader.read_frame().await {}
        });
        let (read, write) = tokio::io::split(client_side);
        let client = Client::open(Box::pin(read), Box::pin(write), None)
            .await
            .unwrap();
        let mut stage = Stage::for_test(client);
        stage.base = base.to_path_buf();
        stage
    });
    stage.hcards(&hdir).unwrap();
}

#[test]
fn user_and_hollywood_hold_and_unhold_while_studio_roles_are_refused() {
    let (scratch, env) = scratch();
    seed_ready_studio(&scratch);
    let hw = free(&env);

    // Hollywood may hold and unhold a studio.
    let out = ok(
        &hw,
        "studio hold --studio acme-shop --reason keep-open --as hollywood",
    );
    assert!(out.contains("studio.held"), "{out}");
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(state.held);

    let out = ok(&hw, "studio unhold --studio acme-shop --as user");
    assert!(out.contains("studio.unheld"), "{out}");
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(!state.held);

    // Omitting `--as` defaults to `user`.
    ok(&hw, "studio hold --studio acme-shop");
    assert!(
        store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
            .unwrap()
            .held
    );
    ok(&hw, "studio unhold --studio acme-shop");
    assert!(
        !store::load_state(&store::studio_dir(&scratch.dir, "acme-shop"))
            .unwrap()
            .held
    );

    // Every studio role is refused, naming who can.
    for role in [
        "producer",
        "director",
        "writer",
        "supervisor",
        "actor-t1-c1",
        "stage",
    ] {
        for sub in ["hold --reason no", "unhold"] {
            let msg = refused(&hw, &format!("studio {sub} --studio acme-shop --as {role}"));
            assert!(
                msg.contains("the user or hollywood can"),
                "{role} on {sub}: {msg}"
            );
        }
    }
    let bare = refused(&hw, "studio hold --studio acme-shop --as actor");
    assert!(bare.contains("actor-<task>-c<n>"), "{bare}");

    // Machine-role token branch refuses cleanly as well.
    let mut tok_vars = hw.vars.clone();
    tok_vars.insert("BACKLOT_ROLE_TOKEN".into(), "tok-1".into());
    tok_vars.insert("BACKLOT_ROLE".into(), "producer".into());
    tok_vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    let tok_env = Env { vars: tok_vars };
    let msg = refused(&tok_env, "studio hold --reason no");
    assert!(msg.contains("the user or hollywood can"), "{msg}");
}

#[test]
fn finish_studio_card_proposes_renders_and_applies_same_as_studio_finish() {
    let (scratch, env) = scratch();
    seed_ready_studio(&scratch);
    let hw = free(&env);

    let proposed = ok(
        &hw,
        "hollywood propose finish-studio --studio acme-shop --why shipped --as hollywood",
    );
    assert!(proposed.contains("finish studio acme-shop"), "{proposed}");

    let hs = hstate(&scratch);
    let c1 = hs.cards.get(&1).expect("card 1");
    assert_eq!(
        c1.action,
        CardAction::FinishStudio {
            studio: "acme-shop".into()
        }
    );
    assert_eq!(c1.base, CardBase::StudioNotFinished { tasks: 1 });

    // `card list` / `card show` render "finish studio acme-shop".
    let shown = ok(&hw, "card show c1");
    assert!(shown.contains("finish studio acme-shop"), "{shown}");

    ok(&hw, "card apply c1 --as user");
    run_hcards(&scratch.dir);

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let state = store::load_state(&sdir).unwrap();
    let fin = state.finished.expect("studio.finished recorded");
    assert_eq!(fin.reason, "shipped");
    assert!(
        sdir.join("scorecard.json").is_file(),
        "finish writes scorecard.json"
    );

    let hs = hstate(&scratch);
    assert_eq!(hs.cards[&1].state, CardState::Done);

    // Crash/restart idempotency: second pass appends nothing and keeps CardState::Done.
    let before = store::load_events(&sdir).unwrap().0.len();
    run_hcards(&scratch.dir);
    let after = store::load_events(&sdir).unwrap().0.len();
    assert_eq!(before, after);
}

#[test]
fn finish_studio_card_mirrors_finish_refusals_and_staleness() {
    // Empty studio -> NothingBuilt on apply, exact same refusal as `studio finish`.
    let (scratch_empty, env_empty) = scratch();
    fake_studio(&scratch_empty, &env_empty);
    let hw_empty = free(&env_empty);
    ok(
        &hw_empty,
        "hollywood propose finish-studio --studio acme-shop --why early --as hollywood",
    );
    ok(&hw_empty, "card apply c1 --as user");
    run_hcards(&scratch_empty.dir);
    let c1 = &hstate(&scratch_empty).cards[&1];
    assert_eq!(c1.state, CardState::Failed);
    assert!(c1.detail.contains("nothing was built"), "{}", c1.detail);

    // Finished studio -> refused at propose time.
    let (scratch_fin, _) = scratch();
    seed_ready_studio(&scratch_fin);
    let hw_fin = Env {
        vars: [(
            "BACKLOT_STATE_DIR".into(),
            scratch_fin.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    ok(
        &hw_fin,
        "studio finish --studio acme-shop --reason manual --as user",
    );
    let msg = refused(
        &hw_fin,
        "hollywood propose finish-studio --studio acme-shop --why again --as hollywood",
    );
    assert!(msg.contains("already finished"), "{msg}");
    assert!(hstate(&scratch_fin).cards.is_empty());

    // Finish outside the card -> card goes stale.
    let (scratch_stale_fin, _) = scratch();
    seed_ready_studio(&scratch_stale_fin);
    let hw_stale_fin = Env {
        vars: [(
            "BACKLOT_STATE_DIR".into(),
            scratch_stale_fin.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    ok(
        &hw_stale_fin,
        "hollywood propose finish-studio --studio acme-shop --why shipped --as hollywood",
    );
    ok(
        &hw_stale_fin,
        "studio finish --studio acme-shop --reason manual --as user",
    );
    ok(&hw_stale_fin, "card apply c1 --as user");
    run_hcards(&scratch_stale_fin.dir);
    let card_sf = &hstate(&scratch_stale_fin).cards[&1];
    assert_eq!(card_sf.state, CardState::Stale);

    // New task added after propose -> card goes stale.
    let (scratch_task, _) = scratch();
    seed_ready_studio(&scratch_task);
    let hw_task = Env {
        vars: [(
            "BACKLOT_STATE_DIR".into(),
            scratch_task.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    ok(
        &hw_task,
        "hollywood propose finish-studio --studio acme-shop --why shipped --as hollywood",
    );
    append_studio(
        &scratch_task.dir,
        "acme-shop",
        "director",
        tk::task_created("t2", "fix", 1),
    );
    ok(&hw_task, "card apply c1 --as user");
    run_hcards(&scratch_task.dir);
    let card_t = &hstate(&scratch_task).cards[&1];
    assert_eq!(card_t.state, CardState::Stale);
    assert!(
        card_t.detail.contains("new tasks"),
        "expected stale reason naming new tasks: {}",
        card_t.detail
    );
}
