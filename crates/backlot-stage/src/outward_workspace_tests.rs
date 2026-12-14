//! Multi-repository workspace outward cards: `git -C` chooses the member,
//! `--cwd` chooses the role's request directory, and a bare push at the
//! workspace root refuses before any card exists.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use backlot_model::event::EventKind;
use backlot_model::hollywood::CardState;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, git, ok, refused, scratch};
use crate::daemon::Stage;
use crate::gitcmd::real_git;
use crate::store;
use crate::workareas::{self, Area};

fn clone_env(env: &Env) -> Env {
    Env {
        vars: env.vars.clone(),
    }
}

fn member_source(files: &Path, name: &str) -> (PathBuf, PathBuf) {
    let bare = files.join(format!("{name}-bare.git"));
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let seed = files.join(name);
    fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    fs::write(seed.join("f"), format!("{name} base\n")).unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "base"]);
    git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&seed, &["push", "-u", "origin", "main"]);
    (seed, bare)
}

fn setup_workspace() -> (Scratch, Env, Env, PathBuf, PathBuf, PathBuf, PathBuf) {
    let (scratch, env) = scratch();
    let (alpha, alpha_bare) = member_source(&scratch.files, "alpha");
    let (beta, beta_bare) = member_source(&scratch.files, "beta");
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {} --member {} --cast {cast} --as user",
            alpha.display(),
            beta.display()
        ),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let state = store::load_state(&sdir).unwrap();
    let cfg = state.studio.as_ref().unwrap();
    let mut runner = real_git;
    let work = workareas::ensure(
        &mut runner,
        "acme-shop",
        &cfg.repo,
        &cfg.members,
        cfg.no_git,
        &sdir,
        &Area::Task("t1".into()),
    )
    .unwrap();

    let mut role_env = clone_env(&env);
    role_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    role_env.vars.insert("BACKLOT_TASK".into(), "t1".into());
    let user_env = Env {
        vars: [(
            "BACKLOT_STATE_DIR".to_string(),
            scratch.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    (
        scratch, role_env, user_env, work, alpha_bare, beta_bare, sdir,
    )
}

async fn dummy_stage(base: &Path) -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let req: Value = serde_json::from_slice(&hello).unwrap();
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": req["id"],
            "result": {
                "generation": 1, "version": "fake-core 0.0",
                "framed": true,
                "core": {"id": "core-1", "name": "fake"},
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
    stage.state_dir = base.to_string_lossy().into_owned();
    stage.path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    stage.env_vars = BTreeMap::from([
        ("PATH".into(), stage.path_env.clone()),
        (
            "HOME".into(),
            base.join("files").to_string_lossy().into_owned(),
        ),
    ]);
    stage
}

fn drive_outward(stage: &Stage, hdir: &Path) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        stage.hcards(hdir).unwrap();
        let state = store::load_hstate(hdir).unwrap();
        if state.cards[&1].state != CardState::Applied {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("outward card did not finish");
}

#[test]
fn git_c_workspace_push_cards_beta_and_applies_only_to_beta() {
    let (scratch, role_env, user_env, work, alpha_bare, beta_bare, sdir) = setup_workspace();
    let beta = work.join("beta");
    fs::write(beta.join("f"), "beta feature\n").unwrap();
    git(&beta, &["add", "."]);
    git(&beta, &["commit", "-m", "beta feature"]);
    git(&beta, &["branch", "topic"]);
    let beta_head = git(&beta, &["rev-parse", "HEAD"]);
    let alpha_before = git(&alpha_bare, &["rev-parse", "refs/heads/main"]);
    let beta_before = git(&beta_bare, &["rev-parse", "refs/heads/main"]);

    let ask = format!(
        "ask --run --why release_main -- git -C {} push origin topic:main",
        beta.display()
    );
    ok(&role_env, &ask);
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.propose_outward(&hdir).unwrap();

    let hstate = store::load_hstate(&hdir).unwrap();
    let card = hstate.cards.get(&1).expect("an outward card for beta");
    let backlot_model::hollywood::CardAction::Outward { argv, cwd, .. } = &card.action else {
        panic!("expected an outward card: {:?}", card.action);
    };
    assert_eq!(
        argv.join(" "),
        format!("git -C {} push origin topic:main", beta.display())
    );
    assert_eq!(cwd, &work.to_string_lossy().into_owned());
    let backlot_model::hollywood::CardBase::GitHead { head_oid, .. } = &card.base else {
        panic!("expected a git-head base: {:?}", card.base);
    };
    assert_eq!(head_oid, &beta_head);

    ok(&user_env, "card apply c1");
    drive_outward(&stage, &hdir);
    assert_eq!(
        git(&beta_bare, &["rev-parse", "refs/heads/main"]),
        beta_head,
        "beta remote did not receive the card's push"
    );
    assert_eq!(
        git(&alpha_bare, &["rev-parse", "refs/heads/main"]),
        alpha_before,
        "alpha remote must be untouched"
    );
    assert_ne!(beta_before, beta_head);
    assert!(sdir.join("outward/c1.log").is_file());

    let show = ok(&user_env, "card show c1");
    assert!(show.contains("repo: beta"), "{show}");
    assert!(show.contains("remote:"), "{show}");
    assert!(show.contains("ref: refs/heads/main"), "{show}");
}

#[test]
fn git_c_outside_the_role_work_area_is_refused_at_ask_time() {
    let (_scratch, role_env, _user_env, _work, _alpha, _beta, _sdir) = setup_workspace();
    let msg = refused(
        &role_env,
        "ask --run --why release_main -- git -C .. push origin HEAD:main",
    );
    assert!(msg.contains("outside"), "{msg}");
}

#[test]
fn bare_git_push_at_workspace_root_names_members_and_valid_forms() {
    let (_scratch, role_env, _user_env, _work, _alpha, _beta, _sdir) = setup_workspace();
    let msg = refused(
        &role_env,
        "ask --run --why release_main -- git push origin HEAD:main",
    );
    assert!(msg.contains("alpha"), "{msg}");
    assert!(msg.contains("beta"), "{msg}");
    assert!(msg.contains("git -C <member>"), "{msg}");
    assert!(msg.contains("--cwd <member>"), "{msg}");
}

#[test]
fn ask_run_cwd_beta_records_beta_as_the_request_cwd() {
    let (scratch, role_env, _user_env, work, _alpha, _beta, sdir) = setup_workspace();
    let beta = work.join("beta");
    fs::write(beta.join("f"), "beta feature\n").unwrap();
    git(&beta, &["add", "."]);
    git(&beta, &["commit", "-m", "beta feature"]);
    let beta_head = git(&beta, &["rev-parse", "HEAD"]);

    ok(
        &role_env,
        "ask --run --cwd beta --why release_main -- git push origin HEAD:main",
    );
    let (events, _) = store::load_events(&sdir).unwrap();
    let req = events.iter().rev().find_map(|e| match &e.kind {
        EventKind::OutwardRequested { cwd, argv, .. } => Some((cwd, argv)),
        _ => None,
    });
    let (cwd, argv) = req.expect("an outward request");
    assert_eq!(cwd, &beta.to_string_lossy().into_owned());
    assert_eq!(argv.join(" "), "git push origin HEAD:main");

    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    let card = hstate.cards.get(&1).expect("an outward card for beta");
    let backlot_model::hollywood::CardBase::GitHead { head_oid, .. } = &card.base else {
        panic!("expected a git-head base: {:?}", card.base);
    };
    assert_eq!(head_oid, &beta_head);
}

#[test]
fn ask_run_cwd_outside_the_role_work_area_is_refused() {
    let (_scratch, role_env, _user_env, _work, _alpha, _beta, _sdir) = setup_workspace();
    let msg = refused(
        &role_env,
        "ask --run --cwd .. --why release_main -- git push origin HEAD:main",
    );
    assert!(msg.contains("inside the role work area"), "{msg}");
}

/// A guard refusal of `git -C <member> push` records the directory the
/// command would spawn in, and the card runs that argv once: the relative
/// `-C member` is applied at execution only, never again at proposal.
#[test]
fn guard_refused_git_c_card_keeps_spawn_and_target_apart() {
    let (scratch, role_env, user_env, work, _alpha_bare, beta_bare, sdir) = setup_workspace();
    let beta = work.join("beta");
    fs::write(beta.join("f"), "beta feature\n").unwrap();
    git(&beta, &["add", "."]);
    git(&beta, &["commit", "-m", "beta feature"]);
    git(&beta, &["branch", "topic"]);
    let beta_head = git(&beta, &["rev-parse", "HEAD"]);

    let args: Vec<String> = ["git", "--", "-C", "beta", "push", "origin", "topic:main"]
        .into_iter()
        .map(String::from)
        .collect();
    let (code, msg) = crate::guard::run_in_with_stdin(&args, &role_env, &work, false, "");
    assert_eq!(code, std::process::ExitCode::from(126));
    assert!(
        msg.as_deref()
            .is_some_and(|m| m.contains("sent to the person as a card")),
        "{msg:?}"
    );
    let (events, _) = store::load_events(&sdir).unwrap();
    let spawn_recorded = events
        .iter()
        .rev()
        .find_map(|e| match &e.kind {
            EventKind::RoleRefused { cwd, .. } => Some(cwd.clone()),
            _ => None,
        })
        .expect("a role.refused event");
    assert_eq!(
        spawn_recorded,
        work.to_string_lossy().into_owned(),
        "role.refused.cwd is where the command spawns, not the `-C` target"
    );

    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(dummy_stage(&scratch.dir));
    stage.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    let card = hstate.cards.get(&1).expect("an outward card for beta");
    let backlot_model::hollywood::CardAction::Outward {
        argv, cwd, repo, ..
    } = &card.action
    else {
        panic!("expected an outward card: {:?}", card.action);
    };
    assert_eq!(argv.join(" "), "git -C beta push origin topic:main");
    assert_eq!(cwd, &work.to_string_lossy().into_owned());
    assert_eq!(
        repo,
        &beta.to_string_lossy().into_owned(),
        "the card target is resolved once, not <work>/beta/beta"
    );
    let backlot_model::hollywood::CardBase::GitHead { head_oid, .. } = &card.base else {
        panic!("expected a git-head base: {:?}", card.base);
    };
    assert_eq!(head_oid, &beta_head);

    let show = ok(&user_env, "card show c1");
    assert!(
        show.contains(&format!("directory: {}", work.display())),
        "{show}"
    );
    assert!(
        show.contains(&format!("target: {}", beta.display())),
        "the card shows the resolved target: {show}"
    );

    ok(&user_env, "card apply c1");
    drive_outward(&stage, &hdir);
    assert_eq!(
        git(&beta_bare, &["rev-parse", "refs/heads/main"]),
        beta_head,
        "beta remote received the card's push"
    );

    let sstate = store::load_state(&sdir).unwrap();
    let owed = crate::notices::owed(&sstate, &sdir);
    assert!(
        owed.iter().any(|n| {
            n.to == "actor-t1-c1"
                && n.label == "outward"
                && n.body.contains(&format!("Directory: `{}`", work.display()))
                && n.body.contains(&format!("Target: `{}`", beta.display()))
        }),
        "the completion notice names both directories: {owed:?}"
    );
}
