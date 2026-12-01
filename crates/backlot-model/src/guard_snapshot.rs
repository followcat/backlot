//! Pure policy snapshot written to a machine studio's base (`guard.json`)
//! so `backlot guard` on that machine can enforce studio policy locally and
//! fail closed when absent or malformed — without a local ledger, tokens,
//! credentials or message bodies.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::permit::{PermitKind, PermitScope};
use crate::push_policy::PushPolicy;
use crate::state::{StudioState, TaskStatus, actor_task};

/// Current on-disk snapshot format version. Unknown schemas fail closed.
pub const GUARD_SNAPSHOT_SCHEMA: u32 = 1;

/// One active `PermitKind::Path` entry included in [`GuardSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardPathPermit {
    pub scope: PermitScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub path: String,
}

/// One active `PermitKind::Remote` entry included in [`GuardSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GuardRemotePermit {
    pub role: String,
    pub host: String,
}

/// Minimal policy snapshot a machine guard needs to build `StudioGuardInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardSnapshot {
    pub schema: u32,
    pub seq: u64,
    pub studio: String,
    #[serde(default, skip_serializing_if = "PushPolicy::is_default")]
    pub push: PushPolicy,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_dir: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_git: bool,
    /// Roles whose active `ActorIdentity::permission_profile` is `"readonly"`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub readonly_roles: BTreeSet<String>,
    /// Task IDs whose kind is `"audit"` or whose latest cast is `"readonly"`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub audit_tasks: BTreeSet<String>,
    /// Task IDs currently `pending_supervision` (integration blocked until audit completes).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pending_supervision_tasks: BTreeSet<String>,
    /// Task ID → active candidate name (used for `permit::role_key`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub task_candidates: BTreeMap<String, String>,
    /// Active `PermitKind::Path` grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_permits: Vec<GuardPathPermit>,
    /// Active `PermitKind::Remote` grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_permits: Vec<GuardRemotePermit>,
}

impl GuardSnapshot {
    /// Build a snapshot from a studio's reduced hub state.
    ///
    /// Returns `None` if `state.studio` is not present yet.
    pub fn from_state(studio: &str, state: &StudioState) -> Option<Self> {
        let cfg = state.studio.as_ref()?;
        let worker_dir = cfg.worker_dir.clone();
        let repo_root = if cfg.machine.is_some() {
            if cfg.no_git {
                (!cfg.repo.is_empty()).then(|| cfg.repo.clone())
            } else {
                worker_dir
                    .as_deref()
                    .map(|w| format!("{}/repo", w.trim_end_matches('/')))
            }
        } else {
            (!cfg.repo.is_empty()).then(|| cfg.repo.clone())
        };

        let mut candidate_roles: BTreeSet<String> =
            ["producer", "director", "writer", "supervisor"]
                .into_iter()
                .map(String::from)
                .collect();
        candidate_roles.extend(state.roles.keys().cloned());
        for (task_id, task) in &state.tasks {
            for idx in 1..=task.casts.len() {
                candidate_roles.insert(format!("actor-{task_id}-c{idx}"));
            }
        }
        for recast in &state.recasts {
            candidate_roles.insert(recast.role.clone());
        }

        let readonly_roles = candidate_roles
            .into_iter()
            .filter(|role| {
                state
                    .role_actor(role)
                    .is_some_and(|a| a.permission_profile == "readonly")
            })
            .collect();

        let audit_tasks = state
            .tasks
            .iter()
            .filter(|(_, t)| t.is_readonly_or_audit())
            .map(|(id, _)| id.clone())
            .collect();

        let pending_supervision_tasks = state
            .tasks
            .iter()
            .filter(|(_, t)| t.status == TaskStatus::PendingSupervision)
            .map(|(id, _)| id.clone())
            .collect();

        let task_candidates = state
            .tasks
            .iter()
            .filter_map(|(id, t)| {
                t.cast
                    .as_ref()
                    .filter(|c| !c.candidate.is_empty())
                    .map(|c| (id.clone(), c.candidate.clone()))
            })
            .collect();

        let path_permits = state
            .permits
            .values()
            .filter(|p| p.kind == PermitKind::Path)
            .map(|p| GuardPathPermit {
                scope: p.scope,
                role: p.role.clone(),
                path: p.rule.clone(),
            })
            .collect();

        let mut remote_permits: Vec<GuardRemotePermit> = state
            .permits
            .values()
            .filter(|p| p.kind == PermitKind::Remote && p.scope == PermitScope::Role)
            .filter_map(|p| {
                p.role
                    .as_ref()
                    .filter(|r| !r.is_empty() && !p.rule.is_empty())
                    .map(|role| GuardRemotePermit {
                        role: role.clone(),
                        host: p.rule.clone(),
                    })
            })
            .collect();
        remote_permits.sort();
        remote_permits.dedup();

        Some(Self {
            schema: GUARD_SNAPSHOT_SCHEMA,
            seq: state.last_seq,
            studio: studio.to_string(),
            push: cfg.push.clone(),
            members: cfg.members.clone(),
            repo_root,
            worker_dir,
            no_git: cfg.no_git,
            readonly_roles,
            audit_tasks,
            pending_supervision_tasks,
            task_candidates,
            path_permits,
            remote_permits,
        })
    }

    /// True if every policy-bearing input matches `other`, ignoring `seq`.
    pub fn inputs_eq(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.studio == other.studio
            && self.push == other.push
            && self.members == other.members
            && self.repo_root == other.repo_root
            && self.worker_dir == other.worker_dir
            && self.no_git == other.no_git
            && self.readonly_roles == other.readonly_roles
            && self.audit_tasks == other.audit_tasks
            && self.pending_supervision_tasks == other.pending_supervision_tasks
            && self.task_candidates == other.task_candidates
            && self.path_permits == other.path_permits
            && self.remote_permits == other.remote_permits
    }

    /// Validate schema, studio identity and ledger `seq`.
    pub fn validate(&self, expected_studio: Option<&str>) -> Result<(), String> {
        if self.schema != GUARD_SNAPSHOT_SCHEMA {
            return Err(format!(
                "unsupported guard snapshot schema {} (expected {GUARD_SNAPSHOT_SCHEMA})",
                self.schema
            ));
        }
        if self.studio.trim().is_empty() {
            return Err("guard snapshot has an empty studio id".into());
        }
        if let Some(want) = expected_studio
            && self.studio != want
        {
            return Err(format!(
                "guard snapshot studio '{}' does not match '{want}'",
                self.studio
            ));
        }
        if self.seq == 0 {
            return Err("guard snapshot has invalid seq 0".into());
        }
        if self
            .remote_permits
            .iter()
            .any(|p| p.role.trim().is_empty() || p.host.trim().is_empty())
        {
            return Err("guard snapshot has invalid remote permit entry".into());
        }
        Ok(())
    }

    /// Whether `role` has `permission_profile == "readonly"`.
    pub fn is_readonly(&self, role: &str) -> bool {
        self.readonly_roles.contains(role)
    }

    /// Compute the machine work area for `role` identically to `workareas::role_dir`.
    pub fn work_area_for(&self, role: &str) -> Option<String> {
        if self.no_git {
            return self.repo_root.clone();
        }
        if role == "director" {
            return self
                .worker_dir
                .as_deref()
                .map(|w| format!("{}/work/integration", w.trim_end_matches('/')));
        }
        if let Some(task) = actor_task(role) {
            return self
                .worker_dir
                .as_deref()
                .map(|w| format!("{}/work/{task}", w.trim_end_matches('/')));
        }
        self.repo_root.clone()
    }

    /// Resolve granted path roots reaching `role` (via candidate key or role name).
    pub fn permit_roots_for(&self, role: &str) -> Vec<String> {
        let key = if let Some(task) = actor_task(role) {
            self.task_candidates
                .get(task)
                .map(String::as_str)
                .unwrap_or(role)
        } else {
            role
        };
        self.path_permits
            .iter()
            .filter(|p| p.scope == PermitScope::Studio || p.role.as_deref() == Some(key))
            .map(|p| p.path.clone())
            .collect()
    }

    /// Resolve `role` to its canonical grant key (`None` if undetermined or invalid).
    pub fn remote_role_key(&self, role: &str) -> Option<String> {
        if crate::roles::is_fixed(role) || role == "hollywood" {
            return Some(role.to_string());
        }
        let task = actor_task(role)?;
        self.task_candidates
            .get(task)
            .filter(|c| !c.is_empty())
            .cloned()
    }

    /// Resolve granted normalized remote hosts for `role_key`.
    pub fn remote_hosts_for(&self, role_key: &str) -> BTreeSet<String> {
        self.remote_permits
            .iter()
            .filter(|p| p.role == role_key)
            .map(|p| p.host.clone())
            .collect()
    }
}
