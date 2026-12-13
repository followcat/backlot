//! C2B-03 at the card/ledger level: a push or PR card binds to the
//! repository it named, so a remote URL, pushurl or `gh -R`/`--repo`
//! target that moved after proposal marks the card stale and never runs.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use backlot_model::event::EventKind;
use backlot_model::hollywood::CardState;

use crate::cli::Env;
use crate::daemon::Stage;
use crate::guard::run_in_with_stdin;
use crate::store;

use super::{dummy_stage, git, ok, setup_git_studio, setup_git_studio_with};

/// A push card binds to the remote URL it approved: `git remote set-url`
/// between proposal and execution makes the card stale and no push runs.
#[test]
fn push_card_stales_when_origin_is_repointed() {
    let (scratch, env, bare, work, sdir) = setup_git_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));
    let args: Vec<String> = ["git", "--", "push", "origin", "HEAD:main"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (code, _) = run_in_with_stdin(&args, &env, &work, false, "");
    assert_eq!(code, ExitCode::from(126));
    rt.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    let cid = *hstate.cards.keys().next().expect("a push card");
    let before = git(&bare, &["rev-parse", "refs/heads/main"]);

    let other = scratch.files.join("other.git");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "--bare", "-b", "main"]);
    git(
        &work,
        &["remote", "set-url", "origin", other.to_str().unwrap()],
    );

    let user_env = Env {
        vars: [(
            "BACKLOT_STATE_DIR".to_string(),
            scratch.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    let _apply_out = ok(&user_env, &format!("card apply c{cid}"));
    drive_card(&rt, &hdir, cid);
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards[&cid].state, CardState::Stale);
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/main"]),
        before,
        "the approved remote must not receive the stale push"
    );
    assert!(
        !ref_exists(&other, "refs/heads/main"),
        "the repointed remote must not receive the stale push"
    );
    let sstate = store::load_state(&sdir).unwrap();
    assert!(
        sstate.outward_completions.iter().any(|c| {
            c.card == cid
                && c.outcome == backlot_model::event::OutwardOutcome::Stale
                && c.output_tail.contains("remote moved")
        }),
        "{:?}",
        sstate.outward_completions
    );
}

/// `remote.<name>.pushurl` is the URL a `git push <name>` actually uses; a
/// pushurl added after proposal must stale the card the same way.
#[test]
fn push_card_stales_when_a_pushurl_is_overridden() {
    let (scratch, env, bare, work, _sdir) = setup_git_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));
    let args: Vec<String> = ["git", "--", "push", "origin", "HEAD:main"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (code, _) = run_in_with_stdin(&args, &env, &work, false, "");
    assert_eq!(code, ExitCode::from(126));
    rt.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    let cid = *hstate.cards.keys().next().expect("a push card");
    let before = git(&bare, &["rev-parse", "refs/heads/main"]);

    let other = scratch.files.join("other.git");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "--bare", "-b", "main"]);
    git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            other.to_str().unwrap(),
        ],
    );

    let user_env = Env {
        vars: [(
            "BACKLOT_STATE_DIR".to_string(),
            scratch.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    let _apply_out = ok(&user_env, &format!("card apply c{cid}"));
    drive_card(&rt, &hdir, cid);
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&cid].state,
        CardState::Stale
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), before);
    assert!(!ref_exists(&other, "refs/heads/main"));
}

fn drive_card(stage: &Stage, hdir: &Path, cid: u64) {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(10) {
        stage.hcards(hdir).unwrap();
        if store::load_hstate(hdir).unwrap().cards[&cid].state != CardState::Applied {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("outward card c{cid} did not finish");
}

fn ref_exists(dir: &Path, name: &str) -> bool {
    std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", name])
        .current_dir(dir)
        .output()
        .is_ok_and(|out| out.status.success())
}

/// `gh pr create -R`/`--repo` names the PR's repository at either `gh`
/// level. A repo the studio does not record never becomes a card, and
/// neither does a target the card cannot verify: a head remote that resolves
/// to a local path has no `(host, path)` repository key to compare a
/// `-R <owner/repo>` with, so the target fails closed instead of being
/// accepted on "a recorded remote exists" alone.
#[test]
fn gh_pr_create_repo_flag_shapes_are_refused_without_a_verifiable_target() {
    let (scratch, env, _bare, work, sdir) =
        setup_git_studio_with(Some("https://github.com/acme/shop.git"));
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));
    git(&work, &["push", "-u", "origin", "feat/login"]);

    let shapes = [
        // Recorded repo, but the head remote is a local path: unverifiable.
        "gh pr create -R acme/shop --title Add --body x",
        "gh -R acme/shop pr create --title Add --body x",
        "gh pr create -R=acme/shop --title Add --body x",
        "gh pr create -dR=acme/shop --title Add --body x",
        // Repos the studio does not record.
        "gh -R acme/other pr create --title Other --body x",
        "gh pr create -Revil/repo --title Evil --body x",
        "gh pr create -dRacme/evil --title Evil --body x",
        "gh pr create -dR=acme/evil --title Evil --body x",
        // Malformed or repeated repo flags.
        "gh pr create -R acme/shop -R acme/shop --title Dup --body x",
        "gh pr create -R= --title Empty --body x",
        "gh pr create -dR= --title Empty --body x",
        "gh pr create --repo= --title Empty --body x",
    ];
    for shape in shapes {
        ok(&env, &format!("ask --run --why open_pr -- {shape}"));
    }
    rt.propose_outward(&hdir).unwrap();
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards.len(),
        0,
        "no `-R` shape becomes a card here, because none of them can be verified"
    );
    let (events, _) = store::load_events(&sdir).unwrap();
    let failures: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::OutwardCompleted {
                card: 0,
                output_tail,
                ..
            } => Some(output_tail.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(failures.len(), shapes.len(), "{failures:?}");
    // Every attached spelling is read as a repo flag: the recorded repo is
    // refused because the target cannot be checked, not passed over as
    // "no flag" and carded against the live remote.
    let unverifiable: Vec<&String> = failures
        .iter()
        .filter(|f| f.contains("cannot be verified"))
        .collect();
    assert_eq!(unverifiable.len(), 4, "{failures:?}");
    assert!(
        unverifiable.iter().all(|f| f.contains("acme/shop")),
        "{failures:?}"
    );
    let unrecorded: Vec<&String> = failures
        .iter()
        .filter(|f| f.contains("not a recorded remote"))
        .collect();
    assert_eq!(unrecorded.len(), 4, "{failures:?}");
    for repo in ["acme/other", "evil/repo", "acme/evil"] {
        assert!(unrecorded.iter().any(|f| f.contains(repo)), "{failures:?}");
    }
    assert!(
        failures.iter().any(|f| f.contains("more than one")),
        "{failures:?}"
    );
    assert!(
        failures.iter().any(|f| f.contains("non-empty")),
        "{failures:?}"
    );
}
