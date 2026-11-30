//! End-to-end checks for direct path permission grants (0.5.0 B1).

use std::fs;
use std::process::ExitCode;

use crate::cli_testkit::{CAST_TOML, Scratch, fixture, git, ok, scratch, shared_repo, usage};
use crate::guard::run_in;
use crate::guard_git_tests::{argv, setup_git_studio};
use crate::test_support::TestDir;

fn user_env(env: &crate::cli::Env) -> crate::cli::Env {
    let mut vars = env.vars.clone();
    vars.remove("BACKLOT_ROLE");
    vars.remove("BACKLOT_TASK");
    crate::cli::Env { vars }
}

#[test]
fn path_grant_permits_git_for_only_that_role_until_revoked() {
    let gs = setup_git_studio(CAST_TOML);
    let tmproot = TestDir::new("bl-path-tmp");
    let grantroot = TestDir::new("bl-path-grant");
    let mut env = crate::cli::Env {
        vars: gs.env.vars.clone(),
    };
    env.vars.insert(
        "TMPDIR".into(),
        tmproot.path().to_string_lossy().into_owned(),
    );
    let checkout = grantroot.join("checkout");
    fs::create_dir_all(&checkout).unwrap();
    git(&checkout, &["init", "-b", "main"]);

    let args = argv(&["git", "--", "-C", checkout.to_str().unwrap(), "status"]);
    let (code, _) = run_in(&args, &env, &gs.work, false);
    assert_eq!(code, ExitCode::from(126), "ungated checkout before grant");

    let uenv = user_env(&env);
    let out = ok(
        &uenv,
        &format!(
            "permit grant --person actor-t1-c1 --path {} --reason handed-checkout --as user",
            checkout.display()
        ),
    );
    assert!(out.contains("granted path permit"), "{out}");

    fs::write(checkout.join("f"), "one\n").unwrap();
    for cmd in [
        vec!["git", "--", "-C", checkout.to_str().unwrap(), "status"],
        vec!["git", "--", "-C", checkout.to_str().unwrap(), "add", "."],
        vec![
            "git",
            "--",
            "-C",
            checkout.to_str().unwrap(),
            "-c",
            "user.name=alice",
            "-c",
            "user.email=alice@host-a",
            "commit",
            "-m",
            "one",
        ],
    ] {
        let refs: Vec<&str> = cmd;
        let (code, msg) = run_in(&argv(&refs), &env, &gs.work, false);
        assert_eq!(code, ExitCode::SUCCESS, "{refs:?}: {msg:?}");
    }

    let mut other = crate::cli::Env {
        vars: env.vars.clone(),
    };
    other.vars.insert("BACKLOT_ROLE".into(), "director".into());
    other.vars.remove("BACKLOT_TASK");
    let (code, _) = run_in(&args, &other, &gs.work, false);
    assert_eq!(code, ExitCode::from(126), "another role remains refused");

    let id = out.split_whitespace().nth(3).unwrap().to_string();
    ok(&uenv, &format!("permit revoke --id {id} --as user"));
    let (code, _) = run_in(&args, &env, &gs.work, false);
    assert_eq!(code, ExitCode::from(126), "revoked grant no longer applies");
}

#[test]
fn path_grant_validation_and_person_gate() {
    let (scratch, env): (Scratch, _) = scratch();
    let repo = shared_repo(&scratch);
    let cast = fixture(&scratch, "cast.toml", CAST_TOML);
    ok(
        &env,
        &format!(
            "studio new --title Acme --repo {} --cast {}",
            repo.display(),
            cast
        ),
    );
    let outside = scratch.files.join("checkout");
    fs::create_dir_all(&outside).unwrap();
    let inside_state = scratch.dir.join("studios").join("acme-shop").join("work");
    fs::create_dir_all(&inside_state).unwrap();
    let above_state = scratch.dir.parent().unwrap().to_path_buf();
    for (path, why) in [
        ("/".to_string(), "root"),
        (scratch.dir.to_string_lossy().into_owned(), "state dir"),
        (
            inside_state.to_string_lossy().into_owned(),
            "inside the state dir",
        ),
        (
            above_state.to_string_lossy().into_owned(),
            "a parent of the state dir",
        ),
    ] {
        let err = crate::cli_testkit::refused(
            &env,
            &format!("permit grant --person director --path {path} --reason x --as user"),
        );
        assert!(err.contains("path permit"), "{why}: {err}");
    }
    let home = scratch.files.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut henv = crate::cli::Env {
        vars: env.vars.clone(),
    };
    henv.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let err = crate::cli_testkit::refused(
        &henv,
        &format!(
            "permit grant --person director --path {} --reason x --as user",
            home.display()
        ),
    );
    assert!(err.contains("home"), "{err}");
    let err = crate::cli_testkit::refused(
        &henv,
        &format!(
            "permit grant --person director --path {} --reason x --as user",
            scratch.files.display()
        ),
    );
    assert!(err.contains("home"), "a parent of home: {err}");
    let err = crate::cli_testkit::refused(
        &env,
        &format!(
            "permit grant --person director --path {} --reason x --as director",
            outside.display()
        ),
    );
    assert!(err.contains("user"), "{err}");
    usage(&env, "permit grant --person director --reason x");
}
