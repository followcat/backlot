//! C2B-12 cancel semantics: only a proposed (`open`) card can be
//! cancelled. An applied or running outward card keeps its in-flight
//! child until the child's real terminal outcome is recorded, and a
//! legacy `card.cancelled` event never turns that outcome into `Denied`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use backlot_model::EventBy;
use backlot_model::event::OutwardOutcome;
use backlot_model::hollywood::{CardState, HollywoodEvent, HollywoodKind, NewHollywoodEvent};

use crate::checkrun::{CheckChild, PollOut};
use crate::cli_testkit::{ok, refused, scratch};
use crate::hwood_tests::running;
use crate::outward_exec_tests::{dummy_stage, setup_studio};
use crate::store;

/// A child that completes only when the test hands it a result — the
/// local stand-in for a remote `machine.exec` that is still running.
struct DelayedChild {
    result: Arc<Mutex<Option<PollOut>>>,
    killed: Arc<Mutex<bool>>,
}

impl CheckChild for DelayedChild {
    fn poll(&mut self) -> Option<PollOut> {
        self.result.lock().unwrap().take()
    }

    fn term(&mut self) {}

    fn kill(&mut self) {
        *self.killed.lock().unwrap() = true;
    }
}

fn delayed_child() -> (Arc<Mutex<Option<PollOut>>>, Arc<Mutex<bool>>) {
    (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(false)))
}

fn spawn_delayed(
    stage: &mut crate::daemon::Stage,
    result: &Arc<Mutex<Option<PollOut>>>,
    killed: &Arc<Mutex<bool>>,
) {
    let result = Arc::clone(result);
    let killed = Arc::clone(killed);
    stage.spawn_outward = Box::new(move |_, _, _, _| {
        Ok(Box::new(DelayedChild {
            result: Arc::clone(&result),
            killed: Arc::clone(&killed),
        }))
    });
}

fn completions(sdir: &Path, card: u64) -> Vec<OutwardOutcome> {
    store::load_state(sdir)
        .unwrap()
        .outward_completions
        .iter()
        .filter(|c| c.card == card)
        .map(|c| c.outcome)
        .collect()
}

fn has_cancelled(events: &[HollywoodEvent], card: u64) -> bool {
    events
        .iter()
        .any(|e| matches!(&e.kind, HollywoodKind::CardCancelled { card: c, .. } if *c == card))
}

/// Append a historical `card.cancelled` line straight to the ledger,
/// as an older backlot could have left it: replay never validates, so
/// this reaches a cancelled card whose outward child already started.
fn append_legacy_cancel(hdir: &Path, card: u64) {
    let ledger = hdir.join("events.jsonl");
    let text = fs::read_to_string(&ledger).unwrap();
    let last: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    let seq = last["seq"].as_u64().unwrap() + 1;
    let ts_ms = last["ts_ms"].as_u64().unwrap() + 1;
    let event = NewHollywoodEvent::new(
        EventBy::doc("user"),
        HollywoodKind::CardCancelled {
            card,
            reason: "legacy cancel".into(),
        },
    )
    .stamp(seq, ts_ms);
    let mut file = fs::OpenOptions::new().append(true).open(&ledger).unwrap();
    writeln!(file, "{}", serde_json::to_string(&event).unwrap()).unwrap();
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_proposed_outward_card_can_still_be_cancelled() {
    let (scratch, role_env, user_env, _bare, _work, _sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let stage = rt.block_on(dummy_stage(&scratch.dir));
    ok(
        &role_env,
        "ask --run --why wait_release -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    let out = ok(&user_env, "card cancel c1 --reason wait_for_qa");
    assert!(out.contains("card.cancelled c1"), "{out}");
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Cancelled
    );
}

#[test]
fn an_applied_outward_card_refuses_cancel_and_keeps_the_card() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let stage = rt.block_on(dummy_stage(&scratch.dir));
    ok(
        &role_env,
        "ask --run --why late_release -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Applied
    );

    let msg = refused(&user_env, "card cancel c1 --reason too_late");
    assert!(msg.contains("cannot safely abort"), "{msg}");
    assert!(msg.contains("in-flight or remote subprocess"), "{msg}");
    assert!(msg.contains("Succeeded, Failed or TimedOut"), "{msg}");
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Applied,
        "a refused cancel leaves the card applied"
    );
    assert!(completions(&sdir, 1).is_empty());
    let (events, _) = store::load_hevents(&hdir).unwrap();
    assert!(!has_cancelled(&events, 1), "{events:?}");
}

#[test]
fn an_applied_non_outward_card_refuses_cancel_explicitly() {
    let (scratch, env) = scratch();
    running(&scratch, &env);
    ok(
        &env,
        "hollywood propose pause --studio acme-shop --task t1 --why looping --as hollywood",
    );
    ok(&env, "card apply c1");
    let msg = refused(&env, "card cancel c1 --reason never-mind");
    assert!(msg.contains("already applied"), "{msg}");
    assert!(
        msg.contains("only a proposed (not yet applied) card"),
        "{msg}"
    );
    assert_eq!(
        store::load_hstate(&store::hollywood_dir(&scratch.dir))
            .unwrap()
            .cards[&1]
            .state,
        CardState::Applied
    );
}

#[test]
fn a_running_outward_card_polls_to_its_real_outcome() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let mut stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.env_vars = BTreeMap::from([(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    )]);
    let (result, killed) = delayed_child();
    spawn_delayed(&mut stage, &result, &killed);

    ok(
        &role_env,
        "ask --run --why slow_release -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");

    stage.hcards_at(&hdir, 1_000).unwrap();
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Applied
    );
    let msg = refused(&user_env, "card cancel c1 --reason too_late");
    assert!(msg.contains("cannot safely abort"), "{msg}");
    stage.hcards_at(&hdir, 1_100).unwrap();
    assert!(completions(&sdir, 1).is_empty(), "still running");

    *result.lock().unwrap() = Some(PollOut {
        code: Some(0),
        output: b"push ok\n".to_vec(),
    });
    stage.hcards_at(&hdir, 1_200).unwrap();
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Done
    );
    assert_eq!(completions(&sdir, 1), vec![OutwardOutcome::Succeeded]);
    assert!(!*killed.lock().unwrap(), "the run was never dropped");
}

#[test]
fn a_legacy_cancelled_run_records_its_real_outcome_not_denied() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let mut stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.env_vars = BTreeMap::from([(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    )]);
    let (result, killed) = delayed_child();
    spawn_delayed(&mut stage, &result, &killed);

    ok(
        &role_env,
        "ask --run --why legacy_release -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");
    stage.hcards_at(&hdir, 1_000).unwrap();

    append_legacy_cancel(&hdir, 1);
    stage.hcards_at(&hdir, 1_100).unwrap();
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Cancelled
    );
    assert!(
        completions(&sdir, 1).is_empty(),
        "an active run is not turned into Denied"
    );
    assert!(!*killed.lock().unwrap(), "the run was never killed");

    *result.lock().unwrap() = Some(PollOut {
        code: Some(1),
        output: b"remote rejected\n".to_vec(),
    });
    stage.hcards_at(&hdir, 1_200).unwrap();
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Cancelled,
        "the historical cancellation still stands"
    );
    assert_eq!(completions(&sdir, 1), vec![OutwardOutcome::Failed]);
    assert!(!*killed.lock().unwrap(), "the run finished on its own");
}

#[test]
fn a_same_tick_completion_wins_over_a_legacy_cancellation() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let mut stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.env_vars = BTreeMap::from([(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    )]);
    let (result, killed) = delayed_child();
    spawn_delayed(&mut stage, &result, &killed);

    ok(
        &role_env,
        "ask --run --why raced_release -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");
    stage.hcards_at(&hdir, 1_000).unwrap();

    *result.lock().unwrap() = Some(PollOut {
        code: Some(0),
        output: b"push ok\n".to_vec(),
    });
    append_legacy_cancel(&hdir, 1);
    stage.hcards_at(&hdir, 1_100).unwrap();
    assert_eq!(completions(&sdir, 1), vec![OutwardOutcome::Succeeded]);
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Cancelled,
        "the historical cancellation still stands"
    );
    assert!(!*killed.lock().unwrap(), "the completed run was kept");
}

/// H-17: when multiple outward cards complete in the same `poll_outward_running`
/// tick and Hollywood's ledger append fails, EVERY finished card still writes
/// its log and studio `outward.completed` record, and once Hollywood's ledger
/// recovers, the next tick closes every card via `preflight_outward_done`
/// without re-spawning any command.
#[test]
fn h17_multi_card_completion_survives_hollywood_append_failure_without_double_spawn() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let mut stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.env_vars = BTreeMap::from([(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    )]);

    let res1 = Arc::new(Mutex::new(None));
    let res2 = Arc::new(Mutex::new(None));
    let spawns = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let r1 = Arc::clone(&res1);
    let r2 = Arc::clone(&res2);
    let sp = Arc::clone(&spawns);
    stage.spawn_outward = Box::new(move |_, args, _, _| {
        let mut list = sp.lock().unwrap();
        let idx = list.len();
        list.push(args.to_vec());
        let slot = if idx == 0 {
            Arc::clone(&r1)
        } else {
            Arc::clone(&r2)
        };
        Ok(Box::new(DelayedChild {
            result: slot,
            killed: Arc::new(Mutex::new(false)),
        }))
    });

    // Propose and apply two distinct outward cards in the same studio.
    ok(
        &role_env,
        "ask --run --why push_one -- git push origin HEAD:main",
    );
    ok(
        &role_env,
        "ask --run --why push_two -- git push origin HEAD:release",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");
    ok(&user_env, "card apply c2");

    // Start both children.
    stage.hcards_at(&hdir, 1_000).unwrap();
    assert_eq!(spawns.lock().unwrap().len(), 2, "both cards spawned once");

    // Both children finish in the same tick, while Hollywood's lockfile is blocked.
    *res1.lock().unwrap() = Some(PollOut {
        code: Some(0),
        output: b"first ok\n".to_vec(),
    });
    *res2.lock().unwrap() = Some(PollOut {
        code: Some(0),
        output: b"second ok\n".to_vec(),
    });
    let hlock = hdir.join("events.lock");
    let _ = fs::remove_file(&hlock);
    fs::create_dir(&hlock).unwrap();

    let poll_res = stage.poll_outward_running(&hdir, 1_100);
    assert!(
        poll_res.is_err(),
        "hollywood append failure should surface as Err"
    );

    // Pass 1 must have persisted logs and studio `outward.completed` for BOTH cards!
    assert_eq!(completions(&sdir, 1), vec![OutwardOutcome::Succeeded]);
    assert_eq!(completions(&sdir, 2), vec![OutwardOutcome::Succeeded]);
    assert!(sdir.join("outward/c1.log").is_file());
    assert!(sdir.join("outward/c2.log").is_file());

    // Restore Hollywood lockfile; the next `hcards_at` closes BOTH cards via
    // `preflight_outward_done` with ZERO additional spawns.
    fs::remove_dir(&hlock).unwrap();
    stage.hcards_at(&hdir, 1_200).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards[&1].state, CardState::Done);
    assert_eq!(hstate.cards[&2].state, CardState::Done);
    assert_eq!(
        spawns.lock().unwrap().len(),
        2,
        "neither card may be re-spawned after outward.completed was recorded"
    );
}

/// M-09: a child that exits with code 0 during the post-SIGTERM grace window
/// must be recorded as `Succeeded` / `CardState::Done`, never `TimedOut`.
#[test]
fn m09_exit_zero_during_sigterm_grace_window_records_succeeded_not_timed_out() {
    let (scratch, role_env, user_env, _bare, _work, sdir, _role_dir) = setup_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = runtime();
    let mut stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.env_vars = BTreeMap::from([(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    )]);
    let (result, killed) = delayed_child();
    spawn_delayed(&mut stage, &result, &killed);

    ok(
        &role_env,
        "ask --run --why slow_ok -- git push origin HEAD:main",
    );
    stage.propose_outward(&hdir).unwrap();
    ok(&user_env, "card apply c1");

    // Start at t=1_000 -> timeout_ms = 121_000.
    stage.hcards_at(&hdir, 1_000).unwrap();
    // Cross timeout deadline so stage sends SIGTERM and sets `term_ms = Some(121_000)`.
    stage.hcards_at(&hdir, 121_000).unwrap();
    assert!(completions(&sdir, 1).is_empty(), "still in grace window");

    // Child finishes cleanly with exit code 0 within the 5s grace window.
    *result.lock().unwrap() = Some(PollOut {
        code: Some(0),
        output: b"completed right on time\n".to_vec(),
    });
    stage.hcards_at(&hdir, 122_000).unwrap();
    assert_eq!(completions(&sdir, 1), vec![OutwardOutcome::Succeeded]);
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&1].state,
        CardState::Done
    );
    assert!(!*killed.lock().unwrap());
}
