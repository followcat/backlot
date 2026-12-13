//! Request and effective-directory resolution for outward cards. `git -C`
//! chooses where git runs inside the role's work area; `--cwd` chooses the
//! request directory the card later spawns in. Neither may escape the area.

use std::path::{Component, Path, PathBuf};

use crate::cli::Env;
use crate::guard_git_env::{
    effective_cwd, has_git_override, normalize_resolve, path_inside, run_real_git,
};
use crate::guard_git_parse::parse_git_invocation;

/// The role's own cwd: the process cwd when it already sits inside the work
/// area, otherwise the area root (the same fallback `ask --run` has always
/// used when a test or wrapper invokes the command away from the terminal).
pub(crate) fn role_cwd(cur: &Path, work_area: &Path) -> PathBuf {
    let ncur = normalize_resolve(cur, cur);
    let nwork = normalize_resolve(cur, work_area);
    if work_area.is_dir() && !path_inside(&ncur, &[nwork]) {
        work_area.to_path_buf()
    } else {
        cur.to_path_buf()
    }
}

fn normalize_lexical(base: &Path, target: &Path) -> PathBuf {
    let abs = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

/// Resolve `--cwd` (or the role cwd when absent) and require the result to
/// stay inside the role work area. `raw` is relative to the role cwd.
pub(crate) fn resolve_request_cwd(
    raw: Option<&Path>,
    role_cwd: &Path,
    work_area: &Path,
    must_exist: bool,
) -> Result<PathBuf, String> {
    let candidate = raw
        .map(|p| {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                role_cwd.join(p)
            }
        })
        .unwrap_or_else(|| role_cwd.to_path_buf());
    let logical = normalize_lexical(role_cwd, &candidate);
    let resolved = normalize_resolve(role_cwd, &logical);
    let nwork = normalize_resolve(role_cwd, work_area);
    if !path_inside(&resolved, &[nwork]) {
        return Err("outward cwd must stay inside the role work area".into());
    }
    if must_exist && !logical.is_dir() {
        return Err(format!("outward cwd does not exist: {}", logical.display()));
    }
    Ok(logical)
}

/// Normalize the classifier's effective cwd (after `git -C`) and apply the
/// same strict work-area boundary to it.
pub(crate) fn resolve_effective_cwd(
    request_cwd: &Path,
    effective: &Path,
    work_area: &Path,
) -> Result<PathBuf, String> {
    let resolved = normalize_resolve(request_cwd, effective);
    let nwork = normalize_resolve(request_cwd, work_area);
    if !path_inside(&resolved, &[nwork]) {
        return Err("outward target directory must stay inside the role work area".into());
    }
    Ok(resolved)
}

/// The directory the recorded argv itself selects: `git -C` flags apply in
/// order; every other outward command starts at the request cwd.
pub(crate) fn effective_from_argv(argv: &[String], request_cwd: &Path) -> PathBuf {
    let is_git = argv
        .first()
        .and_then(|a| Path::new(a).file_name())
        .is_some_and(|n| n == "git");
    if !is_git {
        return request_cwd.to_path_buf();
    }
    let parsed = parse_git_invocation(&argv[1..]);
    effective_cwd(request_cwd, &parsed.c_dirs)
}

/// The two directories a recorded outward command names: where it spawns
/// (the request cwd) and where it targets (after `git -C`). They stay apart
/// so a relative `-C repo` is applied once, when the argv runs, and never
/// again when a card re-resolves the target.
pub(crate) fn spawn_and_target(cwd: &Path, argv: &[String]) -> (PathBuf, PathBuf) {
    (cwd.to_path_buf(), effective_from_argv(argv, cwd))
}

fn member_leaf(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// The display name for the repository a card touches: the member leaf when
/// its leaf matches a workspace member, otherwise the repository path.
pub(crate) fn repo_label(repo_top: &str, members: &[String]) -> String {
    let leaf = member_leaf(repo_top);
    if members.iter().map(|m| member_leaf(m)).any(|m| m == leaf) {
        leaf
    } else {
        repo_top.to_string()
    }
}

/// Refuse an outward git/gh request whose effective directory is not in a
/// repository, keeping three outcomes apart: a missing target, a directory
/// that is not in a repository, and a git that cannot be probed. Workspace
/// refusals teach both valid member-selecting forms. The same wording is
/// used for hub and machine (`--machine`) checks.
pub(crate) fn ensure_outward_repo(
    argv0: &str,
    effective: &Path,
    members: &[String],
    env: &Env,
    role_dir: Option<&Path>,
) -> Result<(), String> {
    let name = Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(argv0);
    if name != "git" && name != "gh" {
        return Ok(());
    }
    // A machine studio's target is a remote path the hub cannot stat; git's
    // own "cannot change to" error is the missing-target signal there.
    if !has_git_override() && !effective.is_dir() {
        return Err(missing_target(effective));
    }
    match run_real_git(&["rev-parse", "--show-toplevel"], effective, env, role_dir) {
        Some((0, _, _)) => return Ok(()),
        Some((_, _, stderr)) if looks_missing(&stderr) => return Err(missing_target(effective)),
        Some(_) => {}
        None => {
            return Err(format!(
                "cannot check outward target '{}': git is unavailable; re-run with an existing repository path",
                effective.display()
            ));
        }
    }
    let mut msg = format!(
        "outward directory '{}' is not inside a git repository",
        effective.display()
    );
    if !members.is_empty() {
        let names = members.iter().map(|m| member_leaf(m)).collect::<Vec<_>>();
        msg.push_str(&format!(
            "; workspace members: {} — use `git -C <member> …` or `ask --run --cwd <member> …`",
            names.join(", ")
        ));
    }
    Err(msg)
}

fn missing_target(effective: &Path) -> String {
    format!(
        "outward target directory '{}' does not exist; re-run with an existing repository or member directory",
        effective.display()
    )
}

/// Git reports a cwd it could not enter this way (local and remote alike).
fn looks_missing(stderr: &str) -> bool {
    let s = stderr.to_ascii_lowercase();
    s.contains("cannot change to") || s.contains("no such file or directory")
}

#[cfg(test)]
#[path = "hcard_outward_cwd_tests.rs"]
mod tests;
