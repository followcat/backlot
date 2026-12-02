//! Spec parsing, validation, and dry-run planning for multi-repo workspaces.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::members::{DEFAULT_NEW_REPO_BRANCH, MemberSpec, NewRepoSpec};

use crate::cli::Fail;
use crate::gitcmd::GitRun;
use crate::workareas::err_line;

/// Studio-name character rule (`[a-z0-9][a-z0-9_-]*`) without the
/// 16-char terminal cap so longer repository folder names stay usable.
pub(crate) fn valid_member_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn check_member_name(name: &str, flag: &str, hint: &str) -> Result<(), Fail> {
    if valid_member_name(name) {
        Ok(())
    } else {
        Err(Fail::usage(format!(
            "bad {flag} name '{name}': use lowercase letters, digits, '-' or '_', starting with a letter or digit{hint}"
        )))
    }
}

/// Parse `[<name>=]<path>[#<ref>]` for `--member`.
pub(crate) fn parse_member_spec(raw: &str) -> Result<MemberSpec, Fail> {
    if raw.is_empty() {
        return Err(Fail::usage("--member cannot be empty"));
    }
    let (left, git_ref) = match raw.split_once('#') {
        Some((l, r)) => {
            if r.trim().is_empty() {
                return Err(Fail::usage(format!(
                    "empty ref after '#' in --member '{raw}'"
                )));
            }
            (l, Some(r.to_string()))
        }
        None => (raw, None),
    };
    let (name, path) = match left.split_once('=') {
        Some((n, p)) => {
            if p.trim().is_empty() {
                return Err(Fail::usage(format!("missing path in --member '{raw}'")));
            }
            check_member_name(n, "member", "")?;
            (n.to_string(), p.to_string())
        }
        None => {
            if left.trim().is_empty() {
                return Err(Fail::usage(format!("missing path in --member '{raw}'")));
            }
            let p = Path::new(left);
            let inferred = p
                .file_name()
                .map(|s| s.to_os_string())
                .or_else(|| {
                    fs::canonicalize(p)
                        .ok()
                        .and_then(|c| c.file_name().map(|s| s.to_os_string()))
                })
                .and_then(|s| s.into_string().ok())
                .ok_or_else(|| {
                    Fail::usage(format!(
                        "bad --member '{raw}': cannot infer name from path; pass '<name>=<path>'"
                    ))
                })?;
            check_member_name(&inferred, "member", " (pass '<name>=<path>' to rename)")?;
            (inferred, left.to_string())
        }
    };
    Ok(MemberSpec {
        name,
        path,
        git_ref,
    })
}

/// Parse `<name>[#<branch>]` for `--new-repo`.
pub(crate) fn parse_new_repo_spec(raw: &str) -> Result<NewRepoSpec, Fail> {
    if raw.is_empty() {
        return Err(Fail::usage("--new-repo cannot be empty"));
    }
    let (name, branch) = match raw.split_once('#') {
        Some((n, b)) => {
            if b.trim().is_empty() || b.chars().any(char::is_whitespace) {
                return Err(Fail::usage(format!(
                    "bad branch after '#' in --new-repo '{raw}'"
                )));
            }
            (n, b.to_string())
        }
        None => (raw, DEFAULT_NEW_REPO_BRANCH.to_string()),
    };
    check_member_name(name, "new-repo", "")?;
    Ok(NewRepoSpec {
        name: name.to_string(),
        branch,
    })
}

/// Target workspace directory (`<base>/studios/<studio>/workspace`).
pub(crate) fn workspace_dir(base: &Path, studio: &str) -> PathBuf {
    crate::store::studio_dir(base, studio).join("workspace")
}

/// Resolve relative member paths against cwd and canonicalize existing dirs.
pub(crate) fn canonicalize_members(members: &[MemberSpec]) -> Result<Vec<MemberSpec>, Fail> {
    let cwd = std::env::current_dir()
        .map_err(|e| Fail::refused(format!("cannot read current dir: {e}")))?;
    Ok(members
        .iter()
        .map(|m| {
            let p = Path::new(&m.path);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            };
            let resolved = fs::canonicalize(&abs).unwrap_or(abs);
            MemberSpec {
                name: m.name.clone(),
                path: resolved.to_string_lossy().into_owned(),
                git_ref: m.git_ref.clone(),
            }
        })
        .collect())
}

/// Pure uniqueness and name check across `--member` and `--new-repo`.
pub(crate) fn check_unique_names(
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
) -> Result<(), Fail> {
    let mut seen = BTreeSet::new();
    for m in members {
        check_member_name(&m.name, "member", "")?;
        if !seen.insert(m.name.as_str()) {
            return Err(Fail::refused(format!("duplicate member name '{}'", m.name)));
        }
    }
    for nr in new_repos {
        check_member_name(&nr.name, "new-repo", "")?;
        if !seen.insert(nr.name.as_str()) {
            return Err(Fail::refused(format!(
                "duplicate member name '{}'",
                nr.name
            )));
        }
    }
    Ok(())
}

/// Ensure unique names across members and `--new-repo`s plus valid branches.
pub(crate) fn validate_specs(
    git: &mut GitRun<'_>,
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
) -> Result<(), Fail> {
    check_unique_names(members, new_repos)?;
    for nr in new_repos {
        let check = git(&["check-ref-format", "--branch", &nr.branch], ".");
        if check.code != 0 {
            return Err(Fail::usage(format!(
                "new-repo '{}': invalid branch name '{}'",
                nr.name, nr.branch
            )));
        }
    }
    Ok(())
}

pub(crate) fn check_target_absent(base: &Path, studio: &str) -> Result<(), Fail> {
    let ws = workspace_dir(base, studio);
    if ws.exists() {
        return Err(Fail::refused(format!(
            "workspace directory already exists: {}",
            ws.display()
        )));
    }
    Ok(())
}

pub(crate) fn is_git_repo_root(git: &mut GitRun<'_>, dir: &Path) -> Result<bool, Fail> {
    if !dir.is_dir() {
        return Ok(false);
    }
    let dir_str = dir.to_string_lossy();
    if crate::paths::is_git(dir) {
        let top = git(&["-C", &dir_str, "rev-parse", "--show-toplevel"], &dir_str);
        if top.code == 0 {
            let canon_top = fs::canonicalize(top.stdout.trim())
                .unwrap_or_else(|_| PathBuf::from(top.stdout.trim()));
            let canon_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            return Ok(canon_top == canon_dir);
        }
        return Ok(false);
    }
    let bare = git(
        &["-C", &dir_str, "rev-parse", "--is-bare-repository"],
        &dir_str,
    );
    if bare.code == 0 && bare.stdout.trim() == "true" {
        let gdir = git(&["-C", &dir_str, "rev-parse", "--git-dir"], &dir_str);
        if gdir.code == 0 {
            let raw = Path::new(gdir.stdout.trim());
            let abs = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                dir.join(raw)
            };
            let canon_git = fs::canonicalize(&abs).unwrap_or(abs);
            let canon_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            return Ok(canon_git == canon_dir);
        }
    }
    Ok(false)
}

pub(crate) fn git_common_dir(
    git: &mut GitRun<'_>,
    repo: &Path,
    name: &str,
) -> Result<String, Fail> {
    let rstr = repo.to_string_lossy();
    let out = git(&["-C", &rstr, "rev-parse", "--git-common-dir"], &rstr);
    if out.code != 0 {
        return Err(Fail::refused(format!(
            "member '{}' ({}): git rev-parse failed: {}",
            name,
            repo.display(),
            err_line(&out)
        )));
    }
    let raw = Path::new(out.stdout.trim());
    let abs = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo.join(raw)
    };
    let canon = fs::canonicalize(&abs).unwrap_or(abs);
    Ok(canon.to_string_lossy().into_owned())
}

pub(super) fn list_remotes(git: &mut GitRun<'_>, repo: &str) -> Vec<String> {
    let out = git(&["-C", repo, "remote"], repo);
    if out.code != 0 {
        return Vec::new();
    }
    out.stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn split_configured_remote<'a>(
    remotes: &[String],
    spec: &'a str,
) -> Option<(&'a str, &'a str)> {
    remotes
        .iter()
        .filter_map(|r| {
            let prefix = format!("{r}/");
            spec.strip_prefix(&prefix)
                .filter(|b| !b.is_empty())
                .map(|b| (&spec[..r.len()], b))
        })
        .max_by_key(|(r, _)| r.len())
}

pub(super) fn resolve_commit(
    git: &mut GitRun<'_>,
    repo: &str,
    rev: &str,
    short: bool,
) -> Result<String, String> {
    let target = format!("{rev}^{{commit}}");
    let args: &[&str] = if short {
        &["-C", repo, "rev-parse", "--short=7", "--verify", &target]
    } else {
        &["-C", repo, "rev-parse", "--verify", &target]
    };
    let out = git(args, repo);
    if out.code == 0 {
        Ok(out.stdout.trim().to_string())
    } else {
        Err(err_line(&out))
    }
}

/// Validate member repos/refs/new-repos without touching disk or fetching,
/// returning human-readable plan lines.
pub(crate) fn inspect_plan(
    git: &mut GitRun<'_>,
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
) -> Result<Vec<String>, Fail> {
    validate_specs(git, members, new_repos)?;
    let mut lines = Vec::with_capacity(members.len() + new_repos.len());
    for m in members {
        if !is_git_repo_root(git, Path::new(&m.path))? {
            return Err(Fail::refused(format!(
                "member '{}' ({}): not a git repository",
                m.name, m.path
            )));
        }
        let remotes = list_remotes(git, &m.path);
        let ref_spec = m.effective_ref();
        let is_remote = split_configured_remote(&remotes, ref_spec).is_some();
        match resolve_commit(git, &m.path, ref_spec, true) {
            Ok(short) => {
                let tag = if is_remote {
                    format!("({short}, will fetch)")
                } else {
                    format!("({short})")
                };
                lines.push(format!("{} ← {} @ {} {tag}", m.name, m.path, ref_spec));
            }
            Err(_) if is_remote => {
                lines.push(format!(
                    "{} ← {} @ {} (will fetch)",
                    m.name, m.path, ref_spec
                ));
            }
            Err(why) => {
                return Err(Fail::refused(format!(
                    "member '{}' ({}): cannot resolve '{}': {why}",
                    m.name, m.path, ref_spec
                )));
            }
        }
    }
    for nr in new_repos {
        lines.push(format!("{} ← new repo ({})", nr.name, nr.branch));
    }
    Ok(lines)
}

/// Fallback plan formatter when `card show` displays an archived or offline card.
pub(crate) fn format_unverified_plan(
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
) -> Vec<String> {
    members
        .iter()
        .map(|m| format!("{} ← {} @ {}", m.name, m.path, m.effective_ref()))
        .chain(
            new_repos
                .iter()
                .map(|nr| format!("{} ← new repo ({})", nr.name, nr.branch)),
        )
        .collect()
}
