//! Additive materialization for `studio member add`: one workspace member,
//! its manifest row, integration worktree and already-started task worktrees,
//! with rollback scoped strictly to what the command created.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::members::{MemberSpec, NewRepoSpec};

use crate::cli::Fail;
use crate::gitcmd::{GitRun, real_git};
use crate::members::{git_common_dir, is_git_repo_root, resolve_commit, workspace_dir};
use crate::members_ops::{
    MANIFEST_FILE, MaterializedMember, WorkspaceManifest, init_new_repo, read_manifest,
    resolve_or_fetch_member,
};
use crate::workareas::err_line;

/// One member being added to an already-running workspace studio.
#[derive(Debug, Clone)]
pub(crate) enum AddedMemberSpec {
    Member(MemberSpec),
    NewRepo(NewRepoSpec),
}

/// Facts the apply step records in `studio.member_added`.
#[derive(Debug, Clone)]
pub(crate) struct AddedMemberFacts {
    pub name: String,
    pub path: String,
    pub source: Option<String>,
    pub git_ref: Option<String>,
    pub base_sha: String,
    pub new_repo: bool,
}

/// Scoped rollback for one added member. Unlike creation's
/// [`MaterializedWorkspace`], this never removes the workspace directory
/// wholesale: it removes only the worktrees, branches and member directory
/// this command created, and restores `workspace.json` to its exact prior
/// bytes (or removes it when the command created it).
pub(crate) struct AddedMemberGuard {
    workspace_dir: PathBuf,
    created_workspace_dir: bool,
    member_dir: PathBuf,
    member_is_new_repo: bool,
    manifest_file: PathBuf,
    manifest_before: Option<Vec<u8>>,
    manifest_touched: bool,
    worktrees: Vec<(String, PathBuf)>,
    branches: Vec<(String, String)>,
    committed: bool,
}

impl AddedMemberGuard {
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for AddedMemberGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        for (repo, wt) in self.worktrees.iter().rev() {
            let wt_s = wt.to_string_lossy().into_owned();
            let _ = real_git(&["-C", repo, "worktree", "remove", "--force", &wt_s], repo);
            let _ = real_git(&["-C", repo, "worktree", "prune"], repo);
        }
        for (repo, branch) in self.branches.iter().rev() {
            let _ = real_git(&["-C", repo, "branch", "-D", branch], repo);
        }
        if self.member_is_new_repo {
            let _ = fs::remove_dir_all(&self.member_dir);
        }
        if self.manifest_touched {
            match &self.manifest_before {
                Some(bytes) => {
                    let _ = fs::write(&self.manifest_file, bytes);
                }
                None => {
                    let _ = fs::remove_file(&self.manifest_file);
                }
            }
        }
        if self.created_workspace_dir {
            // Only an empty directory is removed; this is intentionally
            // not remove_dir_all, so pre-existing content can never be lost.
            let _ = fs::remove_dir(&self.workspace_dir);
        }
    }
}

pub(crate) fn write_manifest_bytes(path: &Path, manifest: &WorkspaceManifest) -> Result<(), Fail> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| Fail::refused(format!("cannot encode workspace manifest: {e}")))?;
    fs::write(path, format!("{json}\n"))
        .map_err(|e| Fail::refused(format!("cannot write {}: {e}", path.display())))
}

fn add_branch_worktree(
    git: &mut GitRun<'_>,
    repo: &str,
    branch: &str,
    target: &Path,
    base: &str,
    what: &str,
) -> Result<(), Fail> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| Fail::refused(format!("cannot create {}: {e}", parent.display())))?;
    }
    let target_s = target.to_string_lossy().into_owned();
    let out = git(
        &["-C", repo, "worktree", "add", "-b", branch, &target_s, base],
        repo,
    );
    if out.code != 0 {
        return Err(Fail::refused(format!(
            "{what}: git worktree add failed: {}",
            err_line(&out)
        )));
    }
    Ok(())
}

/// Materialize one member for `studio member add` and return its facts
/// plus the scoped rollback guard. `tasks` are the started, non-terminal
/// task ids whose `work/<task>` containers already exist.
pub(crate) fn materialize_added_member(
    base: &Path,
    studio: &str,
    spec: &AddedMemberSpec,
    tasks: &[String],
    git: &mut GitRun<'_>,
) -> Result<(AddedMemberFacts, AddedMemberGuard), Fail> {
    let sdir = crate::store::studio_dir(base, studio);
    let ws = workspace_dir(base, studio);
    let created_workspace_dir = !ws.exists();
    fs::create_dir_all(&ws)
        .map_err(|e| Fail::refused(format!("cannot create workspace {}: {e}", ws.display())))?;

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
    let mut guard = AddedMemberGuard {
        workspace_dir: ws.clone(),
        created_workspace_dir,
        member_dir: target.clone(),
        member_is_new_repo: new_repo,
        manifest_file: sdir.join(MANIFEST_FILE),
        manifest_before: None,
        manifest_touched: false,
        worktrees: Vec::new(),
        branches: Vec::new(),
        committed: false,
    };
    if target.exists() {
        return Err(Fail::refused(format!(
            "workspace member target already exists: {}",
            target.display()
        )));
    }

    let mut manifest = read_manifest(&sdir)?.unwrap_or_default();
    if manifest.members.iter().any(|m| m.name == name)
        || manifest.new_repos.iter().any(|n| n == &name)
    {
        return Err(Fail::refused(format!("duplicate member name '{name}'")));
    }

    let (base_sha, work_repo, manifest_member) = match spec {
        AddedMemberSpec::Member(m) => {
            if !is_git_repo_root(git, Path::new(&m.path))? {
                return Err(Fail::refused(format!(
                    "member '{}' ({}): not a git repository",
                    m.name, m.path
                )));
            }
            let common = git_common_dir(git, Path::new(&m.path), &m.name)?;
            let sha = resolve_or_fetch_member(git, m)?;
            let target_s = target.to_string_lossy().into_owned();
            let add = git(
                &[
                    "-C", &m.path, "worktree", "add", "--detach", &target_s, &sha,
                ],
                &m.path,
            );
            if add.code != 0 {
                let _ = git(&["-C", &common, "worktree", "prune"], &common);
                return Err(Fail::refused(format!(
                    "member '{}' ({}): git worktree add failed: {}",
                    m.name,
                    m.path,
                    err_line(&add)
                )));
            }
            let canon_target = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
            guard.worktrees.push((common.clone(), canon_target.clone()));
            (
                sha,
                canon_target.to_string_lossy().into_owned(),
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
            let target_s = target.to_string_lossy().into_owned();
            let sha = resolve_commit(git, &target_s, "HEAD", false).map_err(|why| {
                Fail::refused(format!(
                    "new-repo '{}': cannot resolve HEAD: {why}",
                    nr.name
                ))
            })?;
            (sha, target_s, None)
        }
    };

    if let Some(entry) = manifest_member {
        manifest.members.push(entry);
    } else {
        manifest.new_repos.push(name.clone());
    }
    guard.manifest_before = match fs::read(&guard.manifest_file) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(Fail::refused(format!(
                "cannot read {}: {e}",
                guard.manifest_file.display()
            )));
        }
    };
    guard.manifest_touched = true;
    write_manifest_bytes(&guard.manifest_file, &manifest)?;

    let integration = sdir.join("work").join("integration").join(&name);
    let integration_branch = format!("backlot/{studio}/integration");
    add_branch_worktree(
        git,
        &work_repo,
        &integration_branch,
        &integration,
        "HEAD",
        &format!("member '{name}' integration"),
    )?;
    let canon_integration = fs::canonicalize(&integration).unwrap_or_else(|_| integration.clone());
    guard.worktrees.push((work_repo.clone(), canon_integration));
    guard
        .branches
        .push((work_repo.clone(), integration_branch.clone()));

    for task in tasks {
        let target_task = sdir.join("work").join(task).join(&name);
        let branch_name = format!("backlot/{studio}/{task}");
        add_branch_worktree(
            git,
            &work_repo,
            &branch_name,
            &target_task,
            &integration_branch,
            &format!("member '{name}' task '{task}'"),
        )?;
        let canon_task = fs::canonicalize(&target_task).unwrap_or_else(|_| target_task.clone());
        guard.worktrees.push((work_repo.clone(), canon_task));
        guard.branches.push((work_repo.clone(), branch_name));
    }

    let path = fs::canonicalize(&target)
        .unwrap_or_else(|_| target.clone())
        .to_string_lossy()
        .into_owned();
    let facts = AddedMemberFacts {
        name,
        path,
        source,
        git_ref,
        base_sha,
        new_repo,
    };
    Ok((facts, guard))
}
