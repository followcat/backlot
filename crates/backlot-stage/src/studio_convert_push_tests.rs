//! Push-policy rescoping and delete protection after conversion.

use crate::cli_testkit::*;
use crate::store;
use crate::studio_convert_testkit::*;

#[test]
fn convert_push_isolation_and_delete_branch_protection() {
    let (scratch, env) = scratch();
    let fx = finished_single(&scratch, &env);
    let url = fx
        .outside
        .join("alpha-remote.git")
        .to_string_lossy()
        .into_owned();
    convert(&scratch, &env, &fx);
    let state = store::load_state(&fx.sdir).unwrap();
    let cfg = state.studio.as_ref().unwrap();
    let alpha_ws = cfg.members[0].clone();
    let beta_ws = cfg.members[1].clone();
    assert!(
        cfg.push
            .remotes
            .iter()
            .any(|r| r.repo.as_deref() == Some(alpha_ws.as_str()) && r.url == url),
        "legacy remote was not rescoped: {:?}",
        cfg.push.remotes
    );
    assert!(cfg.push.has_recorded_url(&url, |repo| repo == alpha_ws));
    assert!(!cfg.push.has_recorded_url(&url, |repo| repo == beta_ws));

    // The unmerged integration branch protects the converted studio from a
    // non-force delete; force then removes workspace worktrees and studio branches.
    let msg = refused(&env, "studio delete acme-shop --as user");
    assert!(msg.contains("unmerged") || msg.contains("--force"), "{msg}");
    let out = ok(&env, "studio delete acme-shop --force --json --as user");
    println!("delete report: {out}");
    assert!(out.contains("\"archived\": true"), "{out}");
    assert!(!fx.sdir.join("workspace/alpha").exists());
    assert!(!fx.sdir.join("workspace/beta").exists());
    assert!(!fx.sdir.join("work/integration/alpha").exists());
    assert!(!fx.sdir.join("work/integration/beta").exists());
    for repo in [&fx.alpha, &fx.beta] {
        assert_eq!(git(repo, &["branch", "--list", "backlot/acme-shop/*"]), "");
        let list = git(repo, &["worktree", "list", "--porcelain"]);
        assert!(!list.contains("workspace/"), "{list}");
        assert!(!list.contains("work/integration"), "{list}");
    }
    assert!(fx.alpha.exists());
    assert!(fx.beta.exists());
}
