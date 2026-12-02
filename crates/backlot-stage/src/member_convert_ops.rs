//! Conversion materialization for `studio member add` on a finished
//! single-repository studio: the original checkout becomes a detached
//! workspace member, integration moves under it, terminal task worktrees are
//! pruned, and one scoped guard can restore the exact pre-conversion layout.

use std::fs;
use std::path::{Path, PathBuf};

use crate::cli::Fail;
use crate::gitcmd::GitRun;
use crate::member_add_ops::{AddedMemberFacts, AddedMemberSpec, write_manifest_bytes};
use crate::member_convert_guard::{ConversionGuard, IntegrationRollback};
use crate::member_convert_preflight::{ConversionPreflight, integration_staging};
use crate::members::{git_common_dir, resolve_commit, workspace_dir};
use crate::members_ops::{
    MANIFEST_FILE, MaterializedMember, WorkspaceManifest, init_new_repo, resolve_or_fetch_member,
};
use crate::workareas::{err_line, remove_worktree};

#[derive(Debug, Clone)]
pub(crate) struct ConversionFacts {
    pub workspace: String,
    pub old_name: String,
    pub old_path: String,
    pub source: String,
    pub base_sha: String,
    pub added: AddedMemberFacts,
}

fn add_detached(
    git: &mut GitRun<'_>,
    source: &str,
    target: &Path,
    sha: &str,
    what: &str,
) -> Result<PathBuf, Fail> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| Fail::refused(format!("cannot create {}: {e}", parent.display())))?;
    }
    let t = target.to_string_lossy().into_owned();
    let out = git(
        &["-C", source, "worktree", "add", "--detach", &t, sha],
        source,
    );
    if out.code != 0 {
        return Err(Fail::refused(format!(
            "{what}: git worktree add failed: {}",
            err_line(&out)
        )));
    }
    Ok(fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf()))
}

fn add_branch(
    git: &mut GitRun<'_>,
    repo: &str,
    branch: &str,
    target: &Path,
    base: &str,
    create: bool,
    what: &str,
) -> Result<(), Fail> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| Fail::refused(format!("cannot create {}: {e}", parent.display())))?;
    }
    let t = target.to_string_lossy().into_owned();
    let args = if create {
        vec!["-C", repo, "worktree", "add", "-b", branch, &t, base]
    } else {
        vec!["-C", repo, "worktree", "add", &t, branch]
    };
    let out = git(&args, repo);
    if out.code != 0 {
        return Err(Fail::refused(format!(
            "{what}: git worktree add failed: {}",
            err_line(&out)
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn convert_integration(
    git: &mut GitRun<'_>,
    source: &str,
    sdir: &Path,
    studio: &str,
    old_name: &str,
    existed: bool,
    guard: &mut ConversionGuard,
) -> Result<(), Fail> {
    let original = sdir.join("work/integration");
    let container = original.clone();
    let target = container.join(old_name);
    let branch = format!("backlot/{studio}/integration");
    if existed {
        let staging = integration_staging(sdir);
        let orig_s = original.to_string_lossy().into_owned();
        let staging_s = staging.to_string_lossy().into_owned();
        let first = git(
            &["-C", source, "worktree", "move", &orig_s, &staging_s],
            source,
        );
        if first.code != 0 {
            if !err_line(&first).to_ascii_lowercase().contains("submodule") {
                return Err(Fail::refused(format!(
                    "cannot move work/integration: {}",
                    err_line(&first)
                )));
            }
            let rm = remove_worktree(git, source, &orig_s, false);
            if rm.code != 0 {
                return Err(Fail::refused(format!(
                    "cannot replace submodule integration worktree: {}",
                    err_line(&rm)
                )));
            }
            add_branch(
                git,
                source,
                &branch,
                &target,
                &branch,
                false,
                "reattach integration",
            )?;
            guard.integration = IntegrationRollback::Reattached {
                repo: source.to_string(),
                original,
                target,
                branch,
            };
            return Ok(());
        }
        fs::create_dir_all(&container)
            .map_err(|e| Fail::refused(format!("cannot create {}: {e}", container.display())))?;
        let target_s = target.to_string_lossy().into_owned();
        let second = git(
            &["-C", source, "worktree", "move", &staging_s, &target_s],
            source,
        );
        if second.code != 0 {
            let _ = git(
                &["-C", source, "worktree", "move", &staging_s, &orig_s],
                source,
            );
            return Err(Fail::refused(format!(
                "cannot move integration into member: {}",
                err_line(&second)
            )));
        }
        guard.integration = IntegrationRollback::Moved {
            repo: source.to_string(),
            original,
            staging,
            target,
        };
        return Ok(());
    }
    let branch_exists = git(
        &[
            "-C",
            source,
            "rev-parse",
            "--verify",
            &format!("refs/heads/{branch}"),
        ],
        source,
    )
    .code
        == 0;
    add_branch(
        git,
        source,
        &branch,
        &target,
        "HEAD",
        !branch_exists,
        "create integration",
    )?;
    if !branch_exists {
        guard.branches.push((source.to_string(), branch));
    }
    guard.worktrees.push((
        source.to_string(),
        fs::canonicalize(&target).unwrap_or(target),
    ));
    guard.integration = IntegrationRollback::Fresh;
    Ok(())
}

/// Materialize the converted original and the added member. The ledger is
/// appended only after this returns, and the guard commits only after that
/// append succeeds.
pub(crate) fn materialize_conversion(
    base: &Path,
    studio: &str,
    pre: &ConversionPreflight,
    spec: &AddedMemberSpec,
    git: &mut GitRun<'_>,
) -> Result<(ConversionFacts, ConversionGuard), Fail> {
    let sdir = crate::store::studio_dir(base, studio);
    let ws = workspace_dir(base, studio);
    fs::create_dir_all(&ws)
        .map_err(|e| Fail::refused(format!("cannot create workspace {}: {e}", ws.display())))?;
    let mut guard = ConversionGuard {
        workspace_dir: ws.clone(),
        manifest_file: sdir.join(MANIFEST_FILE),
        worktrees: Vec::new(),
        branches: Vec::new(),
        new_repo_dir: None,
        integration: IntegrationRollback::None,
        integration_container: sdir.join("work/integration"),
        pruned_tasks: Vec::new(),
        committed: false,
    };

    let old_target = ws.join(&pre.old_name);
    let old_common = git_common_dir(git, Path::new(&pre.source), &pre.old_name)?;
    let old_path = add_detached(
        git,
        &pre.source,
        &old_target,
        &pre.base_sha,
        "original repository member",
    )?;
    guard.worktrees.push((old_common.clone(), old_path.clone()));

    let (name, source, git_ref, new_repo) = match spec {
        AddedMemberSpec::Member(m) => (
            m.name.clone(),
            Some(m.path.clone()),
            m.git_ref.clone(),
            false,
        ),
        AddedMemberSpec::NewRepo(nr) => (nr.name.clone(), None, None, true),
    };
    let target = ws.join(&name);
    // `owner` is where rollback runs git for the added member: its common
    // dir, which outlives the `workspace/<name>` worktree removed first.
    let (base_sha, work_repo, owner, manifest_member) = match spec {
        AddedMemberSpec::Member(m) => {
            let sha = resolve_or_fetch_member(git, m)?;
            let common = git_common_dir(git, Path::new(&m.path), &m.name)?;
            let path = add_detached(git, &m.path, &target, &sha, "added member")?;
            guard.worktrees.push((common.clone(), path.clone()));
            (
                sha,
                path.to_string_lossy().into_owned(),
                common.clone(),
                Some(MaterializedMember {
                    name: name.clone(),
                    source_repo: common,
                    source_path: Some(m.path.clone()),
                    removed: false,
                }),
            )
        }
        AddedMemberSpec::NewRepo(nr) => {
            init_new_repo(git, &ws, &nr.name, &nr.branch)?;
            guard.new_repo_dir = Some(target.clone());
            let target_s = target.to_string_lossy().into_owned();
            let sha = resolve_commit(git, &target_s, "HEAD", false).map_err(|why| {
                Fail::refused(format!(
                    "new-repo '{}': cannot resolve HEAD: {why}",
                    nr.name
                ))
            })?;
            (sha, target_s.clone(), target_s, None)
        }
    };

    convert_integration(
        git,
        &pre.source,
        &sdir,
        studio,
        &pre.old_name,
        pre.integration_exists,
        &mut guard,
    )?;

    let integration_branch = format!("backlot/{studio}/integration");
    let new_integration = sdir.join("work/integration").join(&name);
    add_branch(
        git,
        &work_repo,
        &integration_branch,
        &new_integration,
        "HEAD",
        true,
        "added member integration",
    )?;
    guard.worktrees.push((
        owner.clone(),
        fs::canonicalize(&new_integration).unwrap_or(new_integration),
    ));
    guard.branches.push((owner, integration_branch.clone()));

    for task in &pre.terminal_tasks {
        let path = sdir.join("work").join(task);
        let p = path.to_string_lossy().into_owned();
        let out = remove_worktree(git, &pre.source, &p, false);
        if out.code != 0 {
            return Err(Fail::refused(format!(
                "cannot prune terminal work/{task}: {}",
                err_line(&out)
            )));
        }
        guard
            .pruned_tasks
            .push((pre.source.clone(), path, format!("backlot/{studio}/{task}")));
    }

    let mut members = vec![MaterializedMember {
        name: pre.old_name.clone(),
        source_repo: old_common,
        source_path: Some(pre.source.clone()),
        removed: false,
    }];
    let mut new_repos = Vec::new();
    if let Some(entry) = manifest_member {
        members.push(entry);
    } else {
        new_repos.push(name.clone());
    }
    write_manifest_bytes(
        &guard.manifest_file,
        &WorkspaceManifest { members, new_repos },
    )?;

    let facts = ConversionFacts {
        // Canonical like the member paths: `studio.converted` validation
        // requires each member directly inside this directory.
        workspace: fs::canonicalize(&ws)
            .unwrap_or(ws)
            .to_string_lossy()
            .into_owned(),
        old_name: pre.old_name.clone(),
        old_path: old_path.to_string_lossy().into_owned(),
        source: pre.source.clone(),
        base_sha: pre.base_sha.clone(),
        added: AddedMemberFacts {
            name,
            path: fs::canonicalize(&target)
                .unwrap_or(target)
                .to_string_lossy()
                .into_owned(),
            source,
            git_ref,
            base_sha,
            new_repo,
        },
    };
    Ok((facts, guard))
}
