//! Binding an outward card to the repository it names (C2B-03): a push or
//! PR whose live target is no longer the remote the person approved goes
//! stale instead of running. Proposal and execution share the `gh -R`
//! checks (`hcard_outward_gh`) and the URL rewrites (`hcard_outward_url`).

use std::path::Path;

use backlot_model::push_policy::remote_repo_key;

use crate::guard_git::GitContext;
use crate::guard_git_env::run_real_git;
use crate::guard_git_parse::parse_git_invocation;
use crate::guard_git_probe::{current_branch, resolve_default_remote, resolve_remote_push_urls};
use crate::guard_git_push_opts::parse_push_args;
use crate::hcard_outward_gh::{gh_pr_action, gh_repo_flag, gh_repo_key};
use crate::hcard_outward_git::{flag_opt, is_gh_pr_create, is_gh_pr_merge};
use crate::hcard_outward_merge::{merge_args, recorded_merge_remote};
use crate::hcard_outward_url::{is_remote_name, operand_target, same_repo};

fn program(argv: &[String]) -> Option<&str> {
    argv.first()
        .and_then(|a| Path::new(a).file_name()?.to_str())
}

/// What a push card's live target resolves to.
enum LivePush {
    Urls(Vec<String>),
    /// The argv itself cannot be read (a force/forged push): classification
    /// refuses it as `Failed`, so binding defers.
    Unreadable,
    /// A target that no longer resolves: the card is stale.
    Stale(String),
}

fn live_urls(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> LivePush {
    if operand.trim().is_empty() {
        return LivePush::Stale("push remote operand is empty; the card is stale".into());
    }
    // `git remote get-url --push` recognizes a configured remote even when it
    // has only `remote.<name>.pushurl`, applies both URL rewrites, and fails
    // cleanly for explicit URLs.
    if let Some(urls) = resolve_remote_push_urls(operand, eff_cwd, ctx) {
        return LivePush::Urls(urls);
    }
    if is_remote_name(operand) {
        return LivePush::Stale(format!(
            "remote '{operand}' no longer resolves to a push URL; the card is stale"
        ));
    }
    LivePush::Urls(vec![operand_target(operand, eff_cwd, ctx)])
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
    match live_urls(&operand, eff_cwd, ctx) {
        LivePush::Urls(urls) => urls.into_iter().next(),
        LivePush::Unreadable | LivePush::Stale(_) => None,
    }
}

fn push_live_urls(argv: &[String], eff_cwd: &Path, ctx: &GitContext<'_>) -> LivePush {
    let parsed = parse_git_invocation(&argv[1..]);
    let Ok(pushed) = parse_push_args(&parsed.sub_args) else {
        return LivePush::Unreadable;
    };
    match pushed.positional.first().cloned().or(pushed.repo_flag) {
        Some(operand) if operand.trim().is_empty() => {
            LivePush::Stale("the push target is empty; the card is stale".into())
        }
        Some(operand) => live_urls(&operand, eff_cwd, ctx),
        None => {
            let cur = current_branch(eff_cwd, ctx);
            let remote = resolve_default_remote(eff_cwd, cur.as_deref(), ctx);
            live_urls(&remote, eff_cwd, ctx)
        }
    }
}

fn redacted(url: &str) -> String {
    backlot_model::redact::redact_command(url)
}

/// Every live fetch URL of a remote (`remote.<name>.url`); `None` when the
/// remote is not configured or the query fails.
fn resolve_remote_fetch_urls(
    remote: &str,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<Vec<String>> {
    let (0, out, _) = run_real_git(
        &["remote", "get-url", "--all", remote],
        eff_cwd,
        ctx.env,
        ctx.role_dir,
    )?
    else {
        return None;
    };
    Some(
        out.lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
    )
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
    let flag = gh_repo_flag(argv).map_err(|e| format!("{e}; the card is stale"))?;
    if let Some(flag) = flag {
        let key = gh_repo_key(&flag)?;
        if !ctx.policy.records_repo(&key.0, &key.1) {
            return Err(format!(
                "`-R {flag}` is not a recorded remote of this studio's repository; the card is stale"
            ));
        }
        // A target with no host/path key (a local path or `file://` URL) can
        // never be compared with `-R owner/repo`, so it cannot be verified.
        let Some(approved) = remote_repo_key(approved_url) else {
            return Err(format!(
                "`-R {flag}` cannot be verified against {}, which is not a network repository; the card is stale",
                redacted(approved_url)
            ));
        };
        if approved != key {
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
    // Without `-R`, `gh pr create` reads the repository from the remote's
    // live URLs: every push URL and every fetch URL must still name the
    // approved repository, or the card is stale.
    let push = match live_urls(&remote, eff_cwd, ctx) {
        LivePush::Urls(urls) => urls,
        LivePush::Stale(reason) => return Err(reason),
        LivePush::Unreadable => {
            return Err(format!(
                "remote '{remote}' can no longer be resolved; the card is stale"
            ));
        }
    };
    if push.is_empty() {
        return Err(format!(
            "remote '{remote}' has no push URL; the card is stale"
        ));
    }
    let Some(fetch) = resolve_remote_fetch_urls(&remote, eff_cwd, ctx).filter(|u| !u.is_empty())
    else {
        return Err(format!(
            "remote '{remote}' has no fetch URL; the card is stale"
        ));
    };
    if let Some(other) = push
        .iter()
        .chain(fetch.iter())
        .find(|url| !same_repo(url, approved_url))
    {
        return Err(drift(approved_url, other));
    }
    Ok(())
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
        return match push_live_urls(argv, eff_cwd, ctx) {
            LivePush::Unreadable => Ok(()),
            LivePush::Stale(reason) => Err(reason),
            LivePush::Urls(urls) => {
                if urls.is_empty() {
                    return Err("the push remote has no push URL; the card is stale".into());
                }
                if let Some(other) = urls.iter().find(|u| !same_repo(u, approved_url)) {
                    return Err(drift(approved_url, other));
                }
                Ok(())
            }
        };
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
