//! Specifications for multi-repository and new-repository studio workspaces.

use serde::{Deserialize, Serialize};

/// An existing git repository joined into a studio's workspace directory
/// as a detached worktree at `<studio>/workspace/<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberSpec {
    pub name: String,
    pub path: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

impl MemberSpec {
    /// Target commit-ish requested for this member (`HEAD` when omitted).
    #[must_use]
    pub fn effective_ref(&self) -> &str {
        self.git_ref.as_deref().unwrap_or("HEAD")
    }
}

/// Default initial branch name for `--new-repo`.
pub const DEFAULT_NEW_REPO_BRANCH: &str = "main";

/// Default branch helper for serde.
#[must_use]
pub fn default_new_repo_branch() -> String {
    DEFAULT_NEW_REPO_BRANCH.to_string()
}

fn is_default_branch(branch: &str) -> bool {
    branch == DEFAULT_NEW_REPO_BRANCH
}

/// A fresh repository initialized with an empty commit under
/// `<studio>/workspace/<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRepoSpec {
    pub name: String,
    #[serde(
        default = "default_new_repo_branch",
        skip_serializing_if = "is_default_branch"
    )]
    pub branch: String,
}
