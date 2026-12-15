//! Pure policy snapshot written to a machine studio's base (`guard.json`)
//! so `backlot guard` on that machine can enforce studio policy locally and
//! fail closed when absent or malformed — without a local ledger, tokens,
//! credentials or message bodies.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::permit::{PermitKind, PermitRecord, PermitScope};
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

/// One active `PermitKind::Shell` entry included in [`GuardSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GuardShellPermit {
    pub id: String,
    pub scope: PermitScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub rule: String,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub outward: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub retry_after_fix: bool,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub evidence_run: bool,
    #[serde(default, skip_serializing_if = "crate::permit::is_zero_u32")]
    pub uses_consumed: u32,
}

impl GuardShellPermit {
    /// Materialize this snapshot entry as a [`PermitRecord`] for guard evaluation.
    pub fn to_permit_record(&self) -> PermitRecord {
        PermitRecord {
            id: self.id.clone(),
            scope: self.scope,
            role: self.role.clone(),
            kind: PermitKind::Shell,
            rule: self.rule.clone(),
            outward: self.outward,
            from: 0,
            runner: String::new(),
            seq: 0,
            ts_ms: 0,
            max_uses: self.max_uses,
            retry_after_fix: self.retry_after_fix,
            evidence_run: self.evidence_run,
            uses_consumed: self.uses_consumed,
        }
    }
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
    /// Active `PermitKind::Shell` grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell_permits: Vec<GuardShellPermit>,
    /// Effective runner name keyed by resolved role (`producer`, `director`,
    /// `writer`, `supervisor`, or cast `actor-<task>-c<n>`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub role_runners: BTreeMap<String, String>,
    /// Single-line non-empty trimmed `run` commands from `cfg.checks`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_checks: Vec<String>,
    /// Studio opt-in for verification hooks to auto-allow safe commands.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub verify_auto_allow: bool,
    /// Declared external directories allowed for read-only access only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readonly_roots: Vec<String>,
    /// Repo-relative globs protected against agent deletion/overwrite.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_paths: Vec<String>,
}

impl GuardSnapshot {
    /// Extract trimmed, non-empty single-line `run` commands from declared checks.
    pub fn declared_checks_from(checks: &[crate::event::CheckDecl]) -> Vec<String> {
        checks
            .iter()
            .filter(|c| !c.run.contains(['\n', '\r']))
            .filter_map(|c| {
                let trimmed = c.run.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
            .collect()
    }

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

        let mut readonly_roles = BTreeSet::new();
        let mut role_runners = BTreeMap::new();
        for role in &candidate_roles {
            if let Some(a) = state.role_actor(role) {
                if a.permission_profile == "readonly" {
                    readonly_roles.insert(role.clone());
                }
                if role != crate::hollywood::HOLLYWOOD && !a.runner.trim().is_empty() {
                    role_runners.insert(role.clone(), a.runner);
                }
            }
        }

        let declared_checks = Self::declared_checks_from(&cfg.checks);

        let (mut audit_tasks, mut pending_supervision_tasks, mut task_candidates) =
            (BTreeSet::new(), BTreeSet::new(), BTreeMap::new());
        for (id, t) in &state.tasks {
            if t.is_readonly_or_audit() {
                audit_tasks.insert(id.clone());
            }
            if t.status == TaskStatus::PendingSupervision {
                pending_supervision_tasks.insert(id.clone());
            }
            if let Some(c) = t.cast.as_ref().filter(|c| !c.candidate.is_empty()) {
                task_candidates.insert(id.clone(), c.candidate.clone());
            }
        }

        let (mut path_permits, mut remote_permits, mut shell_permits) =
            (Vec::new(), Vec::new(), Vec::new());
        for p in state.permits.values() {
            if p.is_exhausted() {
                continue;
            }
            match p.kind {
                PermitKind::Path => path_permits.push(GuardPathPermit {
                    scope: p.scope,
                    role: p.role.clone(),
                    path: p.rule.clone(),
                }),
                PermitKind::Remote if p.scope == PermitScope::Role => {
                    if let Some(role) = p
                        .role
                        .as_ref()
                        .filter(|r| !r.is_empty() && !p.rule.is_empty())
                    {
                        remote_permits.push(GuardRemotePermit {
                            role: role.clone(),
                            host: p.rule.clone(),
                        });
                    }
                }
                PermitKind::Shell
                    if !p.id.trim().is_empty()
                        && !p.rule.trim().is_empty()
                        && (p.scope == PermitScope::Studio
                            || p.role.as_deref().is_some_and(|r| !r.trim().is_empty())) =>
                {
                    shell_permits.push(GuardShellPermit {
                        id: p.id.clone(),
                        scope: p.scope,
                        role: p.role.clone(),
                        rule: p.rule.clone(),
                        outward: p.outward,
                        max_uses: p.max_uses,
                        retry_after_fix: p.retry_after_fix,
                        evidence_run: p.evidence_run,
                        uses_consumed: p.uses_consumed,
                    });
                }
                _ => {}
            }
        }
        remote_permits.sort();
        remote_permits.dedup();
        shell_permits.sort();
        shell_permits.dedup();

        let mut protected_set: BTreeSet<String> = cfg.protected_paths.iter().cloned().collect();
        for t in state.tasks.values() {
            if !t.status.is_terminal() {
                protected_set.extend(t.protect_paths.iter().cloned());
            }
        }
        let protected_paths: Vec<String> = protected_set.into_iter().collect();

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
            shell_permits,
            role_runners,
            declared_checks,
            verify_auto_allow: cfg.verify_auto_allow,
            readonly_roots: cfg.readonly_roots.clone(),
            protected_paths,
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
            && self.shell_permits == other.shell_permits
            && self.role_runners == other.role_runners
            && self.declared_checks == other.declared_checks
            && self.verify_auto_allow == other.verify_auto_allow
            && self.readonly_roots == other.readonly_roots
            && self.protected_paths == other.protected_paths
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
        if self.shell_permits.iter().any(|p| {
            p.id.trim().is_empty()
                || p.rule.trim().is_empty()
                || (p.scope == PermitScope::Role
                    && p.role.as_deref().is_none_or(|r| r.trim().is_empty()))
        }) {
            return Err("guard snapshot has invalid shell permit entry".into());
        }
        if let Err(e) = crate::cast::validate_readonly_roots(&self.readonly_roots) {
            return Err(format!("guard snapshot has invalid readonly_roots: {e}"));
        }
        if let Err(e) = crate::protected_paths::validate_protected_paths(&self.protected_paths) {
            return Err(format!("guard snapshot has invalid protected_paths: {e}"));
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

    fn role_key_for<'a>(&'a self, role: &'a str) -> &'a str {
        if let Some(task) = actor_task(role) {
            self.task_candidates
                .get(task)
                .map(String::as_str)
                .unwrap_or(role)
        } else {
            role
        }
    }

    /// Resolve granted path roots reaching `role` (via candidate key or role name).
    pub fn permit_roots_for(&self, role: &str) -> Vec<String> {
        let key = self.role_key_for(role);
        self.path_permits
            .iter()
            .filter(|p| p.scope == PermitScope::Studio || p.role.as_deref() == Some(key))
            .map(|p| p.path.clone())
            .collect()
    }

    /// Resolve granted shell permits reaching `role` (via candidate key, fixed role, or studio scope).
    pub fn shell_permits_for(&self, role: &str) -> Vec<PermitRecord> {
        if role.trim().is_empty() {
            return Vec::new();
        }
        let key = self.role_key_for(role);
        self.shell_permits
            .iter()
            .filter(|p| {
                p.scope == PermitScope::Studio
                    || (p.scope == PermitScope::Role && p.role.as_deref() == Some(key))
            })
            .map(GuardShellPermit::to_permit_record)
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
