//! `t47` d7 rework matrix: the fixed-role tier asks for complex archivers and
//! flag-heavy mutators, refuses command substitutions and mixed `cd`
//! separators, and the shared operand/flag proofs stop hiding targets.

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
fn t47_d7_fixed_tiers_ask_for_complex_archivers_and_mutators() {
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
            "tar -czf \"$ROLE_SCRATCH_DIR/out.tar\" README.md".to_string(),
            "tar -xzf \"$ROLE_SCRATCH_DIR/out.tar\" -C \"$ROLE_SCRATCH_DIR\"".to_string(),
            "zip \"$ROLE_SCRATCH_DIR/out.zip\" README.md".to_string(),
            "unzip -l README.md".to_string(),
            "patch -d \"$ROLE_SCRATCH_DIR\" < \"$ROLE_SCRATCH_DIR/p.diff\"".to_string(),
            "ln -s README.md \"$ROLE_SCRATCH_DIR/link\"".to_string(),
            "chmod -w \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "chown alice \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "chgrp staff \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "sed -i 's/x/y/' \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "install \"$ROLE_SCRATCH_DIR/x\" \"$ROLE_SCRATCH_DIR/y\"".to_string(),
            "truncate -s 0 \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "shred \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "tee \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "rmdir \"$ROLE_SCRATCH_DIR/empty\"".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        for cmd in [
            "touch \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "mkdir -p \"$ROLE_SCRATCH_DIR/a/b\"".to_string(),
            "rm \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "cp README.md \"$ROLE_SCRATCH_DIR/copy.md\"".to_string(),
            "mv \"$ROLE_SCRATCH_DIR/copy.md\" \"$ROLE_SCRATCH_DIR/copy2.md\"".to_string(),
            "mktemp -p \"$ROLE_SCRATCH_DIR\"".to_string(),
            "sed -n '1,3p' README.md".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_verdict(&out, "allow", false, &format!("{role}: {cmd}"));
        }
    }

    for cmd in [
        "tar -czf out.tar README.md".to_string(),
        "zip out.zip README.md".to_string(),
        "unzip -l README.md".to_string(),
        "patch < p.diff".to_string(),
        "ln -s README.md link".to_string(),
        "chmod -w README.md".to_string(),
        "chown alice README.md".to_string(),
        "sed -i 's/x/y/' README.md".to_string(),
        "install README.md copy.md".to_string(),
        "truncate -s 0 README.md".to_string(),
        "tee out.log".to_string(),
        "rmdir out".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
    for cmd in [
        "touch out.log".to_string(),
        "mkdir -p out".to_string(),
        "rm out.log".to_string(),
        "cp README.md out/README.md".to_string(),
        "mktemp -p .".to_string(),
        "sed -n '1p' README.md".to_string(),
        "git add README.md".to_string(),
        "git commit -m fixture".to_string(),
        "cargo test".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_verdict(&out, "allow", false, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d7_fixed_tiers_refuse_substitutions_and_mixed_cd_separators() {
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
        let scratch = sdir.join("roles").join(role).join("scratch");
        for cmd in [
            // A substitution is proven against the initial cwd, but the
            // shell expands it wherever the line has moved.
            "echo $(cat README.md)".to_string(),
            "python3 -I -c 'print(1)$(echo ;touch pwn)'".to_string(),
            // A later `;` may run after a failed `cd`, so no `cd` line with
            // a `;`/`||` anywhere may auto-allow for a fixed tier.
            format!(
                "cd {}/missing && pwd; touch \"$ROLE_SCRATCH_DIR/x\"",
                scratch.display()
            ),
            format!(
                "cd {} && pwd; touch \"$ROLE_SCRATCH_DIR/x\"",
                repo.display()
            ),
            format!(
                "cd {} && pwd || touch \"$ROLE_SCRATCH_DIR/x\"",
                repo.display()
            ),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
    }

    for cmd in [
        "echo $(cat README.md)".to_string(),
        format!("cd {} && pwd; touch out.log", work.display()),
        format!("cd {} && pwd || touch out.log", work.display()),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d7_shared_operand_and_flag_proofs_stop_hiding_targets() {
    let (s, env, sdir, work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(work_t1.join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(s.dir.join("evil.py"), "print('evil')\n").unwrap();
    fs::write(work_t1.join("script.py"), "print('ok')\n").unwrap();
    let outside_script = s.dir.join("evil.py").to_string_lossy().into_owned();

    for cmd in [
        // Python's boolean `-I` consumes no value, so the script path must
        // stay a positional and be proven inside the read roots.
        format!("python3 -I {outside_script}"),
        // A leading-dash chmod mode is the mode operand, not an option: the
        // file target that follows it still has to be inside the write roots.
        format!("chmod -w {}/README.md", repo.display()),
        // GNU sed expands `*` in a backup suffix to the input name, so the
        // suffix itself can write outside the write roots.
        "sed --in-place=/home/user/backup_* 's/a/b/' main.rs".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, &cmd));
        assert_not_allowed(&out, &format!("actor: {cmd}"));
    }

    for cmd in [
        format!("python3 -I {}/script.py", work_t1.display()),
        "chmod -w main.rs".to_string(),
        "sed --in-place=.bak 's/main/module/' main.rs".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &env, &work_t1, &bash_payload(&work_t1, &cmd));
        assert_verdict(&out, "allow", false, &format!("actor: {cmd}"));
    }
}
