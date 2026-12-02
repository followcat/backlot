//! Pre-write validation for converting a finished single-repository studio.
//! Every refusal in this file happens before any filesystem write.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::state::StudioState;

use crate::cli::Fail;
use crate::gitcmd::GitRun;
use crate::members::{is_git_repo_root, resolve_commit};
use crate::members_ops::MANIFEST_FILE;
use crate::workareas::err_line;

pub(crate) struct ConversionPreflight {
    pub source: String,
    pub base_sha: String,
    pub old_name: String,
    pub terminal_tasks: Vec<String>,
    pub integration_exists: bool,
}

fn git_ok(
    git: &mut GitRun<'_>,
    repo: &str,
    args: &[&str],
    what: &str,
) -> Result<crate::gitcmd::GitOut, Fail> {
    let out = git(args, repo);
    if out.code != 0 {
        return Err(Fail::refused(format!("{what}: {}", err_line(&out))));
    }
    Ok(out)
}

fn valid_old_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn clean_worktree(git: &mut GitRun<'_>, path: &Path, what: &str) -> Result<(), Fail> {
    let p = path.to_string_lossy().into_owned();
    let out = git(&["-C", &p, "status", "--porcelain"], &p);
    if out.code != 0 {
        return Err(Fail::refused(format!(
            "{what} is not a readable git worktree: {}",
            err_line(&out)
        )));
    }
    if !out.stdout.trim().is_empty() {
        return Err(Fail::refused(format!(
            "{what} is dirty; commit, discard or remove its changes first"
        )));
    }
    Ok(())
}

fn audit_work(
    state: &StudioState,
    sdir: &Path,
    studio: &str,
    git: &mut GitRun<'_>,
) -> Result<(Vec<String>, bool), Fail> {
    let work = sdir.join("work");
    let mut tasks = Vec::new();
    let mut integration = false;
    if !work.exists() {
        return Ok((tasks, integration));
    }
    let rd = fs::read_dir(&work)
        .map_err(|e| Fail::refused(format!("cannot read {}: {e}", work.display())))?;
    for entry in rd {
        let entry = entry.map_err(|e| Fail::refused(format!("cannot read work entry: {e}")))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if !path.is_dir() {
            return Err(Fail::refused(format!(
                "unexpected file in work area: {}",
                path.display()
            )));
        }
        if name == "integration" {
            clean_worktree(git, &path, "work/integration")?;
            let p = path.to_string_lossy().into_owned();
            let branch = git_ok(
                git,
                &p,
                &["-C", &p, "branch", "--show-current"],
                "cannot inspect work/integration",
            )?
            .stdout
            .trim()
            .to_string();
            let want = format!("backlot/{studio}/integration");
            if branch != want {
                return Err(Fail::refused(format!(
                    "work/integration is on '{branch}', expected '{want}'"
                )));
            }
            integration = true;
            continue;
        }
        if !state.tasks.contains_key(&name) {
            return Err(Fail::refused(format!(
                "unexpected entry in work area: {}",
                path.display()
            )));
        }
        clean_worktree(git, &path, &format!("work/{name}"))?;
        let p = path.to_string_lossy().into_owned();
        let branch_ref = format!("refs/heads/backlot/{studio}/{name}");
        let out = git(
            &["-C", &p, "merge-base", "--is-ancestor", "HEAD", &branch_ref],
            &p,
        );
        if out.code != 0 {
            return Err(Fail::refused(format!(
                "work/{name} has commits not on backlot/{studio}/{name}"
            )));
        }
        tasks.push(name);
    }
    tasks.sort();
    Ok((tasks, integration))
}

/// The studio-state refusals, in the order a person can act on them:
/// what no finish ever fixes (no-git, `--machine`) first, then "finish
/// it first", then what a finished studio still needs. `run` calls this
/// before validating the member path, so a live studio is never refused
/// for its path first.
pub(crate) fn state_gate(state: &StudioState, sdir: &Path, studio: &str) -> Result<(), Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    if cfg.no_git {
        return Err(Fail::refused(
            "studio member add requires a git studio; a no-git studio has no member repositories",
        ));
    }
    if cfg.machine.is_some() {
        return Err(Fail::refused(
            "studio member add is not available on --machine studios",
        ));
    }
    if state.finished.is_none() {
        return Err(Fail::refused(format!(
            "studio '{studio}' is a live single-repository studio; finish it first, then run `backlot studio member add`"
        )));
    }
    if state.tasks.values().any(|t| !t.status.is_terminal()) {
        return Err(Fail::refused(
            "studio member add on a finished studio requires every task terminal",
        ));
    }
    if let Some(role) = state
        .roles
        .iter()
        .find(|(_, r)| r.live || r.held || r.restart.is_some())
        .map(|(k, _)| k)
    {
        return Err(Fail::refused(format!(
            "studio member add requires no role live, held or restarting; '{role}' is still active"
        )));
    }
    if !cfg.checks.is_empty() || checks_leftovers(sdir) {
        return Err(Fail::refused(
            "studio member add cannot convert a studio with [[checks]]; reopen it, run `backlot studio check remove <name>` for each check, finish it, then add the member",
        ));
    }
    Ok(())
}

/// Every conversion refusal is pre-write. Besides state rules this checks
/// the original checkout, target paths, leftover checks and every existing
/// entry under `<sdir>/work`.
pub(crate) fn preflight(
    state: &StudioState,
    sdir: &Path,
    studio: &str,
    repo_name: Option<&str>,
    added_name: &str,
    git: &mut GitRun<'_>,
) -> Result<ConversionPreflight, Fail> {
    state_gate(state, sdir, studio)?;
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    let source_path = fs::canonicalize(&cfg.repo).unwrap_or_else(|_| PathBuf::from(&cfg.repo));
    let source = source_path.to_string_lossy().into_owned();
    if !source_path.is_dir() || !is_git_repo_root(git, &source_path)? {
        return Err(Fail::refused(format!(
            "original repository '{source}' is missing or is not a git repository root"
        )));
    }
    let base_sha = resolve_commit(git, &source, "HEAD", false).map_err(|why| {
        Fail::refused(format!(
            "original repository '{source}' has no resolvable HEAD: {why}"
        ))
    })?;
    let default_name = source_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let old_name = repo_name.unwrap_or(default_name).to_string();
    if !valid_old_name(&old_name) {
        return Err(Fail::refused(format!("bad member name '{old_name}'")));
    }
    if old_name == added_name {
        return Err(Fail::refused(format!(
            "member '{added_name}' collides with the original repository member name"
        )));
    }
    if sdir.join("workspace").exists() {
        return Err(Fail::refused(format!(
            "workspace path already exists: {}",
            sdir.join("workspace").display()
        )));
    }
    if sdir.join(MANIFEST_FILE).exists() {
        return Err(Fail::refused(format!(
            "workspace manifest already exists: {}",
            sdir.join(MANIFEST_FILE).display()
        )));
    }
    let staging = integration_staging(sdir);
    if staging.exists() {
        return Err(Fail::refused(format!(
            "conversion staging path already exists: {}",
            staging.display()
        )));
    }
    let (terminal_tasks, integration_exists) = audit_work(state, sdir, studio, git)?;
    Ok(ConversionPreflight {
        source,
        base_sha,
        old_name,
        terminal_tasks,
        integration_exists,
    })
}

fn checks_leftovers(sdir: &Path) -> bool {
    let checks = sdir.join("checks");
    fs::read_dir(&checks).is_ok_and(|mut rd| {
        rd.any(|e| {
            e.ok()
                .is_some_and(|e| e.file_name().to_string_lossy().starts_with("run-"))
        })
    })
}

pub(crate) fn integration_staging(sdir: &Path) -> PathBuf {
    sdir.join("work").join(".convert-integration")
}
