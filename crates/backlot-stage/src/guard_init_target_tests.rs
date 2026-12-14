//! Regression tests for `t78` (`S7-3c`) supervision audit finding
//! `init-target-dir-throwaway-bypass`: positional `git init <dir>` containment
//! and relative flag resolution across `classify_git`, `pending_init_pair`,
//! `PreToolUse`, and the runtime shim.

use std::fs;
use std::io::Cursor;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::cli_testkit::CAST_TOML;
use crate::guard::{load_studio_guard_info, run_in};
use crate::guard_git::{GitContext, classify_git, pending_init_pair};
use crate::guard_git_env::{effective_cwd, normalize_resolve};
use crate::guard_git_parse::parse_git_invocation;
use crate::guard_git_tests::{GitStudio, setup_git_studio, studio_policy};
use crate::guard_rules::GuardVerdict;
use crate::guard_shell::classify_command_line_with_ctx;
use crate::hook::run_io_with_delay;
use crate::test_support::TestDir;

fn env_with(base: &Env, key: &str, val: &str) -> Env {
    let mut vars = base.vars.clone();
    vars.insert(key.into(), val.into());
    Env { vars }
}

fn sref(p: &Path) -> &str {
    p.to_str().unwrap()
}

struct InitHarness {
    gs: GitStudio,
    policy: PushPolicy,
}

impl InitHarness {
    fn new() -> Self {
        let gs = setup_git_studio(CAST_TOML);
        let policy = studio_policy(&gs.sdir);
        Self { gs, policy }
    }

    fn refuse(&self, label: &str, env: &Env, cmd: &str, line: &str) {
        let args: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        let info = load_studio_guard_info(env);
        let ctx = GitContext::from_info(&info, &self.policy, &self.gs.work, env);
        let (verdict, _, _) = classify_git(&args, &ctx);
        assert!(
            matches!(verdict, GuardVerdict::Refuse { .. }),
            "{label}: expected classify_git Refuse, got {verdict:?}"
        );
        let parsed = parse_git_invocation(&args);
        let eff_cwd = effective_cwd(ctx.cwd, &parsed.c_dirs);
        assert!(
            pending_init_pair(&ctx, &parsed, &eff_cwd).is_none(),
            "{label}: expected pending_init_pair None"
        );
        let hook = classify_command_line_with_ctx(line, &ctx);
        assert!(
            matches!(hook.verdict, GuardVerdict::Refuse { .. }),
            "{label}: expected PreToolUse Refuse, got {:?}",
            hook.verdict
        );
    }

    fn allow(&self, label: &str, cmd: &str, line: &str, pair: Option<(PathBuf, PathBuf)>) {
        let args: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        let info = load_studio_guard_info(&self.gs.env);
        let ctx = GitContext::from_info(&info, &self.policy, &self.gs.work, &self.gs.env);
        let (verdict, _, _) = classify_git(&args, &ctx);
        assert_eq!(verdict, GuardVerdict::Allow, "{label}: classify_git Allow");
        let parsed = parse_git_invocation(&args);
        let eff_cwd = effective_cwd(ctx.cwd, &parsed.c_dirs);
        assert_eq!(
            pending_init_pair(&ctx, &parsed, &eff_cwd),
            pair,
            "{label}: unexpected pending_init_pair"
        );
        let hook = classify_command_line_with_ctx(line, &ctx);
        assert_eq!(hook.verdict, GuardVerdict::Allow, "{label}: PreToolUse");
    }
}

fn assert_agy_deny(gs: &GitStudio, sig: &Path, cmd: &str) {
    let hargs = vec![
        "--runner".into(),
        "agy".into(),
        "--file".into(),
        sig.to_string_lossy().into_owned(),
    ];
    let payload = serde_json::json!({
        "conversationId": "c-init-target", "hookEventName": "PreToolUse",
        "toolCall": { "name": "run_command", "args": { "CommandLine": cmd } }
    })
    .to_string();
    let mut out = Vec::new();
    let (code, done) = run_io_with_delay(
        &hargs,
        &gs.env,
        &gs.work,
        Duration::from_millis(1500),
        None,
        &mut Cursor::new(payload.as_bytes()),
        &mut out,
    );
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    let res: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(res["decision"], "deny", "cmd={cmd} res={res}");
}

#[test]
fn init_target_dir_throwaway_and_relative_flag_hardening() {
    let h = InitHarness::new();
    let sr = h.gs.role_dir.join("scratch");
    let (empty, w, gd) = (sr.join("empty"), sr.join("w"), sr.join("gd"));
    let (deep, sub) = (sr.join("a/b/c"), sr.join("sub"));
    let (ok_sub, ok_target) = (sr.join("a/sub"), sr.join("target-ok"));
    let outside_dir = h.gs.scratch.files.join("outside-target");
    let outside_shim = h.gs.scratch.files.join("outside-shim-target");
    let (work_deep, work_sub) = (h.gs.work.join("a/b/c"), h.gs.work.join("sub"));
    let shim_gd = sr.join("shim-gd");
    for d in [
        &empty,
        &w,
        &gd,
        &deep,
        &sub,
        &ok_sub,
        &ok_target,
        &outside_dir,
        &outside_shim,
        &work_deep,
        &work_sub,
        &shim_gd,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let (esc_link, repo_link, dangling_link) = (
        sr.join("esc-link"),
        sr.join("repo-link"),
        sr.join("dangling-link"),
    );
    symlink(&outside_dir, &esc_link).unwrap();
    symlink(&h.gs.repo, &repo_link).unwrap();
    symlink(
        h.gs.scratch.files.join("dangling-nonexistent"),
        &dangling_link,
    )
    .unwrap();

    let gf_outside = sr.join("gf-outside");
    fs::create_dir_all(&gf_outside).unwrap();
    let repo_git = h.gs.repo.join(".git");
    fs::write(
        gf_outside.join(".git"),
        format!("gitdir: {}\n", repo_git.display()),
    )
    .unwrap();

    let bare_cd = sr.join("bare-commondir");
    fs::create_dir_all(bare_cd.join("objects")).unwrap();
    fs::create_dir_all(bare_cd.join("refs")).unwrap();
    fs::write(bare_cd.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        bare_cd.join("commondir"),
        format!("{}\n", repo_git.display()),
    )
    .unwrap();

    let (em, ws, gds, deeps, subs) = (sref(&empty), sref(&w), sref(&gd), sref(&deep), sref(&sub));
    let (out_s, wsub_s) = (sref(&outside_dir), sref(&work_sub));
    let (esc_s, repo_s, dang_s) = (sref(&esc_link), sref(&repo_link), sref(&dangling_link));
    let s = &h.gs.env;

    const EM_SH: &str = "git -C \"$ROLE_SCRATCH_DIR/empty\"";
    const DP_SH: &str = "git -C \"$ROLE_SCRATCH_DIR/a/b/c\"";
    const WGD_SH: &str = "--work-tree=\"$ROLE_SCRATCH_DIR/w\" --git-dir=\"$ROLE_SCRATCH_DIR/gd\"";
    const GD_SH: &str = "--git-dir=\"$ROLE_SCRATCH_DIR/gd\"";
    const GF_SH: &str = "\"$ROLE_SCRATCH_DIR/gf-outside\"";
    const BC_SH: &str = "\"$ROLE_SCRATCH_DIR/bare-commondir\"";
    const SUB_SH: &str = "\"$ROLE_SCRATCH_DIR/sub\"";

    // 1. Positional `git init <outside>` or symlink-escaping target with wt+gd in scratch.
    let dang_nest = format!("{dang_s}/nested");
    for (label, target, shell_target) in [
        (
            "abs-outside",
            "/home/user/outside-repo",
            "/home/user/outside-repo",
        ),
        ("scratch-files-outside", out_s, out_s),
        ("cross-root-work-sub", wsub_s, wsub_s),
        ("esc-symlink", esc_s, "\"$ROLE_SCRATCH_DIR/esc-link\""),
        ("repo-symlink", repo_s, "\"$ROLE_SCRATCH_DIR/repo-link\""),
        (
            "dangling-symlink",
            dang_s,
            "\"$ROLE_SCRATCH_DIR/dangling-link\"",
        ),
        (
            "dangling-nested",
            dang_nest.as_str(),
            "\"$ROLE_SCRATCH_DIR/dangling-link/nested\"",
        ),
    ] {
        let cmd = format!("-C {em} --work-tree {ws} --git-dir {gds} init -- {target}");
        let line = format!("{EM_SH} {WGD_SH} init -- {shell_target}");
        h.refuse(label, s, &cmd, &line);
    }

    // Same outside-target bypass verified under TMPDIR throwaway root.
    let tmp_root = TestDir::new("backlot-init-tmp");
    let (t_em, t_w, t_gd) = (
        tmp_root.join("empty"),
        tmp_root.join("w"),
        tmp_root.join("gd"),
    );
    for d in [&t_em, &t_w, &t_gd] {
        fs::create_dir_all(d).unwrap();
    }
    let mut tmp_env = env_with(s, "TMPDIR", &tmp_root.to_string_lossy());
    tmp_env.vars.remove("ROLE_SCRATCH_DIR");
    let (tem_s, tw_s, tgd_s) = (sref(&t_em), sref(&t_w), sref(&t_gd));
    h.refuse(
        "tmpdir-outside-target",
        &tmp_env,
        &format!("-C {tem_s} --work-tree {tw_s} --git-dir {tgd_s} init {out_s}"),
        &format!("git -C '{tem_s}' --work-tree='{tw_s}' --git-dir='{tgd_s}' init '{out_s}'"),
    );

    // Runtime shim (`run_in`) + `agy` PreToolUse hook refuse outside target and leave fs untouched.
    let (sgds, oshim_s) = (sref(&shim_gd), sref(&outside_shim));
    let shim_argv: Vec<String> =
        format!("git -- -C {em} --work-tree {ws} --git-dir {sgds} init {oshim_s}")
            .split_whitespace()
            .map(str::to_string)
            .collect();
    let (shim_code, shim_msg) = run_in(&shim_argv, s, &h.gs.work, false);
    assert_eq!(shim_code, ExitCode::from(126), "msg={shim_msg:?}");
    assert!(shim_msg.is_some());
    assert!(!outside_shim.join(".git").exists() && !shim_gd.join("HEAD").exists());

    let sig = h.gs.scratch.files.join("agy-init-signals.jsonl");
    assert_agy_deny(
        &h.gs,
        &sig,
        &format!("{EM_SH} {WGD_SH} init /home/user/outside-repo"),
    );
    assert_agy_deny(&h.gs, &sig, &format!("{EM_SH} --git-dir=.git init {GF_SH}"));

    // 2. Escaping gitfile / bare `commondir` under positional `init <dir>`.
    let (gfs, bcs) = (sref(&gf_outside), sref(&bare_cd));
    let env_dotgit = env_with(s, "GIT_DIR", ".git");
    for (label, env, cmd, line) in [
        (
            "rel-git-dir-gitfile",
            s,
            format!("-C {em} --git-dir=.git init {gfs}"),
            format!("{EM_SH} --git-dir=.git init {GF_SH}"),
        ),
        (
            "env-rel-git-dir-gitfile",
            &env_dotgit,
            format!("-C {em} init {gfs}"),
            format!("GIT_DIR=.git {EM_SH} init {GF_SH}"),
        ),
        (
            "explicit-wt-gd-over-escaping-gitfile",
            s,
            format!("-C {em} --work-tree {ws} --git-dir {gds} init {gfs}"),
            format!("{EM_SH} {WGD_SH} init {GF_SH}"),
        ),
        (
            "rel-dot-bare-commondir",
            s,
            format!("-C {em} --git-dir=. init --bare {bcs}"),
            format!("{EM_SH} --git-dir=. init --bare {BC_SH}"),
        ),
        (
            "explicit-gd-over-bare-commondir",
            s,
            format!("-C {em} --git-dir {gds} init --bare {bcs}"),
            format!("{EM_SH} {GD_SH} init --bare {BC_SH}"),
        ),
    ] {
        h.refuse(label, env, &cmd, &line);
    }

    // 3. Relative flags/env safe vs `eff_cwd` (`a/b/c`) that escape once resolved against `init <sub>`.
    let env_rel_gd = env_with(s, "GIT_DIR", "../../outside");
    let env_rel_common = env_with(s, "GIT_COMMON_DIR", "../../outside");
    let env_rel_wt = env_with(s, "GIT_WORK_TREE", "../../outside");
    for (label, env, cmd, line) in [
        (
            "rel-git-dir-escapes-from-tdir",
            s,
            format!("-C {deeps} --git-dir=../../outside init {subs}"),
            format!("{DP_SH} --git-dir=../../outside init {SUB_SH}"),
        ),
        (
            "rel-work-tree-escapes-from-tdir",
            s,
            format!("-C {deeps} --work-tree=../../outside --git-dir {gds} init {subs}"),
            format!("{DP_SH} --work-tree=../../outside {GD_SH} init {SUB_SH}"),
        ),
        (
            "rel-separate-git-dir-escapes-from-tdir",
            s,
            format!("-C {deeps} init --separate-git-dir=../../outside {subs}"),
            format!("{DP_SH} init --separate-git-dir=../../outside {SUB_SH}"),
        ),
        (
            "env-git-dir-escapes-from-tdir",
            &env_rel_gd,
            format!("-C {deeps} init {subs}"),
            format!("GIT_DIR=../../outside {DP_SH} init {SUB_SH}"),
        ),
        (
            "env-git-common-dir-escapes-from-tdir",
            &env_rel_common,
            format!("-C {deeps} --git-dir {gds} init {subs}"),
            format!("GIT_COMMON_DIR=../../outside {DP_SH} {GD_SH} init {SUB_SH}"),
        ),
        (
            "env-git-work-tree-escapes-from-tdir",
            &env_rel_wt,
            format!("-C {deeps} --git-dir {gds} init {subs}"),
            format!("GIT_WORK_TREE=../../outside {DP_SH} {GD_SH} init {SUB_SH}"),
        ),
    ] {
        h.refuse(label, env, &cmd, &line);
    }

    // Same relative-flag escape from positional `init` inside `work_area`.
    let w_deep = sref(&work_deep);
    let w_gd = work_sub.join(".git");
    let w_gd_s = sref(&w_gd);
    h.refuse(
        "work-area-rel-git-dir-escapes-from-tdir",
        s,
        &format!("-C {w_deep} --git-dir=../../outside init {wsub_s}"),
        &format!("git -C '{w_deep}' --git-dir=../../outside init '{wsub_s}'"),
    );
    h.refuse(
        "work-area-rel-work-tree-escapes-from-tdir",
        s,
        &format!("-C {w_deep} --work-tree=../../outside --git-dir {w_gd_s} init {wsub_s}"),
        &format!(
            "git -C '{w_deep}' --work-tree=../../outside --git-dir='{w_gd_s}' init '{wsub_s}'"
        ),
    );

    // 4. Positive controls: clean scratch target & safe relative flags from both `eff_cwd` and `tdir`.
    h.allow(
        "ok-scratch-target",
        &format!(
            "-C {em} --work-tree {ws} --git-dir {gds} init {}",
            ok_target.display()
        ),
        &format!("{EM_SH} {WGD_SH} init \"$ROLE_SCRATCH_DIR/target-ok\""),
        Some((
            normalize_resolve(&h.gs.work, &w),
            normalize_resolve(&h.gs.work, &gd),
        )),
    );
    h.allow(
        "ok-relative-flags-both-inside-scratch",
        &format!(
            "-C {deeps} --work-tree=../wt --git-dir=../gd init {}",
            ok_sub.display()
        ),
        &format!("{DP_SH} --work-tree=../wt --git-dir=../gd init \"$ROLE_SCRATCH_DIR/a/sub\""),
        Some((
            normalize_resolve(&deep, Path::new("../wt")),
            normalize_resolve(&deep, Path::new("../gd")),
        )),
    );
    h.allow(
        "ok-work-area-init",
        &format!("-C {w_deep} init {wsub_s}"),
        &format!("git -C '{w_deep}' init '{wsub_s}'"),
        None,
    );

    // H-07: dangling symlink inside work_area pointing outside must refuse in both
    // `git diff --no-index --output=` and `git init`.
    let work_dangling = h.gs.work.join("dangling-out");
    let outside_new = h.gs.scratch.files.join("outside-new-target");
    symlink(&outside_new, &work_dangling).unwrap();
    fs::write(h.gs.work.join("a.txt"), "a\n").unwrap();
    let wd_s = sref(&work_dangling);
    h.refuse(
        "h07-work-area-dangling-init",
        s,
        &format!("init {wd_s}"),
        &format!("git init '{wd_s}'"),
    );
    let diff_args: Vec<String> = vec![
        "diff".into(),
        "--no-index".into(),
        format!("--output={wd_s}"),
        "a.txt".into(),
        "/dev/null".into(),
    ];
    let info = load_studio_guard_info(s);
    let ctx = GitContext::from_info(&info, &h.policy, &h.gs.work, s);
    assert!(
        matches!(classify_git(&diff_args, &ctx).0, GuardVerdict::Refuse { .. }),
        "H-07 must refuse git diff --no-index --output=<dangling_link>"
    );
}
