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

/// `gh` long flags that take one value word (root, `pr`, and `pr create`).
const GH_LONG_VALUE_FLAGS: &[&str] = &[
    "--hostname",
    "--title",
    "--body",
    "--body-file",
    "--head",
    "--base",
    "--template",
    "--reviewer",
    "--assignee",
    "--label",
    "--milestone",
    "--project",
    "--remote",
];

/// `gh` short flags that take a value: a bundle's last letter may consume
/// the next word, and any letter before it carries its value in the rest.
const GH_SHORT_VALUE_FLAGS: &[char] = &['t', 'b', 'H', 'B', 'F', 'r', 'a', 'l', 'm', 'p', 'T'];

fn program(argv: &[String]) -> Option<&str> {
    argv.first()
        .and_then(|a| Path::new(a).file_name()?.to_str())
}

/// What one `gh` token is, for flag scanning and positional discovery.
enum GhToken {
    /// A word that is not a flag (sub-command, action, operand).
    Positional,
    /// A boolean or self-contained flag (`--squash`, `--title=x`, `-dv`).
    Plain,
    /// A flag that consumes the next word (`--title`, `-t` at a bundle's end).
    TakesNextWord,
    /// `-R<value>`, `--repo=<value>`, or a bundle with `R` mid-word.
    RepoAttached(String),
    /// A bare `-R` / `--repo` that consumes the next word.
    RepoNeedsNext,
}

fn gh_token(token: &str) -> GhToken {
    if let Some(rest) = token.strip_prefix("--") {
        if let Some((name, value)) = rest.split_once('=') {
            return if name == "repo" {
                GhToken::RepoAttached(value.to_string())
            } else {
                GhToken::Plain
            };
        }
        let name = format!("--{rest}");
        if name == "--repo" {
            return GhToken::RepoNeedsNext;
        }
        return if GH_LONG_VALUE_FLAGS.contains(&name.as_str()) {
            GhToken::TakesNextWord
        } else {
            GhToken::Plain
        };
    }
    let Some(chars) = token.strip_prefix('-').filter(|c| !c.is_empty()) else {
        return GhToken::Positional;
    };
    let letters: Vec<char> = chars.chars().collect();
    for (i, c) in letters.iter().enumerate() {
        if *c == 'R' {
            let attached: String = letters[i + 1..].iter().collect();
            return if attached.is_empty() {
                GhToken::RepoNeedsNext
            } else {
                GhToken::RepoAttached(attached)
            };
        }
        if GH_SHORT_VALUE_FLAGS.contains(c) {
            // The rest of the token is this flag's value; a bare letter at
            // the end takes the next word.
            return if i + 1 == letters.len() {
                GhToken::TakesNextWord
            } else {
                GhToken::Plain
            };
        }
    }
    GhToken::Plain
}

/// Indexes of `gh`'s positional words, skipping flags and their values. A
/// `--` ends flag parsing; every later word is positional.
fn gh_positionals(argv: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut flags = true;
    let mut i = 1;
    while i < argv.len() {
        let token = argv[i].as_str();
        if flags && token == "--" {
            flags = false;
            i += 1;
            continue;
        }
        if !flags {
            out.push(i);
            i += 1;
            continue;
        }
        match gh_token(token) {
            GhToken::Positional => {
                out.push(i);
                i += 1;
            }
            GhToken::TakesNextWord | GhToken::RepoNeedsNext => i += 2,
            GhToken::Plain | GhToken::RepoAttached(_) => i += 1,
        }
    }
    out
}

/// The `pr <action>` words of a `gh` argv and the index just after them,
/// skipping root flags so the root and sub-command `-R` forms read alike.
pub(crate) fn gh_pr_action(argv: &[String]) -> Option<(&str, usize)> {
    if program(argv) != Some("gh") {
        return None;
    }
    let positionals = gh_positionals(argv);
    let first = *positionals.first()?;
    if argv[first].as_str() != "pr" {
        return None;
    }
    let action = *positionals.get(1)?;
    Some((argv[action].as_str(), action + 1))
}

/// The `-R`/`--repo` operand of a `gh` argv, at either level. Fails closed on
/// a dangling, empty or repeated repo flag: an operand the guard cannot read
/// must never be silently treated as "no repo flag".
pub(crate) fn gh_repo_flag(argv: &[String]) -> Result<Option<String>, String> {
    if program(argv) != Some("gh") {
        return Ok(None);
    }
    let mut found: Option<String> = None;
    let mut flags = true;
    let mut i = 1;
    while i < argv.len() {
        let token = argv[i].as_str();
        if flags && token == "--" {
            flags = false;
            i += 1;
            continue;
        }
        if !flags {
            i += 1;
            continue;
        }
        let (value, consumed) = match gh_token(token) {
            GhToken::Positional | GhToken::Plain => (None, 1),
            GhToken::TakesNextWord => (None, 2),
            GhToken::RepoAttached(value) => (Some(value), 1),
            GhToken::RepoNeedsNext => {
                let Some(value) = argv.get(i + 1).cloned() else {
                    return Err(format!("`{token}` needs a repository value"));
                };
                (Some(value), 2)
            }
        };
        if let Some(value) = value {
            let value = value.trim().to_string();
            if value.is_empty() {
                return Err("`-R`/`--repo` needs a non-empty repository value".into());
            }
            if found.is_some() {
                return Err("more than one `-R`/`--repo` flag in the command".into());
            }
            found = Some(value);
        }
        i += consumed;
    }
    Ok(found)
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

/// One `url.<base>.insteadOf`/`.pushInsteadOf` rewrite: `(push, base, prefix)`.
type UrlRewrite = (bool, String, String);

/// The `url.*` rewrite rules in effect for the checkout (repository and
/// global config alike), read without any network call.
fn url_rewrites(eff_cwd: &Path, ctx: &GitContext<'_>) -> Vec<UrlRewrite> {
    let Some((0, out, _)) = run_real_git(
        &["config", "--get-regexp", r"^url\."],
        eff_cwd,
        ctx.env,
        ctx.role_dir,
    ) else {
        return Vec::new();
    };
    let mut rewrites = Vec::new();
    for line in out.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let Some(body) = key.strip_prefix("url.") else {
            continue;
        };
        let lower = body.to_ascii_lowercase();
        for (suffix, push) in [(".pushinsteadof", true), (".insteadof", false)] {
            if lower.ends_with(suffix) {
                let base = &body[..body.len() - suffix.len()];
                let prefix = value.trim();
                if !base.is_empty() && !prefix.is_empty() {
                    rewrites.push((push, base.to_string(), prefix.to_string()));
                }
                break;
            }
        }
    }
    rewrites
}

/// Rewrite an explicit push URL the way git would: a matching
/// `pushInsteadOf` wins over `insteadOf`, and the longest matching prefix
/// wins within each kind (git 2.53 semantics).
fn rewritten_push_url(url: &str, rewrites: &[UrlRewrite]) -> String {
    for push_only in [true, false] {
        let best = rewrites
            .iter()
            .filter(|(push, _, prefix)| *push == push_only && url.starts_with(prefix.as_str()))
            .max_by_key(|(_, _, prefix)| prefix.len());
        if let Some((_, base, prefix)) = best {
            return format!("{base}{}", &url[prefix.len()..]);
        }
    }
    url.to_string()
}

/// The URL an explicit operand (`git push <url>` or `--repo <value>`) names
/// after `insteadOf`/`pushInsteadOf` rewrites, without contacting anything.
fn operand_target(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> String {
    let rewrites = url_rewrites(eff_cwd, ctx);
    rewritten_push_url(operand, &rewrites)
}

/// A remote name is a plain word; anything with a URL or path shape is an
/// explicit operand.
fn is_remote_name(operand: &str) -> bool {
    !operand.is_empty()
        && !operand.contains('/')
        && !operand.contains(':')
        && !operand.contains('@')
        && !operand.starts_with('~')
        && !operand.starts_with('.')
        && !operand.ends_with(".git")
}

/// What a push card's live target resolves to.
enum LivePush {
    Urls(Vec<String>),
    /// The argv itself cannot be read (a force/forged push): classification
    /// refuses it as `Failed`, so binding defers.
    Unreadable,
    /// A configured remote that no longer resolves: the card is stale.
    Stale(String),
}

fn live_urls(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> LivePush {
    if operand.trim().is_empty() {
        return LivePush::Unreadable;
    }
    // `git remote get-url --push` recognizes a configured remote even when it
    // has only `remote.<name>.pushurl`, and applies both URL rewrites.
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
    let operand = pushed.positional.first().cloned().or(pushed.repo_flag);
    match operand {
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
    match live_urls(&remote, eff_cwd, ctx) {
        LivePush::Urls(urls) => {
            let Some(live) = urls.into_iter().next() else {
                return Err(format!(
                    "remote '{remote}' has no push URL; the card is stale"
                ));
            };
            if same_repo(&live, approved_url) {
                Ok(())
            } else {
                Err(drift(approved_url, &live))
            }
        }
        LivePush::Stale(reason) => Err(reason),
        LivePush::Unreadable => Err(format!(
            "remote '{remote}' can no longer be resolved; the card is stale"
        )),
    }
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
