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

/// What one `gh` token is, for positional discovery.
enum GhToken {
    /// A word that is not a flag (sub-command, action, operand).
    Positional,
    /// A boolean or self-contained flag (`--squash`, `--title=x`, `-dv`, `-Rfoo`).
    Plain,
    /// A flag that consumes the next word (`--title`, `--repo`, `-R`, `-t` at a bundle's end).
    TakesNextWord,
}

/// An attached short value, without pflag's optional `=` separator.
fn attached(value: &str) -> String {
    value.strip_prefix('=').unwrap_or(value).to_string()
}

fn gh_token(token: &str) -> GhToken {
    if let Some(rest) = token.strip_prefix("--") {
        if rest.contains('=') {
            return GhToken::Plain;
        }
        let name = format!("--{rest}");
        return if name == "--repo" || GH_LONG_VALUE_FLAGS.contains(&name.as_str()) {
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
        if *c == 'R' || GH_SHORT_VALUE_FLAGS.contains(c) {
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
            GhToken::TakesNextWord => i += 2,
            GhToken::Plain => i += 1,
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

/// Extract one single-valued `gh` flag (`-short` / `--long`) with full Go
/// pflag parsing: handles attached short forms (`-Hval`, `-H=val`), short
/// clusters (`-dH val`, `-dHval`, `-dH=val`), long forms (`--head val`,
/// `--head=val`), value-taking sibling flags (so `--title -H` is not a flag),
/// and the `--` flag terminator. Fails closed on dangling, empty, or repeated
/// occurrences.
fn gh_value_flag(
    argv: &[String],
    target_short: char,
    target_long: &str,
    value_label: &str,
) -> Result<Option<String>, String> {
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
        let (value, consumed) = if let Some(rest) = token.strip_prefix("--") {
            if let Some((name, val)) = rest.split_once('=') {
                if name == target_long {
                    (Some(val.to_string()), 1)
                } else {
                    (None, 1)
                }
            } else if rest == target_long {
                let Some(val) = argv.get(i + 1).cloned() else {
                    return Err(format!("`{token}` needs a {value_label}"));
                };
                (Some(val), 2)
            } else if rest == "repo" || GH_LONG_VALUE_FLAGS.contains(&token) {
                (None, 2)
            } else {
                (None, 1)
            }
        } else if let Some(chars) = token.strip_prefix('-').filter(|c| !c.is_empty()) {
            let letters: Vec<char> = chars.chars().collect();
            let mut hit = (None, 1);
            for (idx, c) in letters.iter().enumerate() {
                if *c == target_short {
                    let rest: String = letters[idx + 1..].iter().collect();
                    hit = if rest.is_empty() {
                        let Some(val) = argv.get(i + 1).cloned() else {
                            return Err(format!("`{token}` needs a {value_label}"));
                        };
                        (Some(val), 2)
                    } else {
                        (Some(attached(&rest)), 1)
                    };
                    break;
                }
                if *c == 'R' || GH_SHORT_VALUE_FLAGS.contains(c) {
                    hit = if idx + 1 == letters.len() {
                        (None, 2)
                    } else {
                        (None, 1)
                    };
                    break;
                }
            }
            hit
        } else {
            (None, 1)
        };
        if let Some(value) = value {
            let value = value.trim().to_string();
            if value.is_empty() {
                return Err(format!(
                    "`-{target_short}`/`--{target_long}` needs a non-empty {value_label}"
                ));
            }
            if found.is_some() {
                return Err(format!(
                    "more than one `-{target_short}`/`--{target_long}` flag in the command"
                ));
            }
            found = Some(value);
        }
        i += consumed;
    }
    Ok(found)
}

/// The `-R`/`--repo` operand of a `gh` argv, at either level. Fails closed on
/// a dangling, empty or repeated repo flag: an operand the guard cannot read
/// must never be silently treated as "no repo flag".
pub(crate) fn gh_repo_flag(argv: &[String]) -> Result<Option<String>, String> {
    gh_value_flag(argv, 'R', "repo", "repository value")
}

/// The `-H`/`--head` operand of a `gh pr create` argv. Fails closed on
/// dangling, empty, or repeated flags, and handles pflag bundles/attachments.
pub(crate) fn gh_head_flag(argv: &[String]) -> Result<Option<String>, String> {
    gh_value_flag(argv, 'H', "head", "head branch value")
}

/// The `-B`/`--base` operand of a `gh pr create` argv. Fails closed on
/// dangling, empty, or repeated flags, and handles pflag bundles/attachments.
pub(crate) fn gh_base_flag(argv: &[String]) -> Result<Option<String>, String> {
    gh_value_flag(argv, 'B', "base", "base branch value")
}

/// Validate a `-H`/`--head` value against `approved_url`, returning the plain
/// branch name. Refuses cross-fork `owner:branch` unless `owner` matches the
/// approved repository's owner case-insensitively.
pub(crate) fn parse_gh_head(raw: &str, approved_url: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("`-H`/`--head` needs a non-empty head branch value".into());
    }
    let Some((owner, branch)) = raw.split_once(':') else {
        return Ok(raw.to_string());
    };
    let owner = owner.trim();
    let branch = branch.trim();
    if owner.is_empty() || branch.is_empty() || branch.contains(':') {
        return Err(format!("invalid `-H`/`--head` value `{raw}`"));
    }
    let Some((_, approved_path)) = remote_repo_key(approved_url) else {
        return Err(format!(
            "cross-fork `--head {raw}` cannot be verified against {}, which is not a network repository",
            backlot_model::redact::redact_command(approved_url)
        ));
    };
    let Some((approved_owner, _)) = approved_path.split_once('/') else {
        return Err(format!(
            "cross-fork `--head {raw}` cannot be verified against {}",
            backlot_model::redact::redact_command(approved_url)
        ));
    };
    if !owner.eq_ignore_ascii_case(approved_owner) {
        return Err(format!(
            "cross-fork `--head {raw}` targets owner `{owner}`, not approved repository owner `{approved_owner}`"
        ));
    }
    Ok(branch.to_string())
}

/// Normalize a `(host, path)` repository key for GitHub/GH comparisons where
/// repository owner and name are case-insensitive (`Acme/Shop` == `acme/shop`).
pub(crate) fn normalize_gh_key((host, path): (String, String)) -> (String, String) {
    (host.to_ascii_lowercase(), path.to_ascii_lowercase())
}

/// Whether `policy.remotes` records a repository matching `key` (case-insensitive
/// on owner/name for GitHub/GH comparisons).
pub(crate) fn policy_records_gh_repo(policy: &PushPolicy, key: &(String, String)) -> bool {
    policy
        .remotes
        .iter()
        .filter_map(|r| remote_repo_key(&r.url))
        .any(|rec| normalize_gh_key(rec) == *key)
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
    if !policy_records_gh_repo(policy, &key) {
        return Err(format!(
            "`-R {raw}` is not a recorded remote of this studio's repository"
        ));
    }
    let approved = remote_repo_key(approved_url)
        .map(normalize_gh_key)
        .ok_or_else(|| {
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

#[cfg(test)]
mod review_tests {
    use backlot_model::event::PushPolicy;
    use backlot_model::push_policy::RecordedRemote;

    use super::{gh_base_flag, gh_head_flag, parse_gh_head, verify_gh_repo_flag};

    fn sv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn h16_pflag_head_and_base_parsing_and_cross_fork_refusal() {
        for argv in [
            sv(&["gh", "pr", "create", "-Hfeat/a"]),
            sv(&["gh", "pr", "create", "-H=feat/a"]),
            sv(&["gh", "pr", "create", "-dH", "feat/a"]),
            sv(&["gh", "pr", "create", "-dHfeat/a"]),
            sv(&["gh", "pr", "create", "-dH=feat/a"]),
            sv(&["gh", "pr", "create", "--head=feat/a"]),
            sv(&["gh", "pr", "create", "--head", "feat/a"]),
        ] {
            assert_eq!(gh_head_flag(&argv).unwrap().as_deref(), Some("feat/a"), "{argv:?}");
        }
        for argv in [
            sv(&["gh", "pr", "create", "-Bmain"]),
            sv(&["gh", "pr", "create", "-B=main"]),
            sv(&["gh", "pr", "create", "-dB", "main"]),
            sv(&["gh", "pr", "create", "-dBmain"]),
            sv(&["gh", "pr", "create", "--base=main"]),
        ] {
            assert_eq!(gh_base_flag(&argv).unwrap().as_deref(), Some("main"), "{argv:?}");
        }
        // Values of other flags or words after `--` must not spoof `-H`/`-B`.
        for argv in [
            sv(&["gh", "pr", "create", "--title", "-H", "evil"]),
            sv(&["gh", "pr", "create", "-tHevil"]),
            sv(&["gh", "pr", "create", "-dt", "-H"]),
            sv(&["gh", "pr", "create", "--", "-H", "evil"]),
        ] {
            assert_eq!(gh_head_flag(&argv).unwrap(), None, "{argv:?}");
        }
        // Repeated, empty, or dangling flags fail closed.
        for bad in [
            sv(&["gh", "pr", "create", "-H", "a", "-H", "b"]),
            sv(&["gh", "pr", "create", "-Ha", "--head=b"]),
            sv(&["gh", "pr", "create", "-H"]),
            sv(&["gh", "pr", "create", "-H="]),
            sv(&["gh", "pr", "create", "--head="]),
        ] {
            assert!(gh_head_flag(&bad).is_err(), "{bad:?}");
        }
        for bad in [
            sv(&["gh", "pr", "create", "-B", "a", "-B", "b"]),
            sv(&["gh", "pr", "create", "-B"]),
            sv(&["gh", "pr", "create", "--base="]),
        ] {
            assert!(gh_base_flag(&bad).is_err(), "{bad:?}");
        }

        // Cross-fork `owner:branch` allowed only when owner matches approved repo (case-insensitive).
        let approved = "https://github.com/Acme/Shop.git";
        assert_eq!(parse_gh_head("feat/a", approved).unwrap(), "feat/a");
        assert_eq!(parse_gh_head("acme:feat/a", approved).unwrap(), "feat/a");
        assert_eq!(parse_gh_head("ACME:feat/a", approved).unwrap(), "feat/a");
        assert!(parse_gh_head("attacker:feat/a", approved).is_err());
        assert!(parse_gh_head(":feat/a", approved).is_err());
        assert!(parse_gh_head("acme:", approved).is_err());
        assert!(parse_gh_head("acme:feat/a", "/local/bare.git").is_err());
    }

    #[test]
    fn m10_mixed_case_github_repo_verification_succeeds() {
        let approved = "https://github.com/Acme/Shop.git";
        let policy = PushPolicy {
            remotes: vec![RecordedRemote {
                repo: None,
                name: "origin".into(),
                url: approved.into(),
            }],
            ..PushPolicy::default()
        };
        assert!(verify_gh_repo_flag("Acme/Shop", approved, &policy).is_ok());
        assert!(verify_gh_repo_flag("acme/shop", approved, &policy).is_ok());
        assert!(verify_gh_repo_flag("ACME/SHOP", approved, &policy).is_ok());
        assert!(verify_gh_repo_flag("GitHub.com/Acme/Shop", approved, &policy).is_ok());
        assert!(verify_gh_repo_flag("acme/other", approved, &policy).is_err());
    }
}
