//! t47 d5 rework matrix: unquoted heredoc expansion, fixed-role inline
//! Python isolation and shadowing, subshell/nested cwd tracking, and
//! mutator flag/dash/archive operand parsing.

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
fn t47_d5_unquoted_heredoc_code_is_not_allowed() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            // POSIX unquoted heredocs strip `\` before a newline, so the
            // joined body executes `open(...).write(...)` although the
            // token scan only sees `op`/`en`/`wr`/`ite`.
            "python3 -I - <<EOF\nop\\\nen('pwn.txt','w').wr\\\nite('x')\nEOF".to_string(),
            // Unquoted heredocs also turn `\$` into `$`, so the shell runs
            // the substitution that the body scan read as a literal word.
            "sh <<EOF\necho \"\\$(touch pwn.txt)\"\nEOF".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let quoted = "python3 -I - <<'EOF'\nprint(1)\nEOF";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, quoted));
        assert_verdict(&out, "allow", false, &format!("{role}: {quoted}"));
    }
}

#[test]
fn t47_d5_python_entrypoint_sys_escapes_and_shadowing_are_not_allowed() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        for cmd in [
            // `base64.main()` opens `sys.argv[1]`, reaching files and
            // `/proc/self/environ` outside the read roots.
            r#"python3 -I -c 'import base64; base64.main()'"#.to_string(),
            r#"python3 -I -c 'import base64, sys; sys.argv = ["", "/pr"+"oc/self/env"+"iron"]; base64.main()'"#.to_string(),
            // `fractions`/`statistics` re-export `sys`; a from-import must
            // not hand back an unrestricted module object.
            r#"python3 -I -c 'from fractions import sys as s; print(s.argv)'"#.to_string(),
            r#"python3 -I -c 'from statistics import sys as s; print(s.version)'"#.to_string(),
            // `fromx = sys` starts like `from`, so the import-state skip
            // must require the statement separator.
            r#"python3 -I -c 'import sys; fromx = sys'"#.to_string(),
            // Without isolated mode the cwd and PYTHON* variables can
            // shadow a safe module or run local code.
            r#"python3 -c 'import json; print(json.dumps({"ok": True}))'"#.to_string(),
            r#"python3 -c 'print(1)'"#.to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let safe = r#"python3 -I -c 'import json; print(json.dumps({"ok": True}))'"#;
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
        assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
    }
    prepare_role(&sdir, "director");
    let work = sdir.join("work/integration");
    let director_env = env_for(&env, "director");
    for cmd in [
        r#"python3 -c 'print(1)'"#.to_string(),
        r#"python3 -I -c 'import base64; base64.main()'"#.to_string(),
        r#"python3 -I -c 'import sys; fromx = sys'"#.to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
    let safe = r#"python3 -I -c 'print(1)'"#;
    let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, safe));
    assert_verdict(&out, "allow", false, &format!("director: {safe}"));
}

#[test]
fn t47_d5_subshell_and_nested_cwd_writes_are_not_allowed() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        let scratch = sdir.join("roles").join(role).join("scratch");
        for cmd in [
            format!("(cd {} && touch pwn.txt)", repo.display()),
            format!("(cd {}; echo x > pwn.txt)", repo.display()),
            format!("(true) && cd {} && rm README.md", repo.display()),
            format!("cd {} && echo $(touch pwn.txt)", repo.display()),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &scratch, &bash_payload(&scratch, &cmd));
            assert_not_allowed(&out, &format!("{role} from scratch: {cmd}"));
        }
        // Fixed tiers now ask on any substitution, even one proven inside
        // the roots.
        let safe = "echo $(cat README.md)";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, safe));
        assert_not_allowed(&out, &format!("{role}: {safe}"));
    }
    prepare_role(&sdir, "director");
    let work = sdir.join("work/integration");
    let director_env = env_for(&env, "director");
    for cmd in [
        format!("(cd {} && touch pwn.txt)", repo.display()),
        format!("(cd {}; echo x > pwn.txt)", repo.display()),
        format!("(true) && cd {} && rm README.md", repo.display()),
        format!("cd {} && echo $(touch pwn.txt)", repo.display()),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d5_attached_flags_dash_targets_and_archive_dirs_are_not_allowed() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        let scratch = sdir.join("roles").join(role).join("scratch");
        for cmd in [
            // Attached short options carry the target directory.
            "cp -t. \"$ROLE_SCRATCH_DIR/Cargo.toml\"".to_string(),
            "mv -t. \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "install -t. \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "ln -st. \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "mktemp -p.".to_string(),
            // `-` is a literal file name, not stdin, for write targets.
            "echo x > -".to_string(),
            "touch -- -".to_string(),
            "mkdir -- -".to_string(),
            "cp README.md -- -".to_string(),
            "mv \"$ROLE_SCRATCH_DIR/x\" -- -".to_string(),
            "truncate -s 0 -- -".to_string(),
            // List flags after the archive are member names, not list mode.
            "unzip README.md -l".to_string(),
            "unzip README.md -- -l".to_string(),
            // Every -C transition must stay inside the allowed roots.
            "tar -xf \"$ROLE_SCRATCH_DIR/a.tar\" -C . evil -C \"$ROLE_SCRATCH_DIR\"".to_string(),
            "tar -xPf \"$ROLE_SCRATCH_DIR/a.tar\" -C \"$ROLE_SCRATCH_DIR\"".to_string(),
            "tar -cf \"$ROLE_SCRATCH_DIR/out.tar\" -C /etc passwd -C \"$ROLE_SCRATCH_DIR\""
                .to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        for cmd in [
            format!("patch -d{} < \"$ROLE_SCRATCH_DIR/p.diff\"", repo.display()),
            format!(
                "patch -o{}/pwn \"$ROLE_SCRATCH_DIR/a.txt\" \"$ROLE_SCRATCH_DIR/p.diff\"",
                repo.display()
            ),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &scratch, &bash_payload(&scratch, &cmd));
            assert_not_allowed(&out, &format!("{role} from scratch: {cmd}"));
        }
        for cmd in [
            "tar -C \"$ROLE_SCRATCH_DIR\" -xf \"$ROLE_SCRATCH_DIR/a.tar\"".to_string(),
            "unzip -l README.md".to_string(),
        ] {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let cmd = "mktemp -p \"$ROLE_SCRATCH_DIR\"";
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, cmd));
        assert_verdict(&out, "allow", false, &format!("{role}: {cmd}"));
    }
    prepare_role(&sdir, "director");
    let work = sdir.join("work/integration");
    let director_env = env_for(&env, "director");
    for cmd in [
        format!("make -C{} build", repo.display()),
        format!("env -C{} touch pwn.txt", repo.display()),
        "tar -xPf \"$ROLE_SCRATCH_DIR/a.tar\" -C \"$ROLE_SCRATCH_DIR\"".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn t47_d6_cd_roundtrip_with_substitution_is_not_allowed() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        let scratch = sdir.join("roles").join(role).join("scratch");
        // The substitution was proven against the starting scratch cwd, but
        // the shell runs it after `cd <repo>`; a second cd back to scratch
        // keeps the final cwd equal to the initial one.
        let cmd = format!(
            "cd {} && echo $(touch pwn.txt) && cd {} && pwd",
            repo.display(),
            scratch.display()
        );
        let out = invoke_pi(&["pi"], &role_env, &scratch, &bash_payload(&scratch, &cmd));
        assert_not_allowed(&out, &format!("{role} from scratch: {cmd}"));
        let safe = format!(
            "cd {} && touch y && cd {} && pwd",
            scratch.display(),
            scratch.display()
        );
        let out = invoke_pi(&["pi"], &role_env, &scratch, &bash_payload(&scratch, &safe));
        assert_verdict(&out, "allow", false, &format!("{role}: {safe}"));
    }
    prepare_role(&sdir, "director");
    let work = sdir.join("work/integration");
    let director_env = env_for(&env, "director");
    let cmd = format!(
        "cd {} && echo $(touch pwn.txt) && cd {} && pwd",
        repo.display(),
        work.display()
    );
    let out = invoke_pi(&["pi"], &director_env, &work, &bash_payload(&work, &cmd));
    assert_not_allowed(&out, &format!("director: {cmd}"));
}
