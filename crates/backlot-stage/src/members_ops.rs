//! Materialization, rollback, manifest tracking, and deletion cleanup
//! for `--member` and `--new-repo` studio workspaces.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::members::{MemberSpec, NewRepoSpec};
use serde::{Deserialize, Serialize};

use crate::cli::Fail;
use crate::gitcmd::{GitRun, real_git};
use crate::members::{
    check_target_absent, git_common_dir, is_git_repo_root, list_remotes, resolve_commit,
    split_configured_remote, validate_specs, workspace_dir,
};
use crate::prune::Step;
use crate::workareas::{err_line, remove_worktree};

pub(crate) const MANIFEST_FILE: &str = "workspace.json";

/// Persisted record of materialized workspace members so `studio delete`
/// can safely remove/prune linked worktrees without touching source
/// checkouts and `restore` does not choke on already-removed trees.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct WorkspaceManifest {
    #[serde(default)]
    pub members: Vec<MaterializedMember>,
    #[serde(default)]
    pub new_repos: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MaterializedMember {
    pub name: String,
    pub source_repo: String,
    /// The checkout the member was bound from, when it differs from the
    /// common git dir. Repo-note lookup reads the notes there, never in
    /// the materialized linked worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default)]
    pub removed: bool,
}

/// Drop guard that rolls back every worktree, generated repo, manifest,
/// and newly created directory if studio creation fails before commit.
pub(crate) struct MaterializedWorkspace {
    sdir: PathBuf,
    workspace_dir: PathBuf,
    manifest_file: Option<PathBuf>,
    created_sdir: bool,
    added_worktrees: Vec<(String, PathBuf)>,
    committed: bool,
}

impl MaterializedWorkspace {
    /// Mark creation committed after the studio ledger event succeeded.
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for MaterializedWorkspace {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        for (common_dir, wt) in self.added_worktrees.iter().rev() {
            let wt_str = wt.to_string_lossy().into_owned();
            let _ = real_git(
                &["-C", common_dir, "worktree", "remove", "--force", &wt_str],
                common_dir,
            );
            let _ = real_git(&["-C", common_dir, "worktree", "prune"], common_dir);
        }
        let _ = fs::remove_dir_all(&self.workspace_dir);
        if let Some(m) = &self.manifest_file {
            let _ = fs::remove_file(m);
        }
        if self.created_sdir {
            let _ = fs::remove_dir_all(&self.sdir);
        }
    }
}

/// Materialize all `--member` detached worktrees and `--new-repo` directories
/// inside `<base>/studios/<studio>/workspace/` with full rollback on error.
pub(crate) fn materialize(
    base: &Path,
    studio: &str,
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
    git: &mut GitRun<'_>,
) -> Result<MaterializedWorkspace, Fail> {
    validate_specs(git, members, new_repos)?;
    check_target_absent(base, studio)?;

    let mut common_dirs = Vec::with_capacity(members.len());
    for m in members {
        if !is_git_repo_root(git, Path::new(&m.path))? {
            return Err(Fail::refused(format!(
                "member '{}' ({}): not a git repository",
                m.name, m.path
            )));
        }
        let remotes = list_remotes(git, &m.path);
        let ref_spec = m.effective_ref();
        if split_configured_remote(&remotes, ref_spec).is_none()
            && let Err(why) = resolve_commit(git, &m.path, ref_spec, false)
        {
            return Err(Fail::refused(format!(
                "member '{}' ({}): cannot resolve '{}': {why}",
                m.name, m.path, ref_spec
            )));
        }
        common_dirs.push(git_common_dir(git, Path::new(&m.path), &m.name)?);
    }

    let sdir = crate::store::studio_dir(base, studio);
    let created_sdir = !sdir.exists();
    let ws = workspace_dir(base, studio);
    fs::create_dir_all(&ws)
        .map_err(|e| Fail::refused(format!("cannot create workspace {}: {e}", ws.display())))?;
    let mut guard = MaterializedWorkspace {
        sdir: sdir.clone(),
        workspace_dir: ws.clone(),
        manifest_file: None,
        created_sdir,
        added_worktrees: Vec::new(),
        committed: false,
    };

    let mut manifest = WorkspaceManifest::default();
    for (m, common_dir) in members.iter().zip(common_dirs) {
        let sha = resolve_or_fetch_member(git, m)?;
        let target = ws.join(&m.name);
        let target_str = target.to_string_lossy().into_owned();
        let add = git(
            &[
                "-C",
                &m.path,
                "worktree",
                "add",
                "--detach",
                &target_str,
                &sha,
            ],
            &m.path,
        );
        if add.code != 0 {
            let _ = git(&["-C", &common_dir, "worktree", "prune"], &common_dir);
            return Err(Fail::refused(format!(
                "member '{}' ({}): git worktree add failed: {}",
                m.name,
                m.path,
                err_line(&add)
            )));
        }
        let canon_target = fs::canonicalize(&target).unwrap_or(target);
        guard
            .added_worktrees
            .push((common_dir.clone(), canon_target));
        manifest.members.push(MaterializedMember {
            name: m.name.clone(),
            source_repo: common_dir,
            source_path: Some(m.path.clone()),
            removed: false,
        });
    }

    for nr in new_repos {
        init_new_repo(git, &ws, &nr.name, &nr.branch)?;
        manifest.new_repos.push(nr.name.clone());
    }

    let mf = sdir.join(MANIFEST_FILE);
    write_manifest(&mf, &manifest)?;
    guard.manifest_file = Some(mf);
    Ok(guard)
}

pub(crate) fn resolve_or_fetch_member(
    git: &mut GitRun<'_>,
    m: &MemberSpec,
) -> Result<String, Fail> {
    let remotes = list_remotes(git, &m.path);
    let ref_spec = m.effective_ref();
    if let Some((remote, branch)) = split_configured_remote(&remotes, ref_spec) {
        let fetch = git(&["-C", &m.path, "fetch", remote, branch], &m.path);
        if fetch.code != 0 {
            return Err(Fail::refused(format!(
                "member '{}' ({}): git fetch {} {} failed: {}",
                m.name,
                m.path,
                remote,
                branch,
                err_line(&fetch)
            )));
        }
        return resolve_commit(git, &m.path, ref_spec, false)
            .or_else(|e| resolve_commit(git, &m.path, "FETCH_HEAD", false).map_err(|_| e))
            .map_err(|why| {
                Fail::refused(format!(
                    "member '{}' ({}): cannot resolve '{}': {why}",
                    m.name, m.path, ref_spec
                ))
            });
    }
    resolve_commit(git, &m.path, ref_spec, false).map_err(|why| {
        Fail::refused(format!(
            "member '{}' ({}): cannot resolve '{}': {why}",
            m.name, m.path, ref_spec
        ))
    })
}

pub(crate) fn init_new_repo(
    git: &mut GitRun<'_>,
    ws: &Path,
    name: &str,
    branch: &str,
) -> Result<(), Fail> {
    let target = ws.join(name);
    fs::create_dir_all(&target).map_err(|e| {
        Fail::refused(format!(
            "new-repo '{name}': cannot create {}: {e}",
            target.display()
        ))
    })?;
    let tstr = target.to_string_lossy().into_owned();
    let init = git(&["-C", &tstr, "init", "-b", branch], &tstr);
    if init.code != 0 {
        return Err(Fail::refused(format!(
            "new-repo '{name}': git init -b {branch} failed: {}",
            err_line(&init)
        )));
    }
    let argv = crate::paths::initial_commit_args(&target);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let commit = git(&refs, &tstr);
    if commit.code != 0 {
        return Err(Fail::refused(format!(
            "new-repo '{name}': initial commit failed: {}",
            err_line(&commit)
        )));
    }
    Ok(())
}

pub(crate) fn read_manifest(sdir: &Path) -> Result<Option<WorkspaceManifest>, Fail> {
    let path = sdir.join(MANIFEST_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let body = fs::read_to_string(&path)
        .map_err(|e| Fail::refused(format!("cannot read {}: {e}", path.display())))?;
    let m: WorkspaceManifest = serde_json::from_str(&body)
        .map_err(|e| Fail::refused(format!("corrupt {}: {e}", path.display())))?;
    Ok(Some(m))
}

fn write_manifest(path: &Path, manifest: &WorkspaceManifest) -> Result<(), Fail> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| Fail::refused(format!("cannot encode workspace manifest: {e}")))?;
    fs::write(path, format!("{json}\n"))
        .map_err(|e| Fail::refused(format!("cannot write {}: {e}", path.display())))
}

/// True when `member_path` is a workspace member whose linked worktree was
/// already cleanly removed during a previous `studio delete` (prior to restore).
pub(crate) fn was_cleanly_removed(
    manifest: Option<&WorkspaceManifest>,
    sdir: &Path,
    member_path: &str,
) -> bool {
    let Some(m) = manifest else {
        return false;
    };
    let ws = sdir.join("workspace");
    let canon_ws = fs::canonicalize(&ws).ok();
    m.members.iter().any(|entry| {
        if !entry.removed {
            return false;
        }
        let expected = ws.join(&entry.name);
        if expected.exists() {
            return false;
        }
        let rel_suffix = Path::new("workspace").join(&entry.name);
        Path::new(member_path) == expected
            || canon_ws
                .as_ref()
                .is_some_and(|c| Path::new(member_path) == c.join(&entry.name))
            || Path::new(member_path).ends_with(&rel_suffix)
    })
}

/// Clean up materialized `--member` linked worktrees inside `<sdir>/workspace/`
/// during `studio delete`. Dirty worktrees block archive unless `--force`.
pub(crate) fn delete_workspace_members(
    git: &mut GitRun<'_>,
    sdir: &Path,
    dry_run: bool,
    force: bool,
) -> Result<Vec<Step>, Fail> {
    let Some(mut manifest) = read_manifest(sdir)? else {
        return Ok(Vec::new());
    };
    let ws = sdir.join("workspace");
    let mut steps = Vec::new();
    let mut changed = false;

    for entry in &mut manifest.members {
        let label = format!("workspace/{}", entry.name);
        let wt = ws.join(&entry.name);
        if entry.removed && !wt.exists() {
            continue;
        }
        if !wt.exists() {
            if !dry_run && Path::new(&entry.source_repo).exists() {
                let _ = git(
                    &["-C", &entry.source_repo, "worktree", "prune"],
                    &entry.source_repo,
                );
                entry.removed = true;
                changed = true;
            }
            steps.push(Step::PrunedWorktree(label));
            continue;
        }
        let wt_canon = fs::canonicalize(&wt).unwrap_or_else(|_| wt.clone());
        let wt_str = wt_canon.to_string_lossy().into_owned();
        let status = git(&["-C", &wt_str, "status", "--porcelain"], &wt_str);
        if status.code != 0 {
            steps.push(Step::KeptWorktree(
                label,
                format!("git status failed: {}", err_line(&status)),
            ));
            continue;
        }
        let dirty = !status.stdout.trim().is_empty();
        if dirty && !force {
            steps.push(Step::KeptWorktree(label, "uncommitted changes".into()));
            continue;
        }
        if dry_run {
            steps.push(Step::RemovedWorktree(label));
            continue;
        }
        if !Path::new(&entry.source_repo).exists() {
            steps.push(Step::KeptRepo(
                label,
                format!("missing source repo {}", entry.source_repo),
            ));
            continue;
        }
        let out = remove_worktree(git, &entry.source_repo, &wt_str, dirty);
        if out.code != 0 {
            steps.push(Step::KeptWorktree(label, err_line(&out)));
            continue;
        }
        let _ = git(
            &["-C", &entry.source_repo, "worktree", "prune"],
            &entry.source_repo,
        );
        entry.removed = true;
        changed = true;
        steps.push(Step::RemovedWorktree(label));
    }

    if !dry_run && changed {
        write_manifest(&sdir.join(MANIFEST_FILE), &manifest)?;
        if manifest.new_repos.is_empty()
            && ws.is_dir()
            && fs::read_dir(&ws)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false)
        {
            let _ = fs::remove_dir(&ws);
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitcmd::GitOut;
    use crate::test_support::TestDir;

    fn out(code: i32, stdout: &str, stderr: &str) -> GitOut {
        GitOut {
            code,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn setup_member_manifest(prefix: &str) -> (TestDir, PathBuf) {
        let dir = TestDir::new(prefix);
        let sdir = dir.join("s");
        let wt = sdir.join("workspace/web");
        let src = dir.join("src.git");
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(&src).unwrap();
        let manifest = WorkspaceManifest {
            members: vec![MaterializedMember {
                name: "web".into(),
                source_repo: src.to_string_lossy().into_owned(),
                source_path: None,
                removed: false,
            }],
            new_repos: Vec::new(),
        };
        write_manifest(&sdir.join(MANIFEST_FILE), &manifest).unwrap();
        (dir, sdir)
    }

    #[test]
    fn clean_member_submodule_refusal_retries_once_with_force() {
        let (_dir, sdir) = setup_member_manifest("backlot-mem-sub");

        let mut calls = Vec::new();
        let mut git = |argv: &[&str], _cwd: &str| {
            let joined = argv.join(" ");
            calls.push(joined.clone());
            if joined.contains("status --porcelain") {
                return out(0, "", "");
            }
            if joined.contains("worktree remove") {
                return if argv.contains(&"--force") {
                    out(0, "", "")
                } else {
                    out(
                        128,
                        "",
                        "fatal: working trees containing submodules cannot be moved or removed\n",
                    )
                };
            }
            out(0, "", "")
        };

        let steps = delete_workspace_members(&mut git, &sdir, false, false).unwrap();
        assert_eq!(steps, vec![Step::RemovedWorktree("workspace/web".into())]);
        let removes: Vec<&str> = calls
            .iter()
            .map(String::as_str)
            .filter(|c| c.contains("worktree remove"))
            .collect();
        assert_eq!(removes.len(), 2, "{removes:?}");
        assert!(!removes[0].contains("--force"), "{removes:?}");
        assert!(
            removes[1].contains("worktree remove --force"),
            "{removes:?}"
        );
        assert!(
            calls.iter().any(|c| c.contains("worktree prune")),
            "{calls:?}"
        );
        let updated = read_manifest(&sdir).unwrap().unwrap();
        assert!(updated.members[0].removed);
    }

    #[test]
    fn clean_member_non_submodule_refusal_does_not_retry_with_force() {
        let (_dir, sdir) = setup_member_manifest("backlot-mem-err");

        let mut calls = Vec::new();
        let mut git = |argv: &[&str], _cwd: &str| {
            let joined = argv.join(" ");
            calls.push(joined.clone());
            if joined.contains("status --porcelain") {
                return out(0, "", "");
            }
            if joined.contains("worktree remove") {
                return out(128, "", "fatal: permission denied\n");
            }
            out(0, "", "")
        };

        let steps = delete_workspace_members(&mut git, &sdir, false, false).unwrap();
        assert_eq!(
            steps,
            vec![Step::KeptWorktree(
                "workspace/web".into(),
                "fatal: permission denied".into()
            )]
        );
        let removes: Vec<&str> = calls
            .iter()
            .map(String::as_str)
            .filter(|c| c.contains("worktree remove"))
            .collect();
        assert_eq!(removes.len(), 1, "{removes:?}");
        assert!(!removes[0].contains("--force"), "{removes:?}");
        let updated = read_manifest(&sdir).unwrap().unwrap();
        assert!(!updated.members[0].removed);
    }

    #[test]
    fn clean_member_localized_refusal_retries_only_with_gitmodules() {
        let zh_err = "fatal: 不能移动或删除包含子模组的工作区\n";
        let run_case = |prefix: &str, with_gitmodules: bool| {
            let (_dir, sdir) = setup_member_manifest(prefix);
            if with_gitmodules {
                fs::write(sdir.join("workspace/web/.gitmodules"), "").unwrap();
            }
            let mut calls = Vec::new();
            let mut git = |argv: &[&str], _cwd: &str| {
                let joined = argv.join(" ");
                calls.push(joined.clone());
                if joined.contains("status --porcelain") {
                    return out(0, "", "");
                }
                if joined.contains("worktree remove") {
                    return if argv.contains(&"--force") {
                        out(0, "", "")
                    } else {
                        out(128, "", zh_err)
                    };
                }
                out(0, "", "")
            };
            let steps = delete_workspace_members(&mut git, &sdir, false, false).unwrap();
            let removes: Vec<String> = calls
                .into_iter()
                .filter(|c| c.contains("worktree remove"))
                .collect();
            (steps, removes)
        };

        let (steps, removes) = run_case("backlot-mem-zh-gm", true);
        assert_eq!(steps, vec![Step::RemovedWorktree("workspace/web".into())]);
        assert_eq!(removes.len(), 2, "{removes:?}");
        assert!(!removes[0].contains("--force"), "{removes:?}");
        assert!(
            removes[1].contains("worktree remove --force"),
            "{removes:?}"
        );

        let (steps2, removes2) = run_case("backlot-mem-zh-nogm", false);
        assert_eq!(
            steps2,
            vec![Step::KeptWorktree(
                "workspace/web".into(),
                "fatal: 不能移动或删除包含子模组的工作区".into()
            )]
        );
        assert_eq!(removes2.len(), 1, "{removes2:?}");
        assert!(!removes2[0].contains("--force"), "{removes2:?}");
    }
}
