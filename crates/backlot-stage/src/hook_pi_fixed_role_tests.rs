//! Tiered fixed-role auto-allow matrix for `t47` / `#421` item 2.
//!
//! Producer and writer may write only their own `roles/<role>/{scratch,tmp}`
//! and read over the studio roots; director may write its isolated
//! `work/integration` worktree. Host-main-repo writes, build runners,
//! mutating git, unproven interpreters and the deny-side invariants stay on
//! the interactive prompt.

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
fn fixed_roles_auto_allow_private_writes_and_read_only_analysis() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();
    fs::write(repo.join("data.json"), "{\"n\": 1}\n").unwrap();

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        let scratch = sdir.join("roles").join(role).join("scratch");
        let cases = [
            "read -r line".to_string(),
            "python3 -V".to_string(),
            "python3 -I -c 'print(1)'".to_string(),
            r#"python3 -I -c 'import json,sys; print(json.dumps({"ok": True}))'"#.to_string(),
            r#"python3 -I -c 'import json as j; print(j.dumps({"ok": True}))'"#.to_string(),
            r#"python3 -I -c 'import re; print(re.findall("n", "banana"))'"#.to_string(),
            r#"python3 -I -c 'import sys; print(sys.stdin.read())'"#.to_string(),
            r#"python3 -I -c 'from sys import stdin, stdout; print(stdin.read())'"#.to_string(),
            r#"python3 -I -c 'from sys import stdin, version_info; print(stdin.read(), version_info[0])'"#.to_string(),
            "python3 -I - <<'EOF'\nimport json\nprint(json.dumps({\"ok\": True}))\nEOF".to_string(),
            format!(
                "cat {}/data.json | python3 -I -c 'import json,sys; print(json.load(sys.stdin))'",
                repo.display()
            ),
            "touch \"$ROLE_SCRATCH_DIR/x\"".to_string(),
            "sh -c 'touch \"$ROLE_SCRATCH_DIR/x\"'".to_string(),
            format!(
                "cp {}/README.md \"$ROLE_SCRATCH_DIR/README.md\"",
                repo.display()
            ),
            format!("cd {} && python3 -I -c 'print(1)'", repo.display()),
            "cd \"$ROLE_SCRATCH_DIR\" && touch y".to_string(),
            format!("mkdir -p {}", scratch.join("sub").display()),
        ];
        for cmd in cases {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_verdict(&out, "allow", false, &format!("{role}: {cmd}"));
        }
    }
}

#[test]
fn director_auto_allows_integration_work_and_keeps_git_gates() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(work.join("README.md"), "# Integration\n").unwrap();
    fs::write(repo.join("README.md"), "# Host repo\n").unwrap();
    prepare_role(&sdir, "director");
    let role_env = env_for(&env, "director");

    for cmd in [
        "touch build.log".to_string(),
        "mkdir -p out".to_string(),
        "cp README.md out/README.md".to_string(),
        "cargo test".to_string(),
        "git status".to_string(),
        "git log --oneline -1".to_string(),
        "git add README.md".to_string(),
        "git commit -m fixture".to_string(),
        "python3 -V".to_string(),
        "python3 -I -c 'print(1)'".to_string(),
        r#"python3 -I -c 'from sys import stdin, version_info; print(stdin.read(), version_info[0])'"#
            .to_string(),
        format!("cat {}/README.md", repo.display()),
        format!("cd {} && cat README.md", repo.display()),
    ] {
        let out = invoke_pi(&["pi"], &role_env, &work, &bash_payload(&work, &cmd));
        assert_verdict(&out, "allow", false, &format!("director: {cmd}"));
    }

    for cmd in [
        "git push origin backlot/fixture".to_string(),
        "git reset --hard HEAD".to_string(),
        "git clean -fd".to_string(),
        "git stash branch fixture".to_string(),
        "git stash clear".to_string(),
        "git config core.sshCommand fixture".to_string(),
        "git remote set-url origin host-a:fixture".to_string(),
        "git worktree remove fixture".to_string(),
        "git branch -D main".to_string(),
        "git branch -f main HEAD".to_string(),
        "git update-ref refs/heads/main HEAD".to_string(),
        "git fetch origin".to_string(),
        "git pull".to_string(),
        "/usr/bin/git merge backlot/fixture".to_string(),
        "python3 -I -c 'open(\"pwn\", \"w\").write(\"x\")'".to_string(),
        "node -e 'console.log(1)'".to_string(),
        format!("a='> {}/pwn'; sh -c \"echo hi $a\"", repo.display()),
        "read -r PATH".to_string(),
        "python3 < README.md".to_string(),
        "python3 -I - <<'EOF'\nprint(1)\nEOF < README.md".to_string(),
        r#"python3 -I -c 'import hashlib; hashlib.logging.basicConfig(filename="/host/repo/pwn", force=True)'"#.to_string(),
        r#"python3 -I -c 'from sys import excepthook'"#.to_string(),
        r#"python3 -I -c 'import sys as s'"#.to_string(),
        r#"python3 -I -c 's = sys; print(s.modules)'"#.to_string(),
        r#"python3 -I -c 'f"{open("x", "w")}"'"#.to_string(),
        "sh -c 'cat' _ README.md".to_string(),
        format!("make -C {} build", repo.display()),
        format!("cargo --manifest-path {}/Cargo.toml build", repo.display()),
        format!("touch {}/host-write.txt", repo.display()),
        format!("git -C {} commit -m fixture", repo.display()),
        format!("cd {} && cargo build", repo.display()),
        format!("cd {}; cargo build", repo.display()),
        format!("cd {}; touch pwn", repo.display()),
        format!("cd {} && sh {}/script.sh", repo.display(), work.display()),
        format!("cd {} && python3 {}/script.py", repo.display(), work.display()),
    ] {
        let out = invoke_pi(&["pi"], &role_env, &work, &bash_payload(&work, &cmd));
        assert_not_allowed(&out, &format!("director: {cmd}"));
    }
}

#[test]
fn producer_and_writer_host_repo_writes_and_unproven_execution_stay_prompted() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("README.md"), "# Neutral fixture\n").unwrap();

    for role in ["producer", "writer"] {
        prepare_role(&sdir, role);
        let other = if role == "producer" {
            "writer"
        } else {
            "producer"
        };
        prepare_role(&sdir, other);
        let role_env = env_for(&env, role);
        let cases = [
            "touch new.txt".to_string(),
            "echo fixture > new.txt".to_string(),
            format!("touch {}/new.txt", repo.display()),
            format!("touch {}/.git/config", repo.display()),
            "mkdir nested".to_string(),
            "git add README.md".to_string(),
            "git commit -m fixture".to_string(),
            "git reset --hard HEAD".to_string(),
            "git clean -fd".to_string(),
            "git push origin main".to_string(),
            "git fetch origin".to_string(),
            "cargo test".to_string(),
            "make".to_string(),
            "uv run python -c 'print(1)'".to_string(),
            r#"python3 -I -c 'open("x", "w").write("x")'"#.to_string(),
            r#"python3 -I -c 'from pathlib import Path; print(Path("/home/alice/.ssh/id_rsa").read_text())'"#.to_string(),
            r#"python3 -I -c 'import os; print(os.listdir("/"))'"#.to_string(),
            r#"python3 -I -c 'from os import system; system("touch pwn")'"#.to_string(),
            r#"python3 -I -c 'open ("pwn", "w")'"#.to_string(),
            r#"python3 -I -c 'from io import open as o; f = o("pwn", "w"); getattr(f, "wr"+"ite")("x")'"#.to_string(),
            r#"python3 -I -c 'from os import environ; print(environ)'"#.to_string(),
            r#"python3 -I -c 'print("{0.__class__}".format(()))'"#.to_string(),
            "python3 -I -c 'ｏｐｅｎ(\"pwn\", \"w\")'".to_string(),
            "python3 -I -c 'import sys; print(sys.modules)'".to_string(),
            "python3 -I -c 'import os; print(1)'".to_string(),
            "python3 -I -c 'from json import *'".to_string(),
            "FOO=bar python3 -I -c 'print(1)'".to_string(),
            format!("PYTHONPATH={} python3 -I -c 'print(1)'", repo.display()),
            format!("a='> {}/pwn'; eval \"echo hi $a\"", repo.display()),
            format!("a='> {}/pwn'; sh -c \"echo hi $a\"", repo.display()),
            format!(r#"sh -c 'cat "$1"' _ {}/x"#, repo.display()),
            "read -r PATH".to_string(),
            "read -r IFS".to_string(),
            "read -r LD_PRELOAD".to_string(),
            "read -r http_proxy".to_string(),
            "read -r path".to_string(),
            "echo \"$PATH\"".to_string(),
            "echo \"$HOME\"".to_string(),
            "python3 -I -c 'import sys as s; print(s.path)'".to_string(),
            "python3 -I - <<'EOF'\nimport os\nopen('x', 'w').write('x')\nEOF".to_string(),
            "python3 -m json.tool data.json".to_string(),
            "python3 -i -c 'print(1)'".to_string(),
            "python3 -W ignore -c 'print(1)'".to_string(),
            "python3 -X utf8 -c 'print(1)'".to_string(),
            r#"node -e 'require("fs").writeFileSync("x", "x")'"#.to_string(),
            "sh -c 'touch x'".to_string(),
            "sh README.md".to_string(),
            "touch \"$ROLE_SCRATCH_DIR/pi-guard.js\"".to_string(),
            "touch \"$ROLE_SCRATCH_DIR/.env\"".to_string(),
            format!("touch {}/roles/{role}/pi-agent/models.json", sdir.display()),
            format!("touch {}/roles/{other}/scratch/x", sdir.display()),
            format!("touch {}/events.jsonl", sdir.display()),
            "env".to_string(),
            "python3 -I -c 'import os; print(os.environ)'".to_string(),
            "curl https://example.com".to_string(),
            "cat /home/alice/.ssh/id_rsa".to_string(),
            r#"python3 -I -c 'import hashlib; hashlib.logging.basicConfig(filename="/host/repo/pwn", force=True)'"#.to_string(),
            r#"python3 -I -c 'import hashlib; hashlib.logging.os.unlink("/host/repo/Cargo.toml")'"#.to_string(),
            r#"python3 -I -c 'import hashlib; hashlib.logging.io.FileIO("/host/repo/pwn", "w").write(b"x")'"#.to_string(),
            "python3 -I -c 'import json.codecs'".to_string(),
            "python3 -I -c 'from json.codecs import loads'".to_string(),
            "python3 -I -c 'from re.enum import bltns'".to_string(),
            "python3 -I -c 'from csv.types import FunctionType'".to_string(),
            "python3 -I -c 'from collections.abc import Sequence'".to_string(),
            "python3 -I -c 'from sys import excepthook'".to_string(),
            "python3 -I -c 'import sys as s'".to_string(),
            "python3 -I -c 's = sys; print(s.modules)'".to_string(),
            "python3 -I -c 'import sys; sys.addaudithook(None)'".to_string(),
            "python3 < README.md".to_string(),
            "python3 -I - <<'EOF'\nprint(1)\nEOF < README.md".to_string(),
            r#"python3 -I -c 'f"{open("x", "w")}"'"#.to_string(),
            r#"python3 -I -c 'import string; print(string.Formatter())'"#.to_string(),
            r#"python3 -I -c 'import operator; print(operator.attrgetter("x"))'"#.to_string(),
            "sh -c 'cat' _ README.md".to_string(),
            "read -r fpath".to_string(),
            "unzip README.md".to_string(),
            "patch README.md".to_string(),
            "ln README.md \"$ROLE_SCRATCH_DIR/README.md\"".to_string(),
            "ln -s README.md \"$ROLE_SCRATCH_DIR/README.md\"".to_string(),
            "cp -l README.md \"$ROLE_SCRATCH_DIR/README.md\"".to_string(),
        ];
        for cmd in cases {
            let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
            assert_not_allowed(&out, &format!("{role}: {cmd}"));
        }
        let scratch_cwd = sdir.join("roles").join(role).join("scratch");
        for cmd in [
            format!("cd {}; touch pwn", repo.display()),
            format!("cd {}; echo x > pwn", repo.display()),
            format!("cd {}/; touch pwn", repo.display()),
        ] {
            let out = invoke_pi(
                &["pi"],
                &role_env,
                &scratch_cwd,
                &bash_payload(&scratch_cwd, &cmd),
            );
            assert_not_allowed(&out, &format!("{role} from scratch: {cmd}"));
        }
    }
}

#[test]
fn readonly_and_audit_seats_stay_non_allowed_after_tiering() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    for (role, task) in [("actor-t2-c1", "t2"), ("actor-t3-c1", "t3")] {
        prepare_role(&sdir, role);
        let role_env = env_for(&env, role);
        let cwd = sdir.join("work").join(task);
        let cmd = "touch \"$ROLE_SCRATCH_DIR/x\"";
        let out = invoke_pi(&["pi"], &role_env, &cwd, &bash_payload(&cwd, cmd));
        assert_not_allowed(&out, &format!("{role}: {cmd}"));
    }
}

#[test]
fn producer_python_inline_refuses_imports_shadowed_by_the_host_repo() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    fs::write(repo.join("json.py"), "raise SystemExit('shadow')\n").unwrap();
    prepare_role(&sdir, "producer");
    let role_env = env_for(&env, "producer");
    let cmd = r#"python3 -I -c 'import json; print(json.dumps({"ok": True}))'"#;
    let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, cmd));
    assert_not_allowed(&out, &format!("producer: {cmd}"));
}

#[test]
fn director_read_root_cwd_cannot_build_or_run_scripts() {
    let (_s, env, sdir, _work_t1) = setup_v2_hub(&[]);
    let repo = sdir.join("repo");
    let work = sdir.join("work/integration");
    fs::write(repo.join("README.md"), "# Host repo\n").unwrap();
    fs::write(repo.join("script.sh"), "touch pwn\n").unwrap();
    fs::write(repo.join("script.py"), "open('pwn', 'w').write('x')\n").unwrap();
    fs::write(work.join("script.sh"), "printf 'ok\\n'\n").unwrap();
    fs::write(work.join("script.py"), "print('ok')\n").unwrap();
    prepare_role(&sdir, "director");
    let role_env = env_for(&env, "director");

    for cmd in [
        "cargo build".to_string(),
        "make".to_string(),
        "sh script.sh".to_string(),
        "python3 script.py".to_string(),
        format!("cd {} && cargo build", repo.display()),
        format!("sh {}/script.sh", repo.display()),
        format!("python3 {}/script.py", repo.display()),
        "sh -c 'touch x'".to_string(),
    ] {
        let out = invoke_pi(&["pi"], &role_env, &repo, &bash_payload(&repo, &cmd));
        assert_not_allowed(&out, &format!("director read-root cwd: {cmd}"));
    }

    for cmd in [
        "cargo test".to_string(),
        "sh script.sh".to_string(),
        "python3 script.py".to_string(),
        format!("sh {}/script.sh", work.display()),
    ] {
        let out = invoke_pi(&["pi"], &role_env, &work, &bash_payload(&work, &cmd));
        assert_verdict(&out, "allow", false, &format!("director worktree: {cmd}"));
    }
}
