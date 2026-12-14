//! Push URL rewrites for explicit operands: git's `url.<base>.insteadOf` and
//! `url.<base>.pushInsteadOf` rules, read from config without any network
//! call, matching git 2.53's rewrite precedence.

use std::path::Path;

use backlot_model::push_policy::remote_repo_key;

use crate::guard_git::GitContext;
use crate::guard_git_env::run_real_git;

/// Two URLs name one repository (same text or same `(host, path)` key;
/// GitHub repository owner/name comparisons are case-insensitive).
pub(crate) fn same_repo(a: &str, b: &str) -> bool {
    a == b
        || matches!(
            (remote_repo_key(a), remote_repo_key(b)),
            (Some(left), Some(right))
                if left == right
                    || (left.0 == "github.com"
                        && right.0 == "github.com"
                        && left.1.eq_ignore_ascii_case(&right.1))
        )
}

/// One rewrite rule: `(push_only, base, prefix)`.
type UrlRewrite = (bool, String, String);

/// The `url.*` rewrite rules in effect for the checkout (system, global,
/// worktree and repository config alike), read without any network call.
fn url_rewrites(eff_cwd: &Path, ctx: &GitContext<'_>) -> Vec<UrlRewrite> {
    let Some((0, out, _)) = run_real_git(
        &["config", "--null", "--get-regexp", r"^url\."],
        eff_cwd,
        ctx.env,
        ctx.role_dir,
    ) else {
        return Vec::new();
    };
    let mut rewrites = Vec::new();
    for record in out.split('\0').filter(|r| !r.is_empty()) {
        let Some((key, value)) = record.split_once('\n') else {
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
/// `pushInsteadOf` wins over `insteadOf` even when the `insteadOf` prefix is
/// longer, and the longest matching prefix wins within each kind. A later
/// rule wins a tie (config output lists higher-precedence scopes last).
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
pub(crate) fn operand_target(operand: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> String {
    let rewrites = url_rewrites(eff_cwd, ctx);
    rewritten_push_url(operand, &rewrites)
}

/// A remote name is a plain word; anything with a URL or path shape is an
/// explicit operand.
pub(crate) fn is_remote_name(operand: &str) -> bool {
    !operand.is_empty()
        && !operand.contains('/')
        && !operand.contains(':')
        && !operand.contains('@')
        && !operand.starts_with('~')
        && !operand.starts_with('.')
        && !operand.ends_with(".git")
}

#[cfg(test)]
#[path = "hcard_outward_url_tests.rs"]
mod tests;
