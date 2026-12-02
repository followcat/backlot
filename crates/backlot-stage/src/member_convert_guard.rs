//! Reverse-order rollback for single-repository-to-workspace conversion.
//! Every step is best-effort after the apply error has already been chosen;
//! nothing here deletes a pre-existing branch or source checkout.

use std::fs;
use std::path::{Path, PathBuf};

use crate::gitcmd::real_git;

#[derive(Debug)]
pub(crate) enum IntegrationRollback {
    None,
    Moved {
        repo: String,
        original: PathBuf,
        staging: PathBuf,
        target: PathBuf,
    },
    Reattached {
        repo: String,
        original: PathBuf,
        target: PathBuf,
        branch: String,
    },
    Fresh,
}

#[derive(Debug)]
pub(crate) struct ConversionGuard {
    pub workspace_dir: PathBuf,
    pub manifest_file: PathBuf,
    pub worktrees: Vec<(String, PathBuf)>,
    pub branches: Vec<(String, String)>,
    pub new_repo_dir: Option<PathBuf>,
    pub integration: IntegrationRollback,
    pub integration_container: PathBuf,
    pub pruned_tasks: Vec<(String, PathBuf, String)>,
    pub(crate) committed: bool,
}

impl ConversionGuard {
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }

    /// Move a linked worktree with git, so both its `.git` file and the
    /// administrative `gitdir` back-pointer follow it. A plain rename plus
    /// `worktree repair` is only the fallback when git refuses the move.
    fn move_worktree(repo: &str, from: &Path, to: &Path) {
        let (f, t) = (
            from.to_string_lossy().into_owned(),
            to.to_string_lossy().into_owned(),
        );
        let moved = real_git(&["-C", repo, "worktree", "move", &f, &t], repo).code == 0;
        if !moved && fs::rename(from, to).is_ok() {
            let _ = real_git(&["-C", repo, "worktree", "repair", &t], repo);
        }
    }

    /// Runs only after the added worktrees are gone, so `original` (now
    /// the member container `work/integration`) is empty again and can be
    /// replaced by the moved-back integration worktree.
    fn restore_moved(repo: &str, original: &Path, staging: &Path, target: &Path) {
        if target.exists() {
            Self::move_worktree(repo, target, staging);
        }
        let _ = fs::remove_dir(original);
        if staging.exists() {
            Self::move_worktree(repo, staging, original);
        }
    }

    fn restore_reattached(
        repo: &str,
        original: &Path,
        target: &Path,
        branch: &str,
        container: &Path,
    ) {
        let t = target.to_string_lossy().into_owned();
        let _ = real_git(&["-C", repo, "worktree", "remove", "--force", &t], repo);
        let _ = fs::remove_dir(container);
        if let Some(parent) = original.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let orig = original.to_string_lossy().into_owned();
        let _ = real_git(&["-C", repo, "worktree", "add", &orig, branch], repo);
    }
}

impl Drop for ConversionGuard {
    /// Undo in the reverse order of apply: the manifest, then everything
    /// the command added (the new member's integration worktree lives
    /// inside `work/integration`, so it must go before that container can
    /// turn back into the original integration worktree), then the moved
    /// integration worktree, then the pruned task worktrees.
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let _ = fs::remove_file(&self.manifest_file);
        for (repo, wt) in self.worktrees.iter().rev() {
            let w = wt.to_string_lossy().into_owned();
            let _ = real_git(&["-C", repo, "worktree", "remove", "--force", &w], repo);
            let _ = real_git(&["-C", repo, "worktree", "prune"], repo);
        }
        for (repo, branch) in self.branches.iter().rev() {
            let _ = real_git(&["-C", repo, "branch", "-D", branch], repo);
        }
        match &self.integration {
            IntegrationRollback::Moved {
                repo,
                original,
                staging,
                target,
            } => Self::restore_moved(repo, original, staging, target),
            IntegrationRollback::Reattached {
                repo,
                original,
                target,
                branch,
            } => Self::restore_reattached(
                repo,
                original,
                target,
                branch,
                &self.integration_container,
            ),
            IntegrationRollback::Fresh | IntegrationRollback::None => {
                let _ = fs::remove_dir(&self.integration_container);
            }
        }
        for (repo, path, branch) in self.pruned_tasks.iter().rev() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let p = path.to_string_lossy().into_owned();
            let _ = real_git(&["-C", repo, "worktree", "add", &p, branch], repo);
        }
        if let Some(dir) = &self.new_repo_dir {
            let _ = fs::remove_dir_all(dir);
        }
        // Only an empty directory is removed; pre-existing content can never
        // be lost because conversion refuses a pre-existing workspace path.
        let _ = fs::remove_dir(&self.workspace_dir);
    }
}
