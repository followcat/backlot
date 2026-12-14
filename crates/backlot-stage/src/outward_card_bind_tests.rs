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

/// C-12: `--git-dir`, `--work-tree`, and `--bare` on outward `git` commands
/// are refused at proposal time AND rejected at staleness/execution time.
#[test]
fn c12_git_dir_work_tree_and_bare_flags_refused_for_outward_cards() {
    let (scratch, env, _bare, work, sdir) = setup_git_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));

    let sub_git = work.join("sub.git");
    fs::create_dir_all(&sub_git).unwrap();
    git(&sub_git, &["init", "--bare", "-b", "main"]);

    for argv in [
        format!(
            "git --git-dir={} push origin HEAD:main",
            sub_git.display()
        ),
        format!(
            "git --work-tree={} push origin HEAD:main",
            work.display()
        ),
        "git --bare push origin HEAD:main".to_string(),
    ] {
        let msg = crate::cli_testkit::refused(
            &env,
            &format!("ask --run --why override -- {argv}"),
        );
        assert!(
            msg.contains("--git-dir") || msg.contains("--work-tree") || msg.contains("--bare"),
            "expected C-12 refusal for `{argv}`, got: {msg}"
        );
    }

    // Even if a forged card enters the ledger, outward_stale rejects it fail-closed.
    let sstate = store::load_state(&sdir).unwrap();
    let head = git(&work, &["rev-parse", "HEAD"]);
    let forged_action = backlot_model::hollywood::CardAction::Outward {
        studio: "acme-shop".into(),
        role: "actor-t1-c1".into(),
        source_seq: 999,
        argv: vec![
            "git".into(),
            format!("--git-dir={}", sub_git.display()),
            "push".into(),
            "origin".into(),
            "HEAD:main".into(),
        ],
        cwd: work.to_string_lossy().into_owned(),
        repo: work.to_string_lossy().into_owned(),
        repo_label: None,
        remote_url: _bare.to_string_lossy().into_owned(),
        rule: "push".into(),
        commits: vec![],
        commits_total: 0,
    };
    let forged_base = backlot_model::hollywood::CardBase::GitHead {
        repo: work.to_string_lossy().into_owned(),
        head_oid: head,
        remote_ref: "main".into(),
        remote_oid: String::new(),
    };
    let stale_err =
        crate::hcard_outward::outward_stale(&forged_action, &forged_base, Some(&sstate))
            .expect("forged --git-dir card must be stale/refused");
    assert!(stale_err.contains("--git-dir"), "{stale_err}");
    rt.propose_outward(&hdir).unwrap();
    assert_eq!(store::load_hstate(&hdir).unwrap().cards.len(), 0);
}

/// H-15: explicit non-HEAD refspecs (`feat:main`), multi-refspec pushes, and
/// `--tags` pushes bind the actual pushed ref OIDs so moving any pushed ref
/// (even while HEAD is untouched) stales the card.
#[test]
fn h15_push_binds_explicit_non_head_multi_and_tag_refspecs() {
    let (scratch, env, bare, work, sdir) = setup_git_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));

    // Create two extra branches pointing at commits distinct from HEAD.
    let feat1_oid = git(&work, &["rev-parse", "HEAD~1"]);
    git(&work, &["branch", "feat1", &feat1_oid]);
    git(&work, &["branch", "feat2", "HEAD"]);
    git(&work, &["tag", "v1.0", "HEAD"]);

    // 1. Single explicit non-HEAD refspec: `git push origin feat1:main`.
    ok(
        &env,
        "ask --run --why push_feat1 -- git push origin feat1:main",
    );
    // 2. Multi-refspec push: `git push origin feat1:main feat2:release`.
    ok(
        &env,
        "ask --run --why push_multi -- git push origin feat1:main feat2:release",
    );
    // 3. Bulk tag push: `git push --tags origin`.
    ok(
        &env,
        "ask --run --why push_tags -- git push --tags origin",
    );

    rt.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 3, "{:?}", hstate.cards);
    let mut cards: Vec<_> = hstate.cards.values().cloned().collect();
    cards.sort_by_key(|c| c.seq);

    let sstate = store::load_state(&sdir).unwrap();
    // Before mutation, none of the 3 cards are stale.
    for c in &cards {
        assert_eq!(
            crate::hcard_outward::outward_stale(&c.action, &c.base, Some(&sstate)),
            None,
            "card c{} should be fresh before refs move",
            c.seq
        );
    }
    // Multi-refspec card lists both destination refs in remote_ref.
    match &cards[1].base {
        backlot_model::hollywood::CardBase::GitHead { remote_ref, .. } => {
            assert!(
                remote_ref.contains("main") && remote_ref.contains("release"),
                "multi-refspec remote_ref must name every pushed ref: {remote_ref}"
            );
        }
        other => panic!("unexpected base: {other:?}"),
    }

    // Mutate `feat1` WITHOUT touching `HEAD`: card 1 (`feat1:main`) and card 2
    // (`feat1:main feat2:release`) must both become stale; card 3 (`--tags`) stays fresh.
    let head_before = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["branch", "-f", "feat1", "HEAD"]);
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), head_before);
    let err1 = crate::hcard_outward::outward_stale(&cards[0].action, &cards[0].base, Some(&sstate))
        .expect("moving feat1 must stale feat1:main even when HEAD did not move");
    assert!(err1.contains("feat1"), "{err1}");
    let err2 = crate::hcard_outward::outward_stale(&cards[1].action, &cards[1].base, Some(&sstate))
        .expect("moving feat1 must stale multi-refspec push");
    assert!(err2.contains("moved"), "{err2}");
    assert_eq!(
        crate::hcard_outward::outward_stale(&cards[2].action, &cards[2].base, Some(&sstate)),
        None,
        "--tags card should remain fresh while tags did not change"
    );

    // Adding a new tag stales the `--tags` card.
    git(&work, &["tag", "v2.0", "HEAD"]);
    let err3 = crate::hcard_outward::outward_stale(&cards[2].action, &cards[2].base, Some(&sstate))
        .expect("adding a tag must stale git push --tags");
    assert!(err3.contains("moved"), "{err3}");

    // Applying stale card 1 must mark it Stale without touching `bare`.
    let bare_main_before = git(&bare, &["rev-parse", "refs/heads/main"]);
    let user_env = Env {
        vars: [(
            "BACKLOT_STATE_DIR".to_string(),
            scratch.dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    };
    ok(&user_env, &format!("card apply c{}", cards[0].seq));
    drive_card(&rt, &hdir, cards[0].seq);
    assert_eq!(
        store::load_hstate(&hdir).unwrap().cards[&cards[0].seq].state,
        CardState::Stale
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), bare_main_before);
}

/// L-02: `gh pr create --head feat/login` proposed while `HEAD` IS on
/// `feat/login` (`head_oid == remote_oid`) must still recognize `--head`
/// directly from `argv`, so moving local `HEAD` afterwards does NOT falsely
/// mark the card stale while `origin/feat/login` stays put, whereas moving
/// `origin/feat/login` DOES mark it stale.
#[test]
fn l02_gh_pr_create_explicit_head_matching_local_head_survives_local_head_move() {
    let (scratch, env, _bare, work, sdir) = setup_git_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let _tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rt = _tokio.block_on(dummy_stage(&scratch.dir));

    // Push `feat/login` while checked out ON `feat/login`, so head_oid == remote_oid.
    git(&work, &["push", "-u", "origin", "feat/login"]);
    ok(
        &env,
        "ask --run --why open_pr -- gh pr create --head feat/login --title Login --body ok",
    );
    rt.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    let card = hstate.cards.values().next().expect("PR card").clone();
    match &card.base {
        backlot_model::hollywood::CardBase::GitHead {
            head_oid,
            remote_oid,
            ..
        } => {
            assert_eq!(head_oid, remote_oid, "precondition: head_oid == remote_oid");
        }
        other => panic!("unexpected base: {other:?}"),
    }

    // Move local HEAD to a brand-new commit on another branch while origin/feat/login stays put.
    git(&work, &["checkout", "-b", "other-work"]);
    fs::write(work.join("extra"), "new work\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "unrelated local commit"]);

    let sstate = store::load_state(&sdir).unwrap();
    assert_eq!(
        crate::hcard_outward::outward_stale(&card.action, &card.base, Some(&sstate)),
        None,
        "moving local HEAD must NOT falsely stale `gh pr create --head feat/login`"
    );

    // Now move `origin/feat/login` itself: card MUST become stale.
    git(&work, &["push", "origin", "HEAD:feat/login"]);
    let stale_err = crate::hcard_outward::outward_stale(&card.action, &card.base, Some(&sstate))
        .expect("moving origin/feat/login must stale the PR card");
    assert!(stale_err.contains("feat/login"), "{stale_err}");
}
