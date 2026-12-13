//! Binding an outward card to the repository it names (C2B-03): a push or
//! PR whose live target is no longer the remote the person approved goes
//! stale instead of running. Proposal and execution share the `-R` checks,
//! so both `gh pr create -R`/`--repo` and root `gh -R`/`--repo` read alike.

use std::path::Path;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::{remote_repo_key, repo_key};

use crate::guard_git::GitContext;
use crate::guard_git_env::run_real_git;
use crate::guard_git_parse::parse_git_invocation;
use crate::guard_git_probe::{current_branch, resolve_default_remote, resolve_remote_push_urls};
use crate::guard_git_push_opts::parse_push_args;
use crate::hcard_outward_git::{flag_opt, is_gh_pr_create, is_gh_pr_merge};
use crate::hcard_outward_merge::{merge_args, recorded_merge_remote};

/// `gh` root flags that take a value word.
const GH_ROOT_VALUE_FLAGS: &[&str] = &["-R", "--repo", "--hostname"];

/// `gh pr create` flags whose value word must not be mistaken for `-R`.
const GH_VALUE_FLAGS: &[&str] = &[
    "-t",
    "--title",
    "-b",
    "--body",
    "-F",
    "--body-file",
    "-H",
    "--head",
    "-B",
    "--base",
    "-R",
    "--repo",
    "--template",
    "--reviewer",
    "--assignee",
    "--label",
    "--milestone",
    "--project",
];

fn program(argv: &[String]) -> Option<&str> {
    argv.first()
        .and_then(|a| Path::new(a).file_name()?.to_str())
}

/// The `pr <action>` words of a `gh` argv and the index just after them,
/// skipping root flags so the root and sub-command `-R` forms read alike.
pub(crate) fn gh_pr_action(argv: &[String]) -> Option<(&str, usize)> {
    if program(argv) != Some("gh") {
        return None;
    }
    let mut i = 1;
    if argv.get(i).map(String::as_str) == Some("--") {
        i += 1;
    }
    while i < argv.len() {
        let a = argv[i].as_str();
        if GH_ROOT_VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        break;
    }
    if argv.get(i).map(String::as_str) != Some("pr") {
        return None;
    }
    let mut j = i + 1;
    while j < argv.len() {
        let a = argv[j].as_str();
        if GH_ROOT_VALUE_FLAGS.contains(&a) {
            j += 2;
            continue;
        }
        if a.starts_with('-') {
            j += 1;
            continue;
        }
        break;
    }
    let action = argv.get(j)?.as_str();
    Some((action, j + 1))
}

/// The `-R`/`--repo` operand of a `gh` argv, at either level.
pub(crate) fn gh_repo_flag(argv: &[String]) -> Option<String> {
    if program(argv) != Some("gh") {
        return None;
    }
    let mut found = None;
    let mut i = 1;
    while i < argv.len() {
        let a = argv[i].as_str();
        if let Some(v) = a.strip_prefix("--repo=").or_else(|| a.strip_prefix("-R=")) {
            found = Some(v.to_string());
            i += 1;
            continue;
        }
        if (a == "-R" || a == "--repo")
            && let Some(v) = argv.get(i + 1)
        {
            found = Some(v.clone());
            i += 2;
            continue;
        }
        if GH_VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        i += 1;
    }
    found
}

/// The repository a `-R` operand names as `(host, path)`, lowercased.
pub(crate) fn gh_repo_key(raw: &str) -> Result<(String, String), String> {
    let parts: Vec<&str> = raw.trim().split('/').collect();
    let (host, path) = match parts.as_slice() {
        [owner, repo] => ("github.com".to_string(), format!("{owner}/{repo}")),
        [host, owner, repo] if host.contains('.') => (host.to_string(), format!("{owner}/{repo}")),
        _ => {
            return Err(format!(
                "`-R {raw}` must name <owner>/<repo> or <host>/<owner>/<repo>"
            ));
        }
    };
    let slugs_ok = parts.iter().all(|p| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    });
    if !slugs_ok {
        return Err(format!("`-R {raw}` does not name a repository"));
    }
    repo_key(&host, &path.to_ascii_lowercase())
        .ok_or_else(|| format!("`-R {raw}` does not name a repository"))
}

/// Two URLs name one repository (same text or same `(host, path)` key).
pub(crate) fn same_repo(a: &str, b: &str) -> bool {
    a == b
        || matches!(
            (remote_repo_key(a), remote_repo_key(b)),
            (Some(left), Some(right)) if left == right
        )
}

/// Check a proposed `gh pr create -R` against the repository the head
/// branch is pushed to and the studio's recorded remotes.
pub(crate) fn verify_gh_repo_flag(
    raw: &str,
    approved_url: &str,
    policy: &PushPolicy,
) -> Result<(), String> {
    let key = gh_repo_key(raw)?;
    if !policy.records_repo(&key.0, &key.1) {
        return Err(format!(
            "`-R {raw}` is not a recorded remote of this studio's repository"
        ));
    }
    if let Some(approved) = remote_repo_key(approved_url)
        && approved != key
    {
        return Err(format!(
            "`-R {raw}` does not name the repository the head branch is pushed to ({})",
            backlot_model::redact::redact_command(approved_url)
        ));
    }
    Ok(())
}

fn configured_remote(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> Option<Vec<String>> {
    let key = format!("remote.{operand}.url");
    if !run_real_git(&["config", "--get", &key], eff_cwd, ctx.env, ctx.role_dir)
        .is_some_and(|(code, out, _)| code == 0 && !out.trim().is_empty())
    {
        return None;
    }
    resolve_remote_push_urls(operand, eff_cwd, ctx)
}

/// The URL an explicit operand (`git push <url>` or `--repo <value>`) names
/// after `insteadOf` rewrites, or the operand text when git cannot expand it.
fn operand_target(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> String {
    run_real_git(
        &["ls-remote", "--get-url", operand],
        eff_cwd,
        ctx.env,
        ctx.role_dir,
    )
    .and_then(|(code, out, _)| (code == 0).then(|| out.trim().to_string()))
    .filter(|out| !out.is_empty())
    .unwrap_or_else(|| operand.to_string())
}

fn live_urls(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> Option<Vec<String>> {
    if operand.trim().is_empty() {
        return None;
    }
    if let Some(urls) = configured_remote(operand, eff_cwd, ctx) {
        return Some(urls);
    }
    Some(vec![operand_target(operand, eff_cwd, ctx)])
}

/// The URL a `git push` names: a configured remote's push URL (respecting
/// `remote.<name>.pushurl` and rewrites), the default remote, an explicit
/// URL operand, or an explicit `--repo` value.
pub(crate) fn push_target_url(
    operand: Option<&str>,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<String> {
    let operand = match operand.map(str::trim).filter(|o| !o.is_empty()) {
        Some(o) => o.to_string(),
        None => {
            let cur = current_branch(eff_cwd, ctx);
            resolve_default_remote(eff_cwd, cur.as_deref(), ctx)
        }
    };
    live_urls(&operand, eff_cwd, ctx)?.into_iter().next()
}

fn push_live_urls(argv: &[String], eff_cwd: &Path, ctx: &GitContext<'_>) -> Option<Vec<String>> {
    let parsed = parse_git_invocation(&argv[1..]);
    let pushed = parse_push_args(&parsed.sub_args).ok()?;
    let operand = pushed.positional.first().cloned().or(pushed.repo_flag);
    match operand {
        Some(op) => live_urls(&op, eff_cwd, ctx),
        None => {
            let cur = current_branch(eff_cwd, ctx);
            let remote = resolve_default_remote(eff_cwd, cur.as_deref(), ctx);
            configured_remote(&remote, eff_cwd, ctx)
        }
    }
}

fn redacted(url: &str) -> String {
    backlot_model::redact::redact_command(url)
}

fn drift(approved: &str, live: &str) -> String {
    format!(
        "remote moved: the card was approved for {}, but the command now targets {}; propose the card again",
        redacted(approved),
        redacted(live)
    )
}

fn gh_create_drift(
    argv: &[String],
    approved_url: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Result<(), String> {
    if let Some(flag) = gh_repo_flag(argv) {
        let key = gh_repo_key(&flag)?;
        if !ctx.policy.records_repo(&key.0, &key.1) {
            return Err(format!(
                "`-R {flag}` is not a recorded remote of this studio's repository; the card is stale"
            ));
        }
        if let Some(approved) = remote_repo_key(approved_url)
            && approved != key
        {
            return Err(format!(
                "`-R {flag}` is not the repository the card approved ({}); propose the card again",
                redacted(approved_url)
            ));
        }
        return Ok(());
    }
    let end = gh_pr_action(argv).map_or(argv.len(), |(_, i)| i);
    let explicit = flag_opt(&argv[end..], "-H", "--head")
        .map(|h| h.rsplit_once(':').map_or(h.clone(), |(_, b)| b.to_string()));
    let branch = explicit.or_else(|| current_branch(eff_cwd, ctx));
    let remote = resolve_default_remote(eff_cwd, branch.as_deref(), ctx);
    let Some(live) = configured_remote(&remote, eff_cwd, ctx).and_then(|u| u.into_iter().next())
    else {
        return Err(format!(
            "remote '{remote}' can no longer be resolved; the card is stale"
        ));
    };
    if same_repo(&live, approved_url) {
        return Ok(());
    }
    Err(drift(approved_url, &live))
}

/// Whether an approved card's live target still names the repository the
/// card recorded; `Err(reason)` marks the card stale and refuses execution.
pub(crate) fn execution_drift(
    argv: &[String],
    approved_url: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Result<(), String> {
    if program(argv) == Some("git")
        && parse_git_invocation(&argv[1..]).subcmd.as_deref() == Some("push")
    {
        // An argv the push parser cannot read (a forged or force card) is
        // left to classification, which refuses it as `Failed`, not stale.
        let Some(urls) = push_live_urls(argv, eff_cwd, ctx) else {
            return Ok(());
        };
        if urls.is_empty() {
            return Ok(());
        }
        if let Some(other) = urls.iter().find(|u| !same_repo(u, approved_url)) {
            return Err(drift(approved_url, other));
        }
        return Ok(());
    }
    if is_gh_pr_create(argv) {
        return gh_create_drift(argv, approved_url, eff_cwd, ctx);
    }
    if is_gh_pr_merge(argv) {
        // A merge form the pinned card shape rejects is caught as `Failed`
        // right after this check; unreadable forms defer here too.
        let Ok(merge) = merge_args(&argv[1..]) else {
            return Ok(());
        };
        let live = recorded_merge_remote(&merge.repo, eff_cwd, ctx)?;
        if same_repo(&live, approved_url) {
            return Ok(());
        }
        return Err(drift(approved_url, &live));
    }
    Ok(())
}

#[cfg(test)]
#[path = "hcard_outward_bind_tests.rs"]
mod tests;
