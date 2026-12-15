//! Remembered permission grants (permits step 1): narrow shell or edit
//! rules a person explicitly allowed for one role key or for the studio.

use serde::{Deserialize, Serialize};

/// How widely a grant applies. `Studio` reaches every fixed role and
/// every actor candidate in the studio; `Role` reaches only `role`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermitScope {
    Role,
    Studio,
}

/// What a grant covers: a shell command stem, a file-edit path rule,
/// a filesystem tree a role may work in, or a remote host a role may
/// connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermitKind {
    Shell,
    Edit,
    Path,
    Remote,
}

pub fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// One active grant reduced from `permit.granted`; a `permit.revoked`
/// event removes the entry, so this map is the native writers' input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermitRecord {
    pub id: String,
    pub scope: PermitScope,
    /// The role key for `scope == role`: a fixed role, `hollywood`, or
    /// an actor candidate name. Absent on a studio grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub kind: PermitKind,
    pub rule: String,
    /// Outward actions may be remembered for a role, never a studio.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub outward: bool,
    /// The permission-prompt attention seq the grant came from.
    pub from: u64,
    pub runner: String,
    pub seq: u64,
    pub ts_ms: u64,
    /// Optional hard cap on total invocations (`--uses <N>`). `None` = unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// When true (only valid with `max_uses == Some(2)` on a role shell permit),
    /// attempt 2 requires a `harness_fault` attempt-1 record, a newer git `HEAD`,
    /// and a clean preflight pass on that new `HEAD`.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub retry_after_fix: bool,
    /// When true, each invocation must satisfy the live-evidence readiness gates
    /// (`evidence_budget_per_req`, `required_artifacts`, clean `HEAD`, preflight).
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub evidence_run: bool,
    /// Number of invocations already consumed.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub uses_consumed: u32,
}

impl PermitRecord {
    /// Whether this grant reaches `role_key`.
    pub fn reaches(&self, role_key: &str) -> bool {
        self.scope == PermitScope::Studio || self.role.as_deref() == Some(role_key)
    }

    /// Whether a counted permit has consumed all allowed invocations.
    pub fn is_exhausted(&self) -> bool {
        self.max_uses.is_some_and(|m| self.uses_consumed >= m)
    }

    /// Remaining invocations for a counted permit (`None` if unlimited).
    pub fn uses_remaining(&self) -> Option<u32> {
        self.max_uses.map(|m| m.saturating_sub(self.uses_consumed))
    }

    /// Whether this permit carries usage caps or mechanical execution gates
    /// (must never be written into static unlimited runner allowlists).
    pub fn is_counted_or_gated(&self) -> bool {
        self.max_uses.is_some() || self.retry_after_fix || self.evidence_run
    }
}

/// The role key a grant is attached to: fixed roles keep their names,
/// Hollywood is itself, and an actor uses its candidate name so later
/// tasks cast to the same candidate inherit the grant.
pub fn role_key(state: &crate::state::StudioState, role: &str) -> String {
    if let Some(task) = crate::state::actor_task(role)
        && let Some(t) = state.tasks.get(task)
        && let Some(cast) = &t.cast
        && !cast.candidate.is_empty()
    {
        return cast.candidate.clone();
    }
    role.to_string()
}

/// Active (non-exhausted) grants reaching `role_key`, oldest first.
pub fn grants_for<'a>(
    state: &'a crate::state::StudioState,
    role_key: &str,
) -> Vec<&'a PermitRecord> {
    state
        .permits
        .values()
        .filter(|p| p.reaches(role_key) && !p.is_exhausted())
        .collect()
}

/// Resolve `role` to its canonical grant key only when the role is
/// known: fixed roles keep their names, `"hollywood"` keeps `"hollywood"`,
/// and an actor requires a cast task with a non-empty candidate.
pub fn resolve_role_key(state: &crate::state::StudioState, role: &str) -> Option<String> {
    if crate::roles::is_fixed(role) || role == "hollywood" {
        return Some(role.to_string());
    }
    let task = crate::state::actor_task(role)?;
    let cast = state.tasks.get(task)?.cast.as_ref()?;
    (!cast.candidate.is_empty()).then(|| cast.candidate.clone())
}

/// Active normalized remote hosts granted to `role_key`.
pub fn remote_hosts_for(
    state: &crate::state::StudioState,
    role_key: &str,
) -> std::collections::BTreeSet<String> {
    grants_for(state, role_key)
        .into_iter()
        .filter(|p| p.kind == PermitKind::Remote && p.scope == PermitScope::Role)
        .map(|p| p.rule.clone())
        .collect()
}
