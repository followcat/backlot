//! `gh` argv reading for outward cards: the `pr <action>` words and every
//! spelling of `-R`/`--repo` that Go's pflag accepts, read fail closed.

use std::path::Path;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::{remote_repo_key, repo_key};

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
    "--recover",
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

/// An attached short value, without pflag's optional `=` separator.
fn attached(value: &str) -> String {
    value.strip_prefix('=').unwrap_or(value).to_string()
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
            let rest: String = letters[i + 1..].iter().collect();
            return if rest.is_empty() {
                GhToken::RepoNeedsNext
            } else {
                GhToken::RepoAttached(attached(&rest))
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

/// Index after any leading `--` separator tokens: the guard's `gh` reading
/// treats them as separators (`gh -- -- pr create` still names the
/// sub-command), while a later `--` inside the scan ends flag parsing.
fn gh_scan_start(argv: &[String]) -> usize {
    let mut i = 1;
    while argv.get(i).map(String::as_str) == Some("--") {
        i += 1;
    }
    i
}

/// Indexes of `gh`'s positional words, skipping flags and their values. A
/// leading `--` is a separator; any later `--` ends flag parsing.
fn gh_positionals(argv: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut flags = true;
    let mut i = gh_scan_start(argv);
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
    let mut i = gh_scan_start(argv);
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
    let approved = remote_repo_key(approved_url).ok_or_else(|| {
        format!(
            "`-R {raw}` cannot be verified against {}, which is not a network repository",
            backlot_model::redact::redact_command(approved_url)
        )
    })?;
    if approved != key {
        return Err(format!(
            "`-R {raw}` does not name the repository the head branch is pushed to ({})",
            backlot_model::redact::redact_command(approved_url)
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "hcard_outward_gh_tests.rs"]
mod tests;
