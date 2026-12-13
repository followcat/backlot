//! End-to-end conversion of a finished single-repository studio and the
//! continuity a later reopen keeps in the workspace layout.

use std::fs;

use backlot_model::event::EventKind;

use crate::cli_testkit::*;
use crate::reconcile::desired::desired;
use crate::store;
use crate::studio_convert_testkit::*;

#[test]
fn convert_finished_single_repo_end_to_end_and_reopen_continuity() {
    let (scratch, env) = scratch();
    let fx = finished_single(&scratch, &env);
    let before = event_count(&fx.sdir);

    let dry = ok(
        &env,
        &format!(
            "studio member add --member {} --reason grow --dry-run --json",
            fx.beta.display()
        ),
    );
    assert!(dry.contains("\"conversion\""), "{dry}");
    assert_eq!(event_count(&fx.sdir), before);
    assert!(!fx.sdir.join("workspace").exists());
    assert!(!fx.sdir.join("workspace.json").exists());

    let out = convert(&scratch, &env, &fx);
    assert!(out.contains("studio.converted alpha"), "{out}");
    assert!(out.contains("studio.member_added beta"), "{out}");
    assert_eq!(event_count(&fx.sdir), before + 2);

    let alpha_member = fx.sdir.join("workspace/alpha");
    let beta_member = fx.sdir.join("workspace/beta");
    assert!(alpha_member.is_dir());
    assert!(beta_member.is_dir());
    assert_eq!(git(&alpha_member, &["branch", "--show-current"]), "");
    assert_eq!(git(&alpha_member, &["rev-parse", "HEAD"]), fx.base_sha);
    assert_eq!(
        git(
            &fx.sdir.join("work/integration/alpha"),
            &["branch", "--show-current"]
        ),
        "backlot/acme-shop/integration"
    );
    assert_eq!(
        git(
            &fx.sdir.join("work/integration/beta"),
            &["branch", "--show-current"]
        ),
        "backlot/acme-shop/integration"
    );
    assert!(!fx.sdir.join("work/t1").exists());
    assert_eq!(
        git(
            &fx.alpha,
            &["rev-parse", "--verify", "refs/heads/backlot/acme-shop/t1"]
        ),
        fx.tip_sha
    );

    let state = store::load_state(&fx.sdir).unwrap();
    let cfg = state.studio.as_ref().unwrap();
    let ws = std::fs::canonicalize(fx.sdir.join("workspace")).unwrap();
    assert_eq!(cfg.repo, ws.to_string_lossy());
    assert_eq!(cfg.members.len(), 2);
    let converted = state.converted_from.as_ref().unwrap();
    assert_eq!(converted.name, "alpha");
    let alpha = std::fs::canonicalize(&fx.alpha).unwrap();
    assert_eq!(converted.source, alpha.to_string_lossy());
    assert_eq!(state.roles["writer"].session_id, None);
    assert_eq!(state.roles["writer"].prompt_hash, None);
    assert_eq!(state.roles["supervisor"].session_id, None);
    assert!(state.member_additions.iter().any(|m| m.name == "beta"));

    // Approved notes come from both real source checkouts, not from the
    // materialized linked worktrees; the writer's next prompt gets one snapshot.
    crate::repo_note::apply_card(
        &scratch.dir,
        &fx.alpha.to_string_lossy(),
        "alpha-note",
        1,
        "alpha note",
    )
    .unwrap();
    crate::repo_note::apply_card(
        &scratch.dir,
        &fx.beta.to_string_lossy(),
        "beta-note",
        1,
        "beta note",
    )
    .unwrap();
    let bare = refused(
        &env,
        "repo-note propose --id x --text note --why why --as director",
    );
    assert!(bare.contains("requires --member"), "{bare}");
    ok(
        &env,
        "repo-note propose --id x --text note --why why --member alpha --as director",
    );

    ok(&env, "studio reopen --reason more --as user");
    ok(&env, "tell writer --text wake --as user");
    ok(&env, "tell supervisor --text wake --as user");
    let state = store::load_state(&fx.sdir).unwrap();
    let starts = desired("acme-shop", &state, 0);
    for role in ["writer", "supervisor"] {
        let start = starts
            .iter()
            .find(|s| s.role == role)
            .unwrap_or_else(|| panic!("no desired {role} in {starts:?}"));
        assert_eq!(start.resume, None, "{role} must start fresh");
        assert!(start.repo.ends_with("workspace"), "{}", start.repo);
    }
    let writer = starts.iter().find(|s| s.role == "writer").unwrap();
    crate::prompts::prepare(&fx.sdir, "acme-shop", writer, &state).unwrap();
    let snapshot = fs::read_to_string(fx.sdir.join("repo-notes.md")).unwrap();
    assert!(snapshot.contains("alpha note"), "{snapshot}");
    assert!(snapshot.contains("beta note"), "{snapshot}");

    // The pre-conversion bare delivery range belongs to alpha; t2 can cast
    // only because its dependency is visible on the moved alpha integration.
    let acc2 = fixture(&scratch, "acc2.md", "# acc2\n");
    ok(
        &env,
        &format!(
            "task new --title two --kind feature --acceptance-file {acc2} --depends-on t1 --as director"
        ),
    );
    ok(&env, "cast --task t2 --actor actor-b --as director");

    let owed = crate::notices::owed(&state, &fx.sdir);
    assert!(!owed.iter().any(|n| n.label == "member"), "{owed:?}");
    let msg = refused(&env, "reopen --person actor-t1-c1 --as user");
    assert!(msg.contains("no recorded session"), "{msg}");

    let events = store::load_events(&fx.sdir).unwrap().0;
    let positions: Vec<u64> = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::StudioConverted { .. } | EventKind::StudioMemberAdded { .. }
            )
        })
        .map(|e| e.seq)
        .collect();
    assert_eq!(positions.len(), 2);
    assert_eq!(positions[0] + 1, positions[1]);

    // A calm finished workspace accepts a third repository before reopening.
    let gamma = repo_at(&fx.outside, "gamma");
    ok(
        &env,
        &format!(
            "studio member add --member {} --reason stage-3 --as user",
            gamma.display()
        ),
    );
    assert!(fx.sdir.join("workspace/gamma").is_dir());
}
