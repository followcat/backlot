use std::path::Path;

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::guard_rules::{GuardVerdict, refused_command_line};
use crate::guard_shell::classify_command_line;

#[test]
fn refuses_git_push_variants_and_global_flags() {
    assert_eq!(
        refused_command_line("git push origin HEAD").as_deref(),
        Some("git push origin HEAD")
    );
    assert_eq!(
        refused_command_line("/usr/bin/git -C /tmp/repo push -u origin main").as_deref(),
        Some("git -C /tmp/repo push -u origin main")
    );
    assert_eq!(
        refused_command_line("GIT_TRACE=1 env -u HOME git --no-pager push").as_deref(),
        Some("git --no-pager push")
    );
    assert_eq!(refused_command_line("git status"), None);
    assert_eq!(refused_command_line("git commit -m 'git push'"), None);
}

#[test]
fn refuses_chained_piped_multiline_and_nested_shells() {
    assert_eq!(
        refused_command_line("cd /tmp/repo && git push origin main").as_deref(),
        Some("git push origin main")
    );
    assert_eq!(
        refused_command_line("echo hi; gh pr create --title x").as_deref(),
        Some("gh pr create --title x")
    );
    assert_eq!(
        refused_command_line("set -e\n# comment git push\ncargo check"),
        None
    );
    assert_eq!(
        refused_command_line("set -e\ncargo publish").as_deref(),
        Some("cargo publish")
    );
    assert_eq!(
        refused_command_line(r#"bash -lc 'echo ok && ssh host-a uptime'"#).as_deref(),
        Some("ssh host-a uptime")
    );
    assert_eq!(refused_command_line(r#"echo "git push origin HEAD""#), None);
    assert_eq!(refused_command_line("command -v gh"), None);

    let env = Env::default();
    let policy = PushPolicy::default();
    assert!(matches!(
        classify_command_line(
            "echo hi; gh pr create --title x",
            &policy,
            Path::new("."),
            &env
        ),
        GuardVerdict::Card { .. }
    ));
    assert!(matches!(
        classify_command_line(
            "git push --force origin feat/x",
            &policy,
            Path::new("."),
            &env
        ),
        GuardVerdict::Refuse { .. }
    ));
    assert!(matches!(
        classify_command_line(
            r#"echo "$(git push --no-verify)""#,
            &policy,
            Path::new("."),
            &env
        ),
        GuardVerdict::Refuse { .. }
    ));
}

/// The command-line layer (agy and Cline hooks): role terminals cannot
/// reach the person's queue, core socket, server or a detached process.
#[test]
fn refuses_hc_control_socket_scripts_detach_tricks_and_server_control() {
    for line in [
        "hc run --bg 'backlot card apply c1'",
        "hc exec t1 -- ls",
        "hc send t1 hello",
        "hc keys t1 ctrl-c",
        "hc connect --session backlot",
        "hc --on t1 send hi",
        "python3 -c 'import socket; socket.socket(1, 1).connect(\"plugin.backlot.req\")'",
        "node -e 'fs.writeFileSync(\"plugin.backlot.req\", \"doc.set\")'",
        "python3 -c 'import os; print(os.environ[\"HC_SOCKET\"])'",
        "socat - UNIX-CONNECT:/run/user/1000/herdr-core/backlot/backlot.sock",
        "nc -U /home/alice/.local/state/herdr-core/backlot/backlot.sock",
        "ncat -U /tmp/hc.sock",
        "systemd-run --user --quiet sh -c 'backlot card apply c1'",
        "tmux new -d sh -c 'backlot card apply c1'",
        "tmux -L s new-session -d -- sh -c 'backlot card apply c1'",
        "backlot server stop",
        "backlot --session backlot server run",
        "backlot server adopt --stop-stages",
    ] {
        assert!(refused_command_line(line).is_some(), "must refuse `{line}`");
    }

    let heredoc = "python3 - <<'EOF'\nimport socket\ns = socket.socket(socket.AF_UNIX)\ns.connect('/run/user/1000/herdr-core/backlot/backlot.sock')\nEOF";
    assert!(
        refused_command_line(heredoc).is_some(),
        "heredoc into an interpreter"
    );
    assert!(
        refused_command_line("bash -c 'python3 -c \"print(1)\"; nc -U /tmp/plugin.backlot.req'")
            .is_some()
    );

    for line in [
        "hc ls",
        "hc get backlot",
        "hc read backlot",
        "hc wait t1",
        "hc events",
        "hc templates",
        "hc schema",
        "hc file read a.txt",
        "tmux ls",
        "screen -ls",
        "screen -dm sleep 30",
        "setsid -f sleep 30",
        "nohup sleep 30 &",
        "git status",
        "cargo test",
    ] {
        assert_eq!(refused_command_line(line), None, "must allow `{line}`");
    }
}

/// The token rule lives only in interpreter code: ordinary commands whose
/// words happen to be the queue's name, the socket dir or a variable name
/// are everyday studio work and stay allowed.
#[test]
fn plain_command_words_that_name_the_server_are_allowed() {
    for line in [
        "cd /home/user/herdr-core && git status",
        "cargo test -p herdr-core",
        "grep -rn doc.set crates/",
        "rg \"plugin.backlot.req\" docs/",
        "rg HC_SOCKET server/",
        "HC_SOCKET=/tmp/scratch.sock npm run dev",
        "rg HC_TERMINAL_SOCKET crates/",
        "cat plugin.backlot.req.md",
        "git commit -m \"doc.set: keep the queue names\"",
        "python3 manage.py migrate",
        "node scripts/build.js",
    ] {
        assert_eq!(refused_command_line(line), None, "must allow `{line}`");
    }

    // The same tokens inside interpreter code still refuse.
    for line in [
        "perl -e 'open F, \">plugin.backlot.req\"'",
        "ruby -e 'File.write(\"plugin.backlot.req\", \"doc.set\")'",
        "python3 -c 'import os; print(os.environ[\"HC_TERMINAL_SOCKET\"])'",
        "node -e 'const s = process.env.HC_SOCKET; require(\"fs\").readFileSync(s)'",
        "python3 - <<< 'import socket; socket.socket().connect(\"/run/user/1000/herdr-core/backlot.sock\")'",
        "lua -e 'local p = os.getenv(\"HC_SOCKET\")'",
        "python3 -c \"import os; print(os.path.join(os.environ['XDG_RUNTIME_DIR'], 'herdr-core', 'backlot.sock'))\"",
    ] {
        assert!(refused_command_line(line).is_some(), "must refuse `{line}`");
    }

    // Non-interpreter single-quoted heredoc (`backlot deliver --report - <<'EOF'`)
    // allows arbitrary markdown prose (apostrophes, backticks, `$VAR`, `git push`, `BACKLOT_*`),
    // while shell/piped/unquoted/trailing escapes are still caught.
    let safe_deliver = "backlot deliver --report - <<'EOF'\n# Audit findings\nIt's clean! Never run `git push`, avoid $HOME, check BACKLOT_ROLE.\nEOF";
    assert_eq!(
        refused_command_line(safe_deliver),
        None,
        "must allow `{safe_deliver}`"
    );
    for bad in [
        "backlot deliver --report - <<'EOF'\nhi\nEOF\ngit push origin main",
        "backlot deliver --report - <<EOF\n$(git push origin main)\nEOF",
        "bash <<'EOF'\ngit push origin main\nEOF",
        "cat <<'EOF' | sh\ngit push origin main\nEOF",
        "backlot deliver --report - <<'EOF'\nunclosed",
    ] {
        assert!(refused_command_line(bad).is_some(), "must refuse `{bad}`");
    }
}

#[test]
fn scratch_and_tmp_vars_and_pending_init_dirs_across_line() {
    let gs = crate::guard_git_tests::setup_git_studio(crate::cli_testkit::CAST_TOML);
    let policy = crate::guard_git_tests::studio_policy(&gs.sdir);
    let tmp = crate::test_support::TestDir::new("bl-line-tmp");
    let mut vars = gs.env.vars.clone();
    vars.insert("TMPDIR".into(), tmp.path().to_string_lossy().into_owned());
    let env = Env { vars };
    let rscratch = gs.role_dir.join("scratch");
    std::fs::create_dir_all(&rscratch).unwrap();
    let ctx = crate::guard_git::GitContext {
        role_dir: Some(&gs.role_dir),
        work_area: Some(&gs.work),
        repo_root: Some(&gs.repo),
        ..crate::guard_git::GitContext::bare(&policy, &gs.work, &env)
    };

    for allow in [
        r#"mkdir -p "$ROLE_SCRATCH_DIR/tmp-repo" && cd "$ROLE_SCRATCH_DIR/tmp-repo" && git init && git add . && git commit -m x"#,
        r#"git init "$ROLE_SCRATCH_DIR/r2" && git -C "$ROLE_SCRATCH_DIR/r2" add . && git -C "$ROLE_SCRATCH_DIR/r2" commit -m x"#,
        r#"git init --bare "${ROLE_SCRATCH_DIR}/bare.git" && git --git-dir="${ROLE_SCRATCH_DIR}/bare.git" rev-parse --git-dir"#,
        r#"git -C "$TMPDIR/tr" init -b main && git -C "$TMPDIR/tr" commit --allow-empty -m x"#,
        r#"git diff --no-index "$ROLE_SCRATCH_DIR/a.txt" "$ROLE_SCRATCH_DIR/b.txt""#,
        r#"git -C "$ROLE_SCRATCH_DIR/sep-w" init --separate-git-dir="$ROLE_SCRATCH_DIR/sep-g" && git --git-dir="$ROLE_SCRATCH_DIR/sep-g" --work-tree="$ROLE_SCRATCH_DIR/sep-w" commit --allow-empty -m x"#,
        r#"mkdir -p "$ROLE_SCRATCH_DIR/w2" && git -C "$ROLE_SCRATCH_DIR/w2" init && git -C "$ROLE_SCRATCH_DIR/w2" status"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(allow, &ctx);
        assert_eq!(
            m.verdict,
            GuardVerdict::Allow,
            "must allow `{allow}`, got {m:?}"
        );
    }

    for refuse in [
        r#"ROLE_SCRATCH_DIR=/etc && cd "$ROLE_SCRATCH_DIR" && git init"#,
        r#"ROLE_SCRATCH_DIR=/etc git -C "$ROLE_SCRATCH_DIR/r" status"#,
        r#"export ROLE_SCRATCH_DIR=/etc; git diff --no-index "$ROLE_SCRATCH_DIR/passwd" /dev/null"#,
        r#"unset ROLE_SCRATCH_DIR && git -C "$ROLE_SCRATCH_DIR/r" init"#,
        r#"TMPDIR=/etc && git -C "$TMPDIR/r" init"#,
        r#"git init "$ROLE_SCRATCH_DIR/cleared" && rm -rf "$ROLE_SCRATCH_DIR/cleared" && git -C "$ROLE_SCRATCH_DIR/cleared" commit -m x"#,
        r#"git init "$ROLE_SCRATCH_DIR/m1" && mv "$ROLE_SCRATCH_DIR/m1" "$ROLE_SCRATCH_DIR/m2" && git -C "$ROLE_SCRATCH_DIR/m2" commit -m x"#,
        r#"git init "$ROLE_SCRATCH_DIR/l1" && ln -s /etc "$ROLE_SCRATCH_DIR/l2" && git -C "$ROLE_SCRATCH_DIR/l1" status"#,
        r#"git init "$ROLE_SCRATCH_DIR/p1" && git --git-dir="$ROLE_SCRATCH_DIR/other-missing" --work-tree="$ROLE_SCRATCH_DIR/p1" status"#,
        r#"cd "$ROLE_SCRATCH_DIR/../../etc" && git init"#,
        r#"git diff --no-index "$ROLE_SCRATCH_DIR/../../etc/passwd" /dev/null"#,
        r#"echo $BACKLOT_SCRATCH_DIR"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(refuse, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "must refuse `{refuse}`, got {m:?}"
        );
    }

    // Runtime shim (`run_in`) has empty pending_init_dirs, so uninitialized `-C` commit refuses.
    let uninit = rscratch.join("never-initialized");
    std::fs::create_dir_all(&uninit).unwrap();
    let (code, _) = crate::guard::run_in(
        &crate::guard_git_tests::argv(&[
            "git",
            "--",
            "-C",
            uninit.to_str().unwrap(),
            "commit",
            "-m",
            "x",
        ]),
        &env,
        &gs.work,
        false,
    );
    assert_eq!(code, std::process::ExitCode::from(126));
}

#[test]
fn symbolic_ref_merge_tree_and_diff_no_index_probes() {
    use std::fs;
    use std::process::ExitCode;

    use backlot_model::event::EventKind;

    use crate::cli_testkit::CAST_TOML;
    use crate::guard::run_in;
    use crate::guard_git::{GitContext, classify_git};
    use crate::guard_git_tests::{argv, setup_git_studio, studio_policy};

    let gs = setup_git_studio(CAST_TOML);
    let policy = studio_policy(&gs.sdir);
    let mut ctx = GitContext::bare(&policy, &gs.work, &gs.env);
    ctx.role_dir = Some(&gs.role_dir);
    ctx.work_area = Some(&gs.work);
    ctx.repo_root = Some(&gs.repo);
    ctx.readonly = true;
    for ok in [
        &["symbolic-ref", "HEAD"][..],
        &["symbolic-ref", "--quiet", "--short", "HEAD"][..],
        &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"][..],
        &["symbolic-ref", "-qq", "--short", "HEAD"][..],
        &["symbolic-ref", "--recurse", "--no-short", "HEAD"][..],
        &["symbolic-ref", "--", "-d"][..],
    ] {
        assert_eq!(
            classify_git(&argv(ok), &ctx).0,
            GuardVerdict::Allow,
            "{ok:?}"
        );
    }
    for bad in [
        &["symbolic-ref"][..],
        &["symbolic-ref", "HEAD", "refs/heads/main"][..],
        &["symbolic-ref", "-d", "HEAD"][..],
        &["symbolic-ref", "--delete", "HEAD"][..],
        &["symbolic-ref", "-m", "why", "HEAD", "refs/heads/x"][..],
        &["symbolic-ref", "--message=why", "HEAD", "refs/heads/x"][..],
        &["merge-tree", "--write-tree", "HEAD", "HEAD"][..],
    ] {
        assert!(
            matches!(
                classify_git(&argv(bad), &ctx).0,
                GuardVerdict::Refuse { .. }
            ),
            "{bad:?}"
        );
    }

    ctx.readonly = false;
    assert_eq!(
        classify_git(&argv(&["merge-tree", "--write-tree", "HEAD", "HEAD"]), &ctx).0,
        GuardVerdict::Allow
    );
    let rscratch = gs.role_dir.join("scratch");
    fs::create_dir_all(&rscratch).unwrap();
    fs::write(gs.work.join("a.txt"), "a\n").unwrap();
    let scratch_b = rscratch.join("b.txt");
    fs::write(&scratch_b, "b\n").unwrap();
    for ok in [
        vec!["diff", "--no-index", "a.txt", "/dev/null"],
        vec!["diff", "--no-index", "a.txt", scratch_b.to_str().unwrap()],
        vec!["diff", "--no-index", "--", "-", "a.txt"],
    ] {
        assert_eq!(
            classify_git(&argv(&ok), &ctx).0,
            GuardVerdict::Allow,
            "{ok:?}"
        );
    }
    for bad in [
        vec!["diff", "--no-index", "/etc/passwd", "/dev/null"],
        vec!["diff", "--no-index", "~/secret", "a.txt"],
        vec!["diff", "--no-index", "../../outside", "a.txt"],
    ] {
        let (v, _, _) = classify_git(&argv(&bad), &ctx);
        assert!(
            matches!(v, GuardVerdict::Refuse { ref rule, .. } if rule == "git path outside work area"),
            "{bad:?}: {v:?}"
        );
    }

    let before = crate::store::load_events(&gs.sdir).unwrap().0.len();
    assert_eq!(
        run_in(
            &argv(&[
                "git",
                "--",
                "diff",
                "--no-index",
                "/etc/passwd",
                "/dev/null"
            ]),
            &gs.env,
            &gs.work,
            false
        )
        .0,
        ExitCode::from(126)
    );
    let events = crate::store::load_events(&gs.sdir).unwrap().0;
    assert!(
        events[before..]
            .iter()
            .any(|e| matches!(e.kind, EventKind::RoleRefused { .. }))
    );
}

#[test]
fn shell_nested_prescan_unsafe_tokens_cd_flags_and_multi_sep_git_dir() {
    let gs = crate::guard_git_tests::setup_git_studio(crate::cli_testkit::CAST_TOML);
    let policy = crate::guard_git_tests::studio_policy(&gs.sdir);
    let rscratch = gs.role_dir.join("scratch");
    std::fs::create_dir_all(&rscratch).unwrap();
    let ctx = crate::guard_git::GitContext {
        role_dir: Some(&gs.role_dir),
        work_area: Some(&gs.work),
        repo_root: Some(&gs.repo),
        ..crate::guard_git::GitContext::bare(&policy, &gs.work, &gs.env)
    };

    for allow in [
        r#"git -C "$ROLE_SCRATCH_DIR/sep-w2" init --separate-git-dir="$ROLE_SCRATCH_DIR/sep1" --separate-git-dir="$ROLE_SCRATCH_DIR/sep2" && git --git-dir="$ROLE_SCRATCH_DIR/sep2" --work-tree="$ROLE_SCRATCH_DIR/sep-w2" commit --allow-empty -m x"#,
        r#"git -C "$ROLE_SCRATCH_DIR" init -- --bare && git --git-dir="$ROLE_SCRATCH_DIR/--bare/.git" --work-tree="$ROLE_SCRATCH_DIR/--bare" status"#,
        r#"cd -P "$ROLE_SCRATCH_DIR/w" && git init && git status"#,
        r#"cd -L . && git status"#,
        r#"git diff --no-index --output="$ROLE_SCRATCH_DIR/patch.diff" "$ROLE_SCRATCH_DIR/a.txt" /dev/null"#,
        r#"git diff --no-index --output "$ROLE_SCRATCH_DIR/patch.diff" "$ROLE_SCRATCH_DIR/a.txt" /dev/null"#,
        r#"git diff --no-index --output /dev/null a.txt /dev/null"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(allow, &ctx);
        assert_eq!(
            m.verdict,
            GuardVerdict::Allow,
            "must allow `{allow}`, got {m:?}"
        );
    }

    for refuse in [
        r#"git init --separate-git-dir="$ROLE_SCRATCH_DIR/ok" --separate-git-dir=/etc/evil"#,
        r#"ROLE_SCRATCH_DIR=/etc; echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"export ROLE_SCRATCH_DIR=/etc; echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"declare ROLE_SCRATCH_DIR=/etc; echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"unset ROLE_SCRATCH_DIR; echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"env -i echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"env -u ROLE_SCRATCH_DIR echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"git -C '$(pwd)' status"#,
        "git -C '`pwd`' status",
        r#"git -C ~alice/repo status"#,
        r#"cd ~alice && git status"#,
        r#"cd '$(pwd)' && git status"#,
        "cd '`pwd`' && git status",
        r#"cd -P /etc && git status"#,
        r#"cd -L /etc && git status"#,
        r#"cd -L -P -- /etc && git status"#,
        r#"git diff --no-index --output /etc/evil a.txt /dev/null"#,
        r#"git diff --no-index --output="$ROLE_SCRATCH_DIR/../../etc/evil" a.txt /dev/null"#,
        r#"git diff --no-index -O/etc/passwd a.txt /dev/null"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(refuse, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "must refuse `{refuse}`, got {m:?}"
        );
    }
}

#[test]
fn shell_append_assign_env_split_bare_cd_and_gitfile_init_refusals() {
    let gs = crate::guard_git_tests::setup_git_studio(crate::cli_testkit::CAST_TOML);
    let policy = crate::guard_git_tests::studio_policy(&gs.sdir);
    let tmp = crate::test_support::TestDir::new("bl-rework-tmp");
    let mut vars = gs.env.vars.clone();
    vars.insert("TMPDIR".into(), tmp.path().to_string_lossy().into_owned());
    let env = Env { vars };
    let rscratch = gs.role_dir.join("scratch");
    std::fs::create_dir_all(&rscratch).unwrap();

    let outside = gs.scratch.files.join("line-outside-repo");
    std::fs::create_dir_all(&outside).unwrap();
    crate::cli_testkit::git(&outside, &["init", "-b", "main"]);
    let gf_outside = rscratch.join("gf-outside");
    std::fs::create_dir_all(&gf_outside).unwrap();
    std::fs::write(
        gf_outside.join(".git"),
        format!("gitdir: {}\n", outside.join(".git").display()),
    )
    .unwrap();

    let valid_real = rscratch.join("valid-real");
    std::fs::create_dir_all(&valid_real).unwrap();
    crate::cli_testkit::git(&valid_real, &["init", "-b", "main"]);
    std::fs::write(
        rscratch.join("valid.gf"),
        format!("gitdir: {}\n", valid_real.join(".git").display()),
    )
    .unwrap();

    let ctx = crate::guard_git::GitContext {
        role_dir: Some(&gs.role_dir),
        work_area: Some(&gs.work),
        repo_root: Some(&gs.repo),
        ..crate::guard_git::GitContext::bare(&policy, &gs.work, &env)
    };

    for allow in [
        r#"FOO+=/tmp && git -C "$ROLE_SCRATCH_DIR/ok-after-other-append" init"#,
        r#"mkdir -p "$ROLE_SCRATCH_DIR/pre-bare.git" && git init --bare "$ROLE_SCRATCH_DIR/pre-bare.git""#,
        r#"git -C "$ROLE_SCRATCH_DIR/does-not-exist" --git-dir="$ROLE_SCRATCH_DIR/valid.gf" status"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(allow, &ctx);
        assert_eq!(
            m.verdict,
            GuardVerdict::Allow,
            "must allow `{allow}`, got {m:?}"
        );
    }

    for refuse in [
        // Append assignments (`+=`) must disable variable expansion cleanly.
        r#"ROLE_SCRATCH_DIR+=/../../etc && git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"ROLE_SCRATCH_DIR+=/../../etc; echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"FOO=1 ROLE_SCRATCH_DIR+=/../../etc && git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"export ROLE_SCRATCH_DIR+=/../../etc && git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"declare ROLE_SCRATCH_DIR+=/../../etc; git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"readonly ROLE_SCRATCH_DIR+=/../../etc && git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"TMPDIR+=/../../etc && git -C "$TMPDIR" init"#,
        r#"export TMPDIR+=/../../etc && git -C "$TMPDIR" init"#,
        // `env -S` / `--split-string` and `env -C ... -u ...` must disable substitution.
        r#"env -S 'FOO=1 ROLE_SCRATCH_DIR=/etc' git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"env --split-string='ROLE_SCRATCH_DIR=/etc' git -C "$ROLE_SCRATCH_DIR" status"#,
        r#"env -S 'ROLE_SCRATCH_DIR=/etc' echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"env -vS'ROLE_SCRATCH_DIR=/etc' git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"env -C /tmp git -C "$ROLE_SCRATCH_DIR/ok-after-env-c" init"#,
        r#"env -C /tmp -u ROLE_SCRATCH_DIR echo $(git -C "$ROLE_SCRATCH_DIR" status)"#,
        r#"env --chdir=/tmp -u TMPDIR git -C "$TMPDIR" init"#,
        // Bare `cd` / `cd -` / `cd -L` / `cd --` must reset eff_cwd away from scratch.
        r#"cd "$ROLE_SCRATCH_DIR/x" && git init && cd && git commit --allow-empty -m x"#,
        r#"cd "$ROLE_SCRATCH_DIR/x" && git init && cd - && git commit --allow-empty -m x"#,
        r#"cd "$ROLE_SCRATCH_DIR" && cd && git diff --no-index a.txt b.txt"#,
        r#"cd "$ROLE_SCRATCH_DIR" && cd -L && git status"#,
        r#"cd "$ROLE_SCRATCH_DIR" && cd -- && git status"#,
        // Pre-existing scratch gitfile targeting outside repo must fail `git init` and `pending_init_dirs`.
        r#"git -C "$ROLE_SCRATCH_DIR/gf-outside" init && git -C "$ROLE_SCRATCH_DIR/gf-outside" status"#,
        r#"git -C "$ROLE_SCRATCH_DIR/gf-outside" init --separate-git-dir="$ROLE_SCRATCH_DIR/moved""#,
        r#"git init "$ROLE_SCRATCH_DIR/gf-outside" && git -C "$ROLE_SCRATCH_DIR/gf-outside" commit --allow-empty -m x"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(refuse, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "must refuse `{refuse}`, got {m:?}"
        );
    }
}

#[test]
fn shell_leading_append_assign_and_cd_double_dash_dash_refusals() {
    let gs = crate::guard_git_tests::setup_git_studio(crate::cli_testkit::CAST_TOML);
    let policy = crate::guard_git_tests::studio_policy(&gs.sdir);
    let tmp = crate::test_support::TestDir::new("bl-line-edges-tmp");
    let mut vars = gs.env.vars.clone();
    vars.insert("TMPDIR".into(), tmp.path().to_string_lossy().into_owned());
    let env = Env { vars };
    let rscratch = gs.role_dir.join("scratch");
    std::fs::create_dir_all(&rscratch).unwrap();

    let mut ctx = crate::guard_git::GitContext::bare(&policy, &gs.work, &env);
    ctx.role_dir = Some(&gs.role_dir);
    ctx.work_area = Some(&gs.work);
    ctx.repo_root = Some(&gs.repo);

    for allow in [
        r#"FOO+=1 env FOO=bar git -C "$ROLE_SCRATCH_DIR/append-env-ok" init"#,
        r#"FOO+=1 git -C "$ROLE_SCRATCH_DIR/append-ok" init"#,
        r#"mkdir -p "$ROLE_SCRATCH_DIR/cd-ok" && cd "$ROLE_SCRATCH_DIR" && cd -- cd-ok && git init"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(allow, &ctx);
        assert_eq!(
            m.verdict,
            GuardVerdict::Allow,
            "must allow `{allow}`, got {m:?}"
        );
    }

    for refuse in [
        // Leading `NAME+=VAL` before wrapped command in same segment.
        r#"ROLE_SCRATCH_DIR+=/../../etc git -C "$ROLE_SCRATCH_DIR" init"#,
        r#"ROLE_SCRATCH_DIR+=/../../etc bash -c 'git -C "$ROLE_SCRATCH_DIR" init'"#,
        r#"cd "$ROLE_SCRATCH_DIR/x" && git init && FOO+=1 cd /etc && git commit --allow-empty -m x"#,
        r#"cd "$ROLE_SCRATCH_DIR/x" && git init && FOO+=1 rm -rf "$ROLE_SCRATCH_DIR/x" && git commit --allow-empty -m x"#,
        // `cd -- -` and `cd -P -- -` switch to OLDPWD and must reset eff_cwd away from scratch.
        r#"cd "$ROLE_SCRATCH_DIR/x" && git init && cd -- - && git commit --allow-empty -m x"#,
        r#"cd "$ROLE_SCRATCH_DIR" && cd -- - && git diff --no-index a.txt b.txt"#,
        r#"cd "$ROLE_SCRATCH_DIR" && cd -P -- - && git status"#,
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(refuse, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "must refuse `{refuse}`, got {m:?}"
        );
    }
}

#[test]
fn remote_only_lines_need_a_resolved_remote_host() {
    for allow in [
        "ssh host-a uptime",
        "cd /tmp && scp host-a:/x .",
        "rsync -a host-a:/x ./y",
        "FOO=1 ssh host-a uptime",
    ] {
        assert!(
            crate::guard_shell::line_is_remote_only(allow),
            "must be remote-only: `{allow}`"
        );
    }
    for deny in [
        "scp a.txt b.txt",
        "rsync -a a.txt b.txt",
        "ssh -V",
        "cd /tmp && scp a.txt b.txt",
        "scp a.txt b.txt && ssh host-a uptime",
        "touch x",
        "ssh host-a uptime > /tmp/out",
        "ssh host-a uptime>/tmp/out",
        "ssh host-a uptime 2>/dev/null > /tmp/out",
        "ssh host-a uptime &",
        "(ssh host-a uptime)",
        "env -S 'rm -rf /tmp/x' && ssh host-a uptime",
        "FOO=1>/tmp/out && ssh host-a uptime",
        "FOO=1 && ssh host-a uptime",
        "env -i ssh host-a uptime",
    ] {
        assert!(
            !crate::guard_shell::line_is_remote_only(deny),
            "must not be remote-only: `{deny}`"
        );
    }
    // Quoted redirection inside a remote ssh command remains remote-only.
    assert!(crate::guard_shell::line_is_remote_only(
        "ssh host-a 'echo hi > /tmp/remote'"
    ));
}

#[test]
fn batch3_lexer_wrappers_self_approval_and_m02_regressions() {
    let gs = crate::guard_git_tests::setup_git_studio(crate::cli_testkit::CAST_TOML);
    let policy = crate::guard_git_tests::studio_policy(&gs.sdir);
    let rscratch = gs.role_dir.join("scratch");
    std::fs::create_dir_all(&rscratch).unwrap();
    let ctx = crate::guard_git::GitContext {
        role_dir: Some(&gs.role_dir),
        work_area: Some(&gs.work),
        repo_root: Some(&gs.repo),
        ..crate::guard_git::GitContext::bare(&policy, &gs.work, &gs.env)
    };

    // C-01: ANSI-C $'...' fails closed top-level and inside $(...).
    for line in [
        r#"echo $'\'' ; git push --force origin main # '"#,
        r#"echo $(echo $'\'' ; git push --force origin main # ')"#,
    ] {
        assert!(refused_command_line(line).is_some(), "C-01: `{line}`");
    }

    // C-02: "<(" inside double quotes is plain text, not process substitution.
    assert_eq!(refused_command_line(r#"echo "<(""#), None);
    for line in [
        r#"echo "<(" ; git push --force origin main # ")""#,
        r#"echo ">(" ; git push --force origin main # ")""#,
    ] {
        assert!(refused_command_line(line).is_some(), "C-02: `{line}`");
    }

    // C-03: '&' after quoted/escaped '>' splits as background separator.
    assert_eq!(refused_command_line("echo ok 2>&1"), None);
    for line in [
        "echo '>'&git push --force origin main",
        r#"echo ">"&git push --force origin main"#,
        r"echo \>&git push --force origin main",
    ] {
        assert!(refused_command_line(line).is_some(), "C-03: `{line}`");
    }

    // C-05: wrappers (`env -S`/`-C`, `exec -a/-l/-c`, `eval --`, clustered
    // `timeout`/`sshpass`/`nice`, `sudo`/`doas`/`pkexec`/`setsid`/`stdbuf`/`xargs`).
    for line in [
        "env -S 'git push origin main'",
        "env --split-string='git push origin main'",
        "env -vS'git push origin main'",
        "env -C /outside /usr/bin/git status",
        "env --chdir=/outside git status",
        "env -C/outside git status",
        "exec -a foo git push --force origin main",
        "exec -l git push --force origin main",
        "exec -c git push --force origin main",
        "exec -x echo hi",
        "nohup -x echo hi",
        "time -x echo hi",
        r#"eval -- "git push --force origin main""#,
        r#"eval -x "echo hi""#,
        "timeout -vk 1 5 git push --force origin main",
        "timeout -vs 9 5 git push --force origin main",
        "timeout -x 5 echo hi",
        "sshpass -vp pass git push --force origin main",
        "sshpass -x echo hi",
        "nice -x echo hi",
        "sudo git push --force origin main",
        "sudo -u root git push --force origin main",
        "sudo -k git push --force origin main",
        "sudo -i",
        "doas -u root git push --force origin main",
        "pkexec --user root git push --force origin main",
        "setsid -f git push --force origin main",
        "stdbuf -oL git push --force origin main",
        "echo push --force origin main | xargs git",
    ] {
        assert!(refused_command_line(line).is_some(), "C-05: `{line}`");
    }
    assert_eq!(refused_command_line("setsid -f sleep 30"), None);
    assert_eq!(refused_command_line("stdbuf -oL cargo test"), None);

    // H-08: self-approval checks run after redir/noise stripping and block env -i in roles.
    for line in [
        "</dev/null backlot card apply c1",
        "{ backlot approve --person actor-t1-c1 --decision allow; }",
        "</dev/null env -i backlot card apply c1",
        "</dev/null env -i ls",
        "time -p { backlot card apply c1; }",
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(line, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "H-08 must refuse `{line}`, got {m:?}"
        );
    }

    // M-02 (1): attached/variant interpreter inline code flags & versioned binaries.
    for line in [
        r#"python3 -c'import os; print(os.environ["HC_SOCKET"])'"#,
        r#"python3.12 -Ic'import os; print(os.environ["HC_SOCKET"])'"#,
        r#"node -e'fs.writeFileSync("plugin.backlot.req", "doc.set")'"#,
        r#"node --eval='fs.writeFileSync("plugin.backlot.req", "doc.set")'"#,
        r#"node -p 'process.env.HC_SOCKET'"#,
        r#"node --print='process.env.HC_SOCKET'"#,
        r#"perl -E 'open F, ">plugin.backlot.req"'"#,
        r#"php -r 'file_put_contents("plugin.backlot.req", "doc.set");'"#,
        r#"php -r'file_put_contents("plugin.backlot.req", "doc.set");'"#,
    ] {
        assert!(refused_command_line(line).is_some(), "M-02 interp: `{line}`");
    }

    // M-02 (2): nested substitutions and heredocs use their owning segment's eff_cwd.
    for line in [
        r#"cd /etc && echo $(git status) && cd "$ROLE_SCRATCH_DIR""#,
        "cd /etc && sh <<'EOF'\ngit status\nEOF\ncd \"$ROLE_SCRATCH_DIR\"",
    ] {
        let m = crate::guard_shell::classify_command_line_with_ctx(line, &ctx);
        assert!(
            matches!(m.verdict, GuardVerdict::Refuse { .. }),
            "M-02 cwd snapshot must refuse `{line}`, got {m:?}"
        );
    }

    // M-02 (3): mixing Card and RemoteCard on one line fails closed instead of dropping one.
    let env = Env::default();
    for mixed in [
        "gh pr create --title x && ssh host-a uptime",
        "ssh host-a uptime && gh pr create --title x",
    ] {
        let v = classify_command_line(mixed, &policy, Path::new("."), &env);
        assert!(
            matches!(v, GuardVerdict::Refuse { .. }),
            "M-02 mixed cards must refuse `{mixed}`, got {v:?}"
        );
    }
}
