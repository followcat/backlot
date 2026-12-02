//! Conversion rollback: a failure after worktree mutation unwinds the
//! workspace, integration move/fallback and terminal-task pruning exactly.

use std::fs;

use backlot_model::members::MemberSpec;

use crate::cli_testkit::*;
use crate::member_add_ops::AddedMemberSpec;
use crate::member_convert_ops::materialize_conversion;
use crate::member_convert_preflight::preflight;
use crate::store;
use crate::studio_convert_testkit::*;

#[test]
fn convert_mid_apply_rollback_restores_single_repo_layout() {
    let (scratch, env) = scratch();
    let fx = finished_single(&scratch, &env);
    let state = store::load_state(&fx.sdir).unwrap();
    let mut git_runner = crate::gitcmd::real_git;
    let pre = preflight(&state, &fx.sdir, "acme-shop", None, "beta", &mut git_runner).unwrap();
    let spec = AddedMemberSpec::Member(MemberSpec {
        name: "beta".into(),
        path: fx.beta.to_string_lossy().into_owned(),
        git_ref: None,
    });

    // A race after preflight: the manifest path becomes a directory, so the
    // final manifest write fails after integration moved and work/t1 pruned.
    fs::create_dir(fx.sdir.join("workspace.json")).unwrap();
    let err = materialize_conversion(&scratch.dir, "acme-shop", &pre, &spec, &mut git_runner)
        .unwrap_err();
    let crate::cli::Fail::Refused(msg) = err else {
        panic!("expected refusal, got {err:?}")
    };
    assert!(
        msg.contains("workspace manifest") || msg.contains("workspace.json"),
        "{msg}"
    );
    fs::remove_dir(fx.sdir.join("workspace.json")).unwrap();

    let integration = fx.sdir.join("work/integration");
    assert!(integration.is_dir());
    assert_eq!(
        git(&integration, &["branch", "--show-current"]),
        "backlot/acme-shop/integration"
    );
    assert_eq!(git(&integration, &["status", "--porcelain"]), "");
    let task = fx.sdir.join("work/t1");
    assert!(task.is_dir());
    assert_eq!(git(&task, &["rev-parse", "HEAD"]), fx.tip_sha);
    assert!(!fx.sdir.join("workspace").exists());
    assert!(!fx.sdir.join("workspace.json").exists());
    assert!(!fx.sdir.join("work/.convert-integration").exists());

    let alpha_list = git(&fx.alpha, &["worktree", "list", "--porcelain"]);
    assert!(!alpha_list.contains("workspace/alpha"), "{alpha_list}");
    assert!(
        !alpha_list.contains("work/integration/alpha"),
        "{alpha_list}"
    );
    assert!(alpha_list.contains("work/integration"), "{alpha_list}");
    assert!(alpha_list.contains("work/t1"), "{alpha_list}");
    let beta_list = git(&fx.beta, &["worktree", "list", "--porcelain"]);
    assert!(!beta_list.contains("workspace/beta"), "{beta_list}");
    assert_eq!(
        git(
            &fx.beta,
            &["branch", "--list", "backlot/acme-shop/integration"]
        ),
        ""
    );
}

#[test]
fn convert_submodule_move_fallback_rolls_back_to_original_integration() {
    let (scratch, env) = scratch();
    let fx = finished_single(&scratch, &env);
    let sub = repo_at(&fx.outside, "sub");
    let integration = fx.sdir.join("work/integration");
    git(
        &integration,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            sub.to_str().unwrap(),
            "libs/sub",
        ],
    );
    git(&integration, &["add", "."]);
    git(&integration, &["commit", "-m", "add submodule"]);
    assert!(integration.join("libs/sub/.git").exists());

    let state = store::load_state(&fx.sdir).unwrap();
    let mut git_runner = crate::gitcmd::real_git;
    let pre = preflight(&state, &fx.sdir, "acme-shop", None, "beta", &mut git_runner).unwrap();
    let spec = AddedMemberSpec::Member(MemberSpec {
        name: "beta".into(),
        path: fx.beta.to_string_lossy().into_owned(),
        git_ref: None,
    });
    fs::create_dir(fx.sdir.join("workspace.json")).unwrap();
    materialize_conversion(&scratch.dir, "acme-shop", &pre, &spec, &mut git_runner).unwrap_err();
    fs::remove_dir(fx.sdir.join("workspace.json")).unwrap();

    assert!(integration.is_dir());
    assert_eq!(
        git(&integration, &["branch", "--show-current"]),
        "backlot/acme-shop/integration"
    );
    assert!(integration.join(".gitmodules").is_file());
    assert!(!fx.sdir.join("work/integration/alpha").exists());
    assert!(!fx.sdir.join("workspace").exists());
    let list = git(&fx.alpha, &["worktree", "list", "--porcelain"]);
    assert!(list.contains("work/integration"), "{list}");
    assert!(!list.contains(".convert-integration"), "{list}");
}
