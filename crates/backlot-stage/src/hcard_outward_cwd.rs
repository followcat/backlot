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

pub(crate) fn normalize_lexical(base: &Path, target: &Path) -> PathBuf {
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
    let (resolved, nwork) = if has_git_override() {
        (logical.clone(), normalize_lexical(role_cwd, work_area))
    } else {
        (
            normalize_resolve(role_cwd, &logical),
            normalize_resolve(role_cwd, work_area),
        )
    };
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
    let (resolved, nwork) = if has_git_override() {
        (
            normalize_lexical(request_cwd, effective),
            normalize_lexical(request_cwd, work_area),
        )
    } else {
        (
            normalize_resolve(request_cwd, effective),
            normalize_resolve(request_cwd, work_area),
        )
    };
    if !path_inside(&resolved, &[nwork]) {
        return Err("outward target directory must stay inside the role work area".into());
    }
    Ok(resolved)
}

/// Refuse `git` global repository-relocation flags (`--git-dir`, `--work-tree`,
/// `--bare`) on outward commands so inspection and execution always agree on
/// the repository at the effective working directory.
pub(crate) fn reject_git_repo_overrides(argv: &[String]) -> Result<(), String> {
    let is_git = argv
        .first()
        .and_then(|a| Path::new(a).file_name())
        .is_some_and(|n| n == "git");
    if !is_git {
        return Ok(());
    }
    let parsed = parse_git_invocation(&argv[1..]);
    if !parsed.git_dir_flags.is_empty() {
        return Err("outward git command cannot override --git-dir".into());
    }
    if !parsed.work_tree_flags.is_empty() {
        return Err("outward git command cannot override --work-tree".into());
    }
    if parsed.bare_c_dirs.is_some() {
        return Err("outward git command cannot use --bare".into());
    }
    Ok(())
}

fn remote_toplevel(dir: &Path, env: &Env, role_dir: Option<&Path>) -> Option<PathBuf> {
    let (0, out, _) = run_real_git(&["rev-parse", "--show-toplevel"], dir, env, role_dir)? else {
        return None;
    };
    let trimmed = out.trim();
    let p = Path::new(trimmed);
    if trimmed.is_empty() || !p.is_absolute() {
        return None;
    }
    Some(normalize_lexical(p, p))
}

/// For machine studios (`has_git_override()`), verify canonical remote symlink
/// containment via remote `git rev-parse --show-toplevel` instead of relying
/// on hub-local `canonicalize()`.
pub(crate) fn verify_remote_outward_containment(
    cwd: &Path,
    raw_eff: &Path,
    work_area: &Path,
    members: &[String],
    env: &Env,
    role_dir: Option<&Path>,
) -> Result<(), String> {
    if !has_git_override() {
        return Ok(());
    }
    let norm_work = normalize_lexical(work_area, work_area);
    let norm_cwd = normalize_lexical(work_area, cwd);
    let norm_eff = normalize_lexical(cwd, raw_eff);
    if !path_inside(&norm_cwd, std::slice::from_ref(&norm_work)) {
        return Err("outward cwd outside role work area".into());
    }
    if !path_inside(&norm_eff, std::slice::from_ref(&norm_work)) {
        return Err("outward target directory outside role work area".into());
    }
    let Some(eff_top) = remote_toplevel(raw_eff, env, role_dir) else {
        return Err(format!(
            "cannot resolve remote outward target directory '{}'",
            raw_eff.display()
        ));
    };
    if members.is_empty() {
        let Some(work_top) = remote_toplevel(work_area, env, role_dir) else {
            return Err(format!(
                "cannot resolve remote role work area '{}'",
                work_area.display()
            ));
        };
        if !path_inside(&eff_top, std::slice::from_ref(&work_top)) {
            return Err("outward target directory resolves outside the remote role work area".into());
        }
        if cwd != raw_eff {
            let Some(cwd_top) = remote_toplevel(cwd, env, role_dir) else {
                return Err(format!(
                    "cannot resolve remote outward cwd '{}'",
                    cwd.display()
                ));
            };
            if !path_inside(&cwd_top, std::slice::from_ref(&work_top)) {
                return Err("outward cwd resolves outside the remote role work area".into());
            }
        }
        return Ok(());
    }
    let allowed_roots: Vec<PathBuf> = members
        .iter()
        .filter_map(|m| remote_toplevel(&work_area.join(member_leaf(m)), env, role_dir))
        .collect();
    if allowed_roots.is_empty() {
        return Err("cannot resolve remote workspace members".into());
    }
    if !path_inside(&eff_top, &allowed_roots) {
        return Err("outward target directory resolves outside the remote role work area".into());
    }
    if cwd != raw_eff && norm_cwd != norm_work {
        let Some(cwd_top) = remote_toplevel(cwd, env, role_dir) else {
            return Err(format!(
                "cannot resolve remote outward cwd '{}'",
                cwd.display()
            ));
        };
        if !path_inside(&cwd_top, &allowed_roots) {
            return Err("outward cwd resolves outside the remote role work area".into());
        }
    }
    Ok(())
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

#[cfg(test)]
mod review_tests {
    use std::path::Path;
    use std::sync::Arc;

    use crate::cli::Env;
    use crate::guard_git_env::{GitExecFn, with_git_override};

    use super::{reject_git_repo_overrides, verify_remote_outward_containment};

    fn sv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn c12_rejects_git_dir_work_tree_and_bare_overrides() {
        assert!(reject_git_repo_overrides(&sv(&["git", "push", "origin", "main"])).is_ok());
        assert!(reject_git_repo_overrides(&sv(&["gh", "pr", "create"])).is_ok());
        for bad in [
            sv(&["git", "--git-dir=./sub/.git", "push", "origin", "main"]),
            sv(&["git", "--git-dir", "./sub/.git", "push", "origin", "main"]),
            sv(&["git", "--work-tree=./sub", "push", "origin", "main"]),
            sv(&["git", "--bare", "push", "origin", "main"]),
        ] {
            assert!(reject_git_repo_overrides(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn m12_remote_containment_catches_remote_symlink_escape() {
        let env = Env::default();
        let work = Path::new("/remote-only-host/work/t1");
        let escape = Path::new("/remote-only-host/work/t1/evil_link");
        let valid_sub = Path::new("/remote-only-host/work/t1/crates/app");
        let runner: Arc<GitExecFn> = Arc::new(|args: &[&str], cwd: &Path| {
            if args == ["rev-parse", "--show-toplevel"] {
                if cwd.to_string_lossy().contains("evil_link") {
                    return Some((0, "/outside/evil-repo\n".into(), String::new()));
                }
                return Some((0, "/real/remote-only-host/work/t1\n".into(), String::new()));
            }
            None
        });
        with_git_override(runner, || {
            assert!(
                verify_remote_outward_containment(work, valid_sub, work, &[], &env, None).is_ok()
            );
            let err = verify_remote_outward_containment(work, escape, work, &[], &env, None)
                .unwrap_err();
            assert!(err.contains("outside the remote role work area"), "{err}");
            let err_cwd = verify_remote_outward_containment(escape, work, work, &[], &env, None)
                .unwrap_err();
            assert!(
                err_cwd.contains("outside the remote role work area"),
                "{err_cwd}"
            );
        });
    }
}
