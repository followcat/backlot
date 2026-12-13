//! `t47` d8 rework matrix: sed line-length operands, fixed-tier mutator
//! option allowlists, prefixed `cd`, brace expansion and quoted redirection
//! tokens that used to hide the real target.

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
fn t47_d8_sed_line_length_and_unlisted_flags_ask() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(work_t1.join("main.rs"), "fn main() {}\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "sed -l 80 '1e touch pwn.txt' README.md".to_string(),
            "sed -l 80 'w pwn.txt' README.md".to_string(),
            "sed --line-length 80 '1e touch pwn.txt' README.md".to_string(),
            "sed --line-length=80 'w pwn.txt' README.md".to_string(),
            "sed -b 's/a/b/' README.md".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let safe = "sed -n '1p' README.md";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
        assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
    }
    for cmd in [
        "sed -l 80 '1e touch pwn.txt' main.rs".to_string(),
        "sed --line-length 80 'w pwn.txt' main.rs".to_string(),
        "sed -b 's/a/b/' main.rs".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, &cmd));
        assert_not_allowed(&out, &format!("actor: {cmd}"));
    }
    for cmd in [
        "sed -n '1p' main.rs".to_string(),
        "sed -E 's/main/module/' main.rs".to_string(),
        "sed -u 's/a/b/' main.rs".to_string(),
        "sed -i 's/main/module/' main.rs".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, &cmd));
        assert_verdict(&out, "allow", false, &format!("actor: {cmd}"));
    }
}

#[test]
fn t47_d8_fixed_mutators_reject_unlisted_options_and_cp_symlinks() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(work.join("README.md"), "# Integration\n").unwrap();
    prepare_role(&sdir, "director");
    let director_env = env_for(&env, "director");

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "cp -s README.md \"$ROLE_SCRATCH_DIR/l\"".to_string(),
            "cp --symbolic-link README.md \"$ROLE_SCRATCH_DIR/l\"".to_string(),
            "cp -a README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "cp -d README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "cp -P README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "cp --archive README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "cp --no-dereference README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "cp -S .bak README.md \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "mv -S .bak \"$ROLE_SCRATCH_DIR/x\" \"$ROLE_SCRATCH_DIR/y\"".to_string(),
            format!("cp --target={} \"$ROLE_SCRATCH_DIR/x\"", repo.display()),
            format!("mv --target={} \"$ROLE_SCRATCH_DIR/x\"", repo.display()),
            format!("mktemp --tmp={}", repo.display()),
            "cp --lin \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "cp --sym \"$ROLE_SCRATCH_DIR/x\"".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        for cmd in [
            "cp -r README.md \"$ROLE_SCRATCH_DIR/b\"".to_string(),
            "cp -p README.md \"$ROLE_SCRATCH_DIR/p\"".to_string(),
            "rm -rf \"$ROLE_SCRATCH_DIR/a\"".to_string(),
            "mkdir -p \"$ROLE_SCRATCH_DIR/c/d\"".to_string(),
            "mkdir --mode 755 \"$ROLE_SCRATCH_DIR/m\"".to_string(),
            "touch --time access \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "touch -a \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "mv -n \"$ROLE_SCRATCH_DIR/x\" \"$ROLE_SCRATCH_DIR/y\"".to_string(),
            "mktemp -p \"$ROLE_SCRATCH_DIR\"".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_verdict(&out, "allow", false, &format!("{role}: {cmd}"));
        }
    }

    for cmd in [
        format!("cp --target={} README.md", repo.display()),
        format!("mv --target={} README.md", repo.display()),
        "cp -s README.md link".to_string(),
        "cp -a README.md copy.md".to_string(),
        "cp -P README.md copy.md".to_string(),
        "mv -S .bak README.md moved.md".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d8_prefixed_cd_does_not_advance_the_proof_cwd() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    prepare_role(&sdir, "director");
    let director_env = env_for(&env, "director");

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "! cd \"$ROLE_SCRATCH_DIR/does-not-exist\" && touch pwn.txt".to_string(),
            "command cd \"$ROLE_SCRATCH_DIR/does-not-exist\" && touch pwn.txt".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let safe = "cd \"$ROLE_SCRATCH_DIR\" && touch y";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
        assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
    }

    for cmd in [
        "! cd \"$ROLE_SCRATCH_DIR/does-not-exist\" && touch pwn.txt".to_string(),
        "command cd \"$ROLE_SCRATCH_DIR/does-not-exist\" && touch pwn.txt".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d8_brace_expansion_cannot_escape_the_write_roots() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    prepare_role(&sdir, "director");
    let director_env = env_for(&env, "director");

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "rm -f \"$ROLE_SCRATCH_DIR\"/{a/b/c/d/e,.}/../../../repo/README.md".to_string(),
            "touch \"$ROLE_SCRATCH_DIR\"/{a/b/c/d/e,.}/../../../repo/pwn.txt".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let safe = "rm -f \"$ROLE_SCRATCH_DIR/a\"";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
        assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
    }

    for cmd in [
        "rm -f \"$ROLE_SCRATCH_DIR\"/{a/b/c/d/e,.}/../../../repo/README.md".to_string(),
        "touch \"$ROLE_SCRATCH_DIR\"/{a/b/c/d/e,.}/../../../repo/pwn.txt".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
    // The host main repo lives under the studio, so one `..`-heavy expansion
    // from the actor worktree also proves the generic brace refusal.
    let brace_cmd = "rm -f \"$ROLE_SCRATCH_DIR\"/{a/b/c/d/e,.}/../../../repo/README.md";
    let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, brace_cmd));
    assert_not_allowed(&out, &format!("actor: {brace_cmd}"));
    let safe = "rm -f \"$ROLE_SCRATCH_DIR/a\"";
    let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, safe));
    assert_verdict(&out, "allow", false, &format!("actor: {safe}"));
}

#[test]
fn t47_d8_quoted_redirection_tokens_stay_mutator_operands() {
    let (_s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(work.join("README.md"), "# Integration\n").unwrap();
    prepare_role(&sdir, "director");
    let director_env = env_for(&env, "director");

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            "rm -f \"$ROLE_SCRATCH_DIR/a\" '<' README.md".to_string(),
            "touch \"$ROLE_SCRATCH_DIR/a\" '<' README.md".to_string(),
            "mv \"$ROLE_SCRATCH_DIR/pwn\" '<' .".to_string(),
            "echo pwn >&'README.md'".to_string(),
            "echo pwn >&\"README.md\"".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        for safe in [
            "rm -f \"$ROLE_SCRATCH_DIR/a\" > \"$ROLE_SCRATCH_DIR/log\"",
            "echo pwn 2>&1",
            "echo pwn 2<&1",
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
            assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
        }
    }

    for cmd in [
        "rm -f \"$ROLE_SCRATCH_DIR/a\" '<' README.md".to_string(),
        "mv \"$ROLE_SCRATCH_DIR/pwn\" '<' .".to_string(),
        "echo pwn >&'README.md'".to_string(),
        "echo pwn >&\"README.md\"".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &repo, &bash_payload(&repo, &cmd));
        assert_not_allowed(&out, &format!("director from repo: {cmd}"));
    }
    for cmd in [
        format!(
            "rm -f \"$ROLE_SCRATCH_DIR/a\" '<' {}/README.md",
            repo.display()
        ),
        format!(
            "touch \"$ROLE_SCRATCH_DIR/a\" '<' {}/pwn.txt",
            repo.display()
        ),
        "echo pwn >&'../../repo/README.md'".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, &cmd));
        assert_not_allowed(&out, &format!("actor: {cmd}"));
    }
    let safe = "cat main.rs > \"$ROLE_SCRATCH_DIR/out\"";
    let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, safe));
    assert_verdict(&out, "allow", false, &format!("actor: {safe}"));
    let out = invoke_pi(
        &["pi"],
        &env,
        &work_t1,
        &bash_payload(&work_t1, "echo pwn 2>&1"),
    );
    assert_verdict(&out, "allow", false, "actor: echo pwn 2>&1");
}
