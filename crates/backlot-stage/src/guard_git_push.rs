//! Push classification, URL/refspec resolution, and `pre-push` hook
//! verification (split out of `guard_git.rs` for file size).

use std::path::Path;

use crate::guard_git::{GitContext, with_alias};
use crate::guard_git_env::{run_real_git, verify_hook_integrity};
use crate::guard_git_parse::GitParsed;
use crate::guard_git_probe::{
    check_effective_submodule_recurse, configured_remote_push, current_branch, git_config_get,
    is_local_tag, remote_default_branch, remote_is_mirror, resolve_default_remote,
    resolve_remote_push_urls, url_matches_policy,
};
use crate::guard_git_push_opts::parse_push_args;
use crate::guard_rules::{GuardVerdict, cap_command};

/// Classify a resolved `git push` invocation against `PushPolicy` and recorded remotes.
pub(crate) fn classify_push(
    parsed: &GitParsed,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    raw_cmd: &str,
    via_alias: Option<&str>,
) -> GuardVerdict {
    let refuse = |rule: String| GuardVerdict::Refuse {
        command: raw_cmd.to_string(),
        rule: with_alias(rule, via_alias),
    };
    let card = |rule: String| GuardVerdict::Card {
        command: raw_cmd.to_string(),
        rule: with_alias(rule, via_alias),
    };

    if !parsed.git_dir_flags.is_empty() {
        return refuse("git dir override on push (--git-dir)".into());
    }
    if !parsed.work_tree_flags.is_empty() {
        return refuse("git work-tree override on push (--work-tree)".into());
    }
    if parsed.bare_c_dirs.is_some() {
        return refuse("git bare override on push (--bare)".into());
    }
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"] {
        if ctx.env.get(var).is_some_and(|v| !v.trim().is_empty()) {
            return refuse(format!("git repo override on push ({var})"));
        }
    }
    if let Err(rule) = verify_hook_integrity(eff_cwd, ctx.env, ctx.role_dir) {
        return refuse(rule);
    }
    if !parsed.c_configs.is_empty() {
        return refuse("git config override on push (-c)".into());
    }
    if !parsed.config_envs.is_empty() {
        return refuse("git config override on push (--config-env)".into());
    }
    if parsed.exec_path_override {
        return refuse("git exec-path override on push".into());
    }

    let push_args = match parse_push_args(&parsed.sub_args) {
        Ok(p) => p,
        Err(rule) => return refuse(rule),
    };
    if let Err(rule) =
        check_effective_submodule_recurse(eff_cwd, ctx, push_args.explicit_recurse_no_or_check)
    {
        return refuse(rule);
    }

    let pos = &push_args.positional;
    let refspecs: &[String] = if pos.len() > 1 { &pos[1..] } else { &[] };
    for rs in refspecs {
        if rs.starts_with('+') {
            return refuse("force push".into());
        }
        if rs.starts_with(':') {
            return refuse("remote delete".into());
        }
    }

    let cur_branch = current_branch(eff_cwd, ctx);
    let remote = pos
        .first()
        .cloned()
        .or(push_args.repo_flag)
        .unwrap_or_else(|| resolve_default_remote(eff_cwd, cur_branch.as_deref(), ctx));

    if remote_is_mirror(&remote, eff_cwd, ctx) {
        return refuse(format!("mirror push (remote.{remote}.mirror)"));
    }

    let Some(urls) = resolve_remote_push_urls(&remote, eff_cwd, ctx) else {
        return card(format!("unrecorded remote URL '{remote}'"));
    };
    if urls.is_empty() {
        return card(format!("unrecorded remote URL '{remote}'"));
    }
    for url in &urls {
        if !url_matches_policy(url, eff_cwd, ctx) {
            return card(format!("unrecorded remote URL '{url}'"));
        }
    }

    if (push_args.tags_flag || push_args.follow_tags_flag) && ctx.policy.protect_tags {
        return card("tag push".into());
    }
    if push_args.all_flag || push_args.branches_flag {
        return card("pushes all local branches".into());
    }

    let specs_owned: Vec<String>;
    let effective_specs: &[String] = if !refspecs.is_empty() {
        refspecs
    } else if let Some(configured) = configured_remote_push(&remote, eff_cwd, ctx) {
        specs_owned = configured;
        for rs in &specs_owned {
            if rs.starts_with('+') {
                return refuse("force push".into());
            }
            if rs.starts_with(':') {
                return refuse("remote delete".into());
            }
        }
        &specs_owned
    } else {
        if git_config_get("push.default", eff_cwd, ctx).as_deref() == Some("matching") {
            return card("push.default=matching".into());
        }
        let Some(ref cur) = cur_branch else {
            return card("detached HEAD push".into());
        };
        let dst = git_config_get(&format!("branch.{cur}.merge"), eff_cwd, ctx)
            .unwrap_or_else(|| format!("refs/heads/{cur}"));
        return check_target_ref(&dst, false, &remote, eff_cwd, ctx, &card);
    };

    for rs in effective_specs {
        let v = classify_refspec(rs, &cur_branch, &remote, eff_cwd, ctx, &card);
        if !matches!(v, GuardVerdict::Allow) {
            return v;
        }
    }
    GuardVerdict::Allow
}

fn classify_refspec(
    rs: &str,
    cur_branch: &Option<String>,
    remote: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    card: &dyn Fn(String) -> GuardVerdict,
) -> GuardVerdict {
    if rs.contains('*') {
        return card(format!("glob refspec '{rs}'"));
    }
    if let Some((src, dst)) = rs.split_once(':') {
        if dst.is_empty() || dst.contains(':') {
            return card(format!("ambiguous ref '{rs}'"));
        }
        let is_tag = is_local_tag(src, eff_cwd, ctx)
            || src.starts_with("tags/")
            || dst.starts_with("refs/tags/")
            || dst.starts_with("tags/");
        if is_tag && !dst.starts_with("refs/heads/") && !dst.starts_with("heads/") {
            return if ctx.policy.protect_tags {
                card("tag push".into())
            } else {
                GuardVerdict::Allow
            };
        }
        return check_target_ref(dst, false, remote, eff_cwd, ctx, card);
    }
    if rs == "HEAD" || rs == "@" {
        let Some(cur) = cur_branch else {
            return card("detached HEAD push".into());
        };
        let dst = if git_config_get("push.default", eff_cwd, ctx).as_deref() == Some("upstream") {
            git_config_get(&format!("branch.{cur}.merge"), eff_cwd, ctx)
                .unwrap_or_else(|| format!("refs/heads/{cur}"))
        } else {
            format!("refs/heads/{cur}")
        };
        return check_target_ref(&dst, false, remote, eff_cwd, ctx, card);
    }
    let is_tag = is_local_tag(rs, eff_cwd, ctx) || rs.starts_with("tags/");
    check_target_ref(rs, is_tag, remote, eff_cwd, ctx, card)
}

fn check_target_ref(
    dst: &str,
    is_tag: bool,
    remote: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    card: &dyn Fn(String) -> GuardVerdict,
) -> GuardVerdict {
    if dst.contains('*') {
        return card(format!("glob refspec '{dst}'"));
    }
    if dst.is_empty()
        || dst.starts_with('/')
        || dst.contains("..")
        || dst.contains("@{")
        || dst.contains('^')
        || dst.contains('~')
    {
        return card(format!("ambiguous ref '{dst}'"));
    }
    if is_tag || dst.starts_with("refs/tags/") || dst.starts_with("tags/") {
        return if ctx.policy.protect_tags {
            card("tag push".into())
        } else {
            GuardVerdict::Allow
        };
    }
    if let Some(branch) = dst
        .strip_prefix("refs/heads/")
        .or_else(|| dst.strip_prefix("heads/"))
    {
        if branch.is_empty() {
            return card(format!("ambiguous ref '{dst}'"));
        }
        return check_branch_protection(branch, remote, eff_cwd, ctx, card);
    }
    if dst.starts_with("refs/") || dst.starts_with("remotes/") {
        return card(format!("non-branch ref '{dst}'"));
    }
    if dst == "HEAD" || dst == "@" {
        return card(format!("ambiguous ref '{dst}'"));
    }
    check_branch_protection(dst, remote, eff_cwd, ctx, card)
}

fn check_branch_protection(
    branch: &str,
    remote: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    card: &dyn Fn(String) -> GuardVerdict,
) -> GuardVerdict {
    if let Some(pat) = ctx.policy.matched_protected_branch(branch) {
        return card(format!("protected branch '{pat}'"));
    }
    if ctx.policy.protect_default_branch {
        // An unknown remote default branch cannot clear the branch, so it fails
        // closed: a newly added remote without `refs/remotes/<remote>/HEAD`, or
        // one whose `remote set-head -d` deleted it, would otherwise let a push
        // to the remote's real default branch through.
        match remote_default_branch(remote, eff_cwd, ctx).as_deref() {
            Some(default) if default == branch => {
                return card(format!("remote default branch '{branch}'"));
            }
            Some(_) => {}
            None => {
                return card(format!("remote default branch unknown ('{remote}')"));
            }
        }
    }
    GuardVerdict::Allow
}

/// Classify a `pre-push` hook invocation (`backlot guard git-push -- <remote> <url>`).
pub(crate) fn classify_pre_push(
    args: &[String],
    stdin: &str,
    ctx: &GitContext<'_>,
) -> GuardVerdict {
    let remote_name = args.first().map(|s| s.trim()).unwrap_or("");
    let remote_url = args
        .get(1)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(remote_name);
    let raw_cmd = if remote_name.is_empty() {
        "git push".to_string()
    } else {
        cap_command(&format!("git push {remote_name}"))
    };
    let refuse = |rule: String| GuardVerdict::Refuse {
        command: raw_cmd.clone(),
        rule,
    };
    let card = |rule: String| GuardVerdict::Card {
        command: raw_cmd.clone(),
        rule,
    };

    if let Some(err) = ctx.snapshot_error {
        return refuse(err.to_string());
    }
    if ctx.readonly {
        return refuse("readonly role cannot run git writes".into());
    }
    if remote_url.is_empty() || !url_matches_policy(remote_url, ctx.cwd, ctx) {
        return card(format!("unrecorded remote URL '{remote_url}'"));
    }

    let is_zero_oid = |oid: &str| oid.len() >= 40 && oid.bytes().all(|b| b == b'0');
    let mut first_card: Option<GuardVerdict> = None;

    for line in stdin.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let (_local_ref, local_oid, remote_ref, remote_oid) =
            (parts[0], parts[1], parts[2], parts[3]);
        if is_zero_oid(local_oid) {
            return refuse("remote delete".into());
        }
        if !is_zero_oid(remote_oid) {
            let ok = run_real_git(
                &["merge-base", "--is-ancestor", remote_oid, local_oid],
                ctx.cwd,
                ctx.env,
                ctx.role_dir,
            )
            .is_some_and(|(code, _, _)| code == 0);
            if !ok {
                return refuse("non-fast-forward push".into());
            }
        }
        let ref_verdict = check_target_ref(
            remote_ref,
            remote_ref.starts_with("refs/tags/"),
            remote_name,
            ctx.cwd,
            ctx,
            &card,
        );
        if !matches!(ref_verdict, GuardVerdict::Allow) && first_card.is_none() {
            first_card = Some(ref_verdict);
        }
    }

    first_card.unwrap_or(GuardVerdict::Allow)
}
