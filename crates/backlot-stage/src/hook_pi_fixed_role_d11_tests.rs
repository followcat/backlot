//! `t47` d11 regression: an fd-prefixed `>&` with a quoted `<digits>-`
//! target is a file write in bash, not an fd move.

use std::fs;
use std::path::PathBuf;

use crate::cli::Env;
use crate::hook_pi_tests::{assert_verdict, bash_payload, invoke_pi, setup_v2_hub};

fn env_for(env: &Env, role: &str) -> Env {
    let mut role_env = Env {
        vars: env.vars.clone(),
    };
    role_env.vars.insert("BACKLOT_ROLE".into(), role.into());
    role_env
}

fn prepare_role(sdir: &std::path::Path, role: &str) -> PathBuf {
    let role_dir = sdir.join("roles").join(role);
    for sub in ["scratch", "tmp"] {
        fs::create_dir_all(role_dir.join(sub)).unwrap();
    }
    role_dir
}

fn assert_not_allowed(out: &serde_json::Value, ctx: &str) {
    assert_eq!(out["cancel"], true, "{ctx}: {out}");
    assert!(
        matches!(out["decision"].as_str(), Some("ask" | "deny")),
        "{ctx}: {out}"
    );
}

#[test]
fn t47_d11_fd_prefixed_quoted_move_targets_are_file_writes() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(work.join("README.md"), "# Integration\n").unwrap();
    prepare_role(&sdir, "director");
    let director_env = env_for(&env, "director");

    // GNU bash does not parse `<digits>-` after an io-number `>&` as an fd
    // move when the target carries any quote: the word becomes a file and
    // bash creates it in cwd (the host main repo for producer/writer).
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "echo pwn 1>&'2-'".to_string(),
            "echo pwn 1>&\"2-\"".to_string(),
            "echo pwn 1>& '2-'".to_string(),
            "echo pwn 01>&'2-'".to_string(),
            "echo pwn 1>&2'-'".to_string(),
            "echo pwn 1>&$'2-'".to_string(),
            format!("cd {} && echo pwn 1>&'2-'", sdir.display()),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        for safe in [
            "echo pwn 1>&2-",
            "echo pwn 1>&2",
            "echo pwn 1>&'2'",
            "echo pwn 1>&'02'",
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
            assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
        }
    }

    for cmd in [
        "echo pwn 1>&'2-'",
        "echo pwn 1>&\"2-\"",
        "echo pwn 1>& '2-'",
        "echo pwn 01>&'2-'",
        "echo pwn 1>&2'-'",
        "echo pwn 1>&$'2-'",
    ] {
        let out = invoke_pi(&["pi"], &director_env, &repo, &bash_payload(&repo, cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
    for safe in ["echo pwn 1>&2-", "echo pwn 1>&2", "echo pwn 1>&'2'"] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, safe));
        assert_verdict(&out, "allow", false, &format!("director in work: {safe}"));
    }

    // The actor tier keeps its unquoted fd-move form.
    for safe in ["echo pwn 1>&2-", "echo pwn 2>&1"] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, safe));
        assert_verdict(&out, "allow", false, &format!("actor: {safe}"));
    }
    let cmd = "echo pwn 1>&'2-'";
    let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, cmd));
    assert_not_allowed(&out, &format!("actor: {cmd}"));
}
