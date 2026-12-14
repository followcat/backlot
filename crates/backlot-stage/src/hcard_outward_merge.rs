//! `gh pr merge` as a person card: the one argv shape a merge card may
//! carry, so the merge the person approves is the merge that runs — one
//! pull request, in a repository the studio recorded, at the head commit
//! named on the card (`--match-head-commit` makes `gh` refuse a moved head).

use std::path::Path;

use crate::guard_git::GitContext;
use crate::guard_git_probe::url_matches_policy;

/// The form a role writes; every refusal names it.
pub(crate) const MERGE_FORM: &str = "gh pr merge <number> -R <owner>/<repo> --match-head-commit <40-hex sha> [--squash|--merge|--rebase] [--subject <s>] [--body <b> | --body-file <file>] [--author-email <e>]";

/// The guard's refusal rule for a merge outside [`MERGE_FORM`].
pub(crate) const MERGE_OUTSIDE_FORM: &str = "gh pr merge outside the card form `gh pr merge <number> -R <owner>/<repo> --match-head-commit <sha>`";

/// A merge request that fits [`MERGE_FORM`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergeArgs {
    pub number: u64,
    /// `owner/repo`, as written after `-R`.
    pub repo: String,
    /// The full head commit the merge is pinned to.
    pub head: String,
}

/// Parse the words after `gh` (one leading `--` is skipped). Anything the
/// form does not name is refused, `--admin`, `--auto` and
/// `--delete-branch` with their own reason.
pub(crate) fn merge_args(gh_args: &[String]) -> Result<MergeArgs, String> {
    let mut words = gh_args;
    if words.first().map(String::as_str) == Some("--") {
        words = &words[1..];
    }
    if words.len() < 3 || words[0] != "pr" || words[1] != "merge" {
        return Err(format!("write the merge as `{MERGE_FORM}`"));
    }
    let sel = words[2].as_str();
    let number = sel
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && sel.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| format!("name the pull request by its number: `{MERGE_FORM}`"))?;
    let (mut repo, mut head, mut methods) = (None, None, 0);
    let mut i = 3;
    while i < words.len() {
        let word = words[i].as_str();
        let (flag, inline) = match word.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (word, None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(v) = inline {
                return Ok(v.to_string());
            }
            i += 1;
            words
                .get(i)
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag {
            "-s" | "--squash" | "-m" | "--merge" | "-r" | "--rebase" if inline.is_none() => {
                methods += 1;
            }
            "-R" | "--repo" => repo = Some(value()?),
            "--match-head-commit" => head = Some(value()?),
            "-t" | "--subject" | "-b" | "--body" | "-A" | "--author-email" => {
                value()?;
            }
            "-F" | "--body-file" => {
                if value()? == "-" {
                    return Err(
                        "`--body-file -` reads stdin, which a card does not have; name a file"
                            .into(),
                    );
                }
            }
            "--admin" => {
                return Err("`--admin` bypasses the base branch's protection; a merge card never carries it".into());
            }
            "--auto" => {
                return Err("`--auto` merges later, at a head nobody approved; propose the merge once the checks pass".into());
            }
            "-d" | "--delete-branch" => {
                return Err(
                    "`--delete-branch` deletes a branch; a merge card never carries it".into(),
                );
            }
            _ => {
                return Err(format!(
                    "`{word}` is not part of a merge card: `{MERGE_FORM}`"
                ));
            }
        }
        i += 1;
    }
    if methods > 1 {
        return Err("name one merge method: --squash, --merge or --rebase".into());
    }
    let repo = repo.ok_or_else(|| format!("name the repository with -R: `{MERGE_FORM}`"))?;
    if !is_owner_repo(&repo) {
        return Err(format!("`-R {repo}` must be <owner>/<repo> on github.com"));
    }
    let head = head.ok_or_else(|| {
        format!("pin the head commit with --match-head-commit (`gh pr view {number} -R {repo} --json headRefOid`): `{MERGE_FORM}`")
    })?;
    if head.len() != 40
        || !head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!(
            "--match-head-commit needs the full 40-character lowercase sha, not `{head}`"
        ));
    }
    Ok(MergeArgs { number, repo, head })
}

fn is_owner_repo(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    matches!(s.split_once('/'), Some((o, r)) if ok(o) && ok(r))
}

/// `owner/repo` of a github.com remote URL (https, scp-like or ssh form,
/// `.git` optional), lowercased; `None` for any other host or shape.
pub(crate) fn github_slug(url: &str) -> Option<String> {
    let (host, path) = backlot_model::push_policy::remote_repo_key(url)?;
    if host != "github.com" {
        return None;
    }
    is_owner_repo(&path).then(|| path.to_ascii_lowercase())
}

/// The recorded remote URL of the caller's repository that `repo` names.
pub(crate) fn recorded_merge_remote(
    repo: &str,
    cwd: &Path,
    ctx: &GitContext<'_>,
) -> Result<String, String> {
    let want = repo.to_ascii_lowercase();
    ctx.policy
        .remotes
        .iter()
        .map(|r| r.url.as_str())
        .find(|url| {
            github_slug(url).as_deref() == Some(want.as_str()) && url_matches_policy(url, cwd, ctx)
        })
        .map(String::from)
        .ok_or_else(|| format!("`-R {repo}` is not a recorded remote of this studio's repository"))
}

#[cfg(test)]
#[path = "hcard_outward_merge_tests.rs"]
mod tests;

#[cfg(test)]
mod review_tests {
    use super::github_slug;

    #[test]
    fn c13_github_slug_rejects_authority_confusion_and_ipv6() {
        for bad in [
            "https://attacker.invalid?@github.com/acme/repo.git",
            "https://attacker.invalid#@github.com/acme/repo.git",
            "https://attacker.invalid\\@github.com/acme/repo.git",
            "https://[::1]:8080/acme/repo.git",
            "git@attacker.invalid?@github.com:acme/repo.git",
            "https://github.com/acme/repo?foo=bar",
        ] {
            assert_eq!(github_slug(bad), None, "must reject {bad}");
        }
        assert_eq!(
            github_slug("https://github.com/Acme/Repo.git").as_deref(),
            Some("acme/repo")
        );
    }
}
