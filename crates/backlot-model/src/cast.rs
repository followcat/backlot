//! A studio's cast after creation (`studio.cast`, "Changing a studio
//! after it starts"): the settings `backlot studio cast set` records —
//! the three roles, the candidates, the limits, the checks and the
//! timings. The cast file given to `studio new` initializes a studio;
//! from then on this is how it changes.
//!
//! The studio's binding — `repo`, `members`, `no_git`, `mode` — is not
//! cast and never travels here. The push policy travels as its three
//! knobs; the remote URLs are facts recorded from the bound repository
//! at creation, and the reducer keeps them.
//!
//! [`check`] is the runnable half of the cast file's rules: the studio
//! exists and is not finished, the settings change something, a limit
//! is a positive number, every identity's effort, cline model and
//! permission profile hold, and `[limits]` can still seat the fixed
//! roles. Whether a runner has an adapter and is installed is the
//! stage's own check, so it stays there.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::event::{
    ActorIdentity, Candidate, CheckDecl, DesignGate, EventKind, PushPolicy, RoleConfigs,
    default_escalate_after_s, default_max_actors, default_nudge_after_s, default_rework_cap,
    default_stall_limit_s,
};
use crate::refusal::Refusal;
use crate::state::StudioState;

// The printed forms live beside this file; the `cast::` path carries
// them all.
pub use crate::cast_diff::{
    CandidateRow, CastDiff, CheckRow, CompactionRow, IdentityRow, LimitRow, ValueRow, diff,
};
pub use crate::cast_file::to_toml;

/// The cast fields a studio's log carries after `studio.created` —
/// the full new settings a `studio.cast` records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastSettings {
    pub roles: RoleConfigs,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default = "default_rework_cap")]
    pub rework_cap: u32,
    #[serde(default = "default_stall_limit_s")]
    pub stall_limit_s: u32,
    #[serde(default = "default_nudge_after_s")]
    pub nudge_after_s: u32,
    #[serde(default = "default_escalate_after_s")]
    pub escalate_after_s: u32,
    #[serde(default)]
    pub check_env: Vec<String>,
    #[serde(default)]
    pub checks: Vec<CheckDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_budget_s: Option<u32>,
    #[serde(default)]
    pub limits: BTreeMap<String, u32>,
    #[serde(default)]
    pub compaction: BTreeMap<String, u32>,
    /// Seconds of quiet before the stage parks the idle fixed seats;
    /// zero disables automatic parking.
    #[serde(default = "crate::park::default_park_after_s")]
    pub park_after_s: u32,
    /// At most this many actors live at once; fixed roles never count.
    #[serde(default = "default_max_actors")]
    pub max_actors: u32,
    /// The push policy's knobs; `remotes` is ignored on the way in and
    /// kept from the recorded settings on the way out.
    #[serde(default)]
    pub push: PushPolicy,
    /// Opening design gate policy (`required` or `off`).
    #[serde(default, skip_serializing_if = "DesignGate::is_off")]
    pub design_gate: DesignGate,
    /// Optional studio default per-check timeout in seconds (`1..=3600`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_timeout_s: Option<u64>,
    /// Optional opt-in for verification hooks to auto-allow safe commands.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verify_auto_allow: bool,
    /// Optional external directories declared as read-only reference roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readonly_roots: Vec<String>,
    /// Optional repo-relative globs protected against agent deletion/overwrite.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_paths: Vec<String>,
    /// Optional per-requirement cap on live evidence runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_budget_per_req: Option<u32>,
}

/// Minimum allowed value for `check_timeout_s` (1 second).
pub const MIN_CHECK_TIMEOUT_S: u64 = 1;
/// Maximum allowed value for `check_timeout_s` (1 hour).
pub const MAX_CHECK_TIMEOUT_S: u64 = 3600;
/// Fallback default check timeout in seconds when neither check nor studio sets one.
pub const DEFAULT_CHECK_TIMEOUT_S: u64 = 600;

/// Check that an optional `check_timeout_s` value is unset or within `1..=3600`.
pub fn validate_check_timeout_s(value: Option<u64>) -> bool {
    value.is_none_or(|v| (MIN_CHECK_TIMEOUT_S..=MAX_CHECK_TIMEOUT_S).contains(&v))
}

fn bad_readonly_root(path: &str, reason: impl Into<String>) -> Refusal {
    Refusal::CastBadReadonlyRoot {
        path: path.to_string(),
        reason: reason.into(),
    }
}

fn has_secret_segment(norm_lower: &str) -> bool {
    let segs: Vec<&str> = norm_lower.split('/').filter(|s| !s.is_empty()).collect();
    if segs.iter().any(|s| {
        matches!(
            *s,
            ".ssh"
                | ".gnupg"
                | ".aws"
                | ".kube"
                | ".pi"
                | "pi-agent"
                | ".omp"
                | "omp-agent"
                | ".cline"
                | ".codex"
                | ".claude"
                | ".cursor"
                | ".commandcode"
                | ".gemini"
                | ".git"
                | "secrets"
        )
    }) {
        return true;
    }
    if segs.windows(2).any(|w| {
        w[0] == ".config"
            && matches!(
                w[1],
                "secrets" | "gh" | "backlot" | "cursor" | "antigravity" | "devin" | "gcloud"
            )
    }) {
        return true;
    }
    if segs
        .windows(3)
        .any(|w| w[0] == ".local" && w[1] == "share" && w[2] == "devin")
    {
        return true;
    }
    if segs.len() >= 2 && segs[0] == "proc" && segs.last() == Some(&"environ") {
        return true;
    }
    let Some(leaf) = segs.last().copied() else {
        return false;
    };
    matches!(
        leaf,
        ".env"
            | "credentials"
            | "auth.json"
            | ".netrc"
            | "_netrc"
            | ".git-credentials"
            | ".npmrc"
            | ".pypirc"
            | "pi-guard.js"
            | "pi-hook.sh"
            | ".pgpass"
            | ".zshrc"
            | ".bashrc"
            | ".profile"
            | ".zshenv"
            | ".bash_profile"
    ) || leaf.starts_with(".env.")
        || leaf.starts_with("credentials.")
        || leaf.starts_with(".credentials")
        || leaf.starts_with("id_rsa")
        || leaf.starts_with("id_ed25519")
        || leaf.starts_with("id_ecdsa")
        || leaf.starts_with("id_dsa")
        || leaf.ends_with(".pem")
        || leaf.ends_with(".key")
}

/// Validate and normalize one `readonly_roots` entry purely structurally.
pub fn validate_readonly_root(raw: &str) -> Result<String, Refusal> {
    if raw.is_empty() || raw.trim() != raw {
        return Err(bad_readonly_root(
            raw,
            "must not be empty or have leading/trailing whitespace",
        ));
    }
    if raw
        .chars()
        .any(|c| c.is_control() || matches!(c, '\\' | '*' | '?' | '[' | ']' | '$' | '`' | '~'))
    {
        return Err(bad_readonly_root(
            raw,
            "contains forbidden characters or shell metacharacters",
        ));
    }
    if !raw.starts_with('/') {
        return Err(bad_readonly_root(raw, "must be an absolute path"));
    }
    let parts: Vec<&str> = raw.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() || parts.iter().any(|s| *s == "." || *s == "..") {
        return Err(bad_readonly_root(
            raw,
            "must be a clean directory path without `.`, `..`, or `/`",
        ));
    }
    let norm = format!("/{}", parts.join("/"));
    let lower = norm.to_ascii_lowercase();
    if matches!(
        norm.as_str(),
        "/home" | "/Users" | "/tmp" | "/var" | "/var/tmp"
    ) || matches!(
        lower.as_str(),
        "/etc" | "/proc" | "/sys" | "/dev" | "/root" | "/run" | "/var/run"
    ) || [
        "/etc/",
        "/proc/",
        "/sys/",
        "/dev/",
        "/root/",
        "/run/",
        "/var/run/",
    ]
    .iter()
    .any(|p| lower.starts_with(p))
    {
        return Err(bad_readonly_root(
            raw,
            "cannot name `/` or a broad/system directory",
        ));
    }
    if has_secret_segment(&lower) {
        return Err(bad_readonly_root(raw, "cannot name a secret or tool path"));
    }
    Ok(norm)
}

/// Validate every declared `readonly_roots` entry and reject duplicates.
pub fn validate_readonly_roots(roots: &[String]) -> Result<(), Refusal> {
    let mut seen = std::collections::BTreeSet::new();
    for raw in roots {
        let norm = validate_readonly_root(raw)?;
        if !seen.insert(norm) {
            return Err(bad_readonly_root(raw, "is declared twice"));
        }
    }
    Ok(())
}

impl CastSettings {
    /// The cast the studio plays now — the fixed roles as their newest
    /// `role.recast` has them, the recorded cast otherwise. This is
    /// what `backlot studio cast show` prints, what a diff compares
    /// against, and what "nothing changes" means.
    pub fn of(state: &StudioState) -> Option<Self> {
        let cfg = state.studio.as_ref()?;
        Some(CastSettings {
            roles: RoleConfigs {
                producer: state.fixed_identity("producer")?.clone(),
                director: state.fixed_identity("director")?.clone(),
                writer: state.fixed_identity("writer")?.clone(),
                supervisor: cfg.roles.supervisor.as_ref().map(|sup| {
                    state
                        .fixed_identity("supervisor")
                        .map(|id| sup.with_actor(id))
                        .unwrap_or_else(|| sup.clone())
                }),
            },
            candidates: cfg.candidates.clone(),
            rework_cap: cfg.rework_cap,
            stall_limit_s: cfg.stall_limit_s,
            nudge_after_s: cfg.nudge_after_s,
            escalate_after_s: cfg.escalate_after_s,
            check_env: cfg.check_env.clone(),
            checks: cfg.checks.clone(),
            task_budget_s: cfg.task_budget_s,
            limits: cfg.limits.clone(),
            compaction: cfg.compaction.clone(),
            park_after_s: cfg.park_after_s,
            max_actors: cfg.max_actors,
            push: cfg.push.clone(),
            design_gate: cfg.design_gate,
            check_timeout_s: cfg.check_timeout_s,
            verify_auto_allow: cfg.verify_auto_allow,
            readonly_roots: cfg.readonly_roots.clone(),
            protected_paths: cfg.protected_paths.clone(),
            evidence_budget_per_req: cfg.evidence_budget_per_req,
        })
    }

    /// The fixed roles, then every candidate — every identity the
    /// cast file's effort, cline-model and profile rules apply to.
    pub fn identities(&self) -> impl Iterator<Item = ActorIdentity> + '_ {
        [
            self.roles.producer.clone(),
            self.roles.director.clone(),
            self.roles.writer.clone(),
        ]
        .into_iter()
        .chain(self.roles.supervisor.iter().map(|s| s.actor().clone()))
        .chain(self.candidates.iter().map(|c| c.actor()))
    }

    /// Whether two settings say the same cast. The recorded remote URLs
    /// are facts, not settings, so they never make a cast "different".
    pub fn same_cast(&self, other: &CastSettings) -> bool {
        self.roles == other.roles
            && self.candidates == other.candidates
            && self.rework_cap == other.rework_cap
            && self.stall_limit_s == other.stall_limit_s
            && self.nudge_after_s == other.nudge_after_s
            && self.escalate_after_s == other.escalate_after_s
            && self.check_env == other.check_env
            && self.checks.len() == other.checks.len()
            && self
                .checks
                .iter()
                .zip(&other.checks)
                .all(|(a, b)| a.same_spec(b))
            && self.task_budget_s == other.task_budget_s
            && self.limits == other.limits
            && self.compaction == other.compaction
            && self.park_after_s == other.park_after_s
            && self.max_actors == other.max_actors
            && self.push.protected_branches == other.push.protected_branches
            && self.push.protect_tags == other.push.protect_tags
            && self.push.protect_default_branch == other.push.protect_default_branch
            && self.design_gate == other.design_gate
            && self.check_timeout_s == other.check_timeout_s
            && self.verify_auto_allow == other.verify_auto_allow
            && self.readonly_roots == other.readonly_roots
            && self.protected_paths == other.protected_paths
            && self.evidence_budget_per_req == other.evidence_budget_per_req
    }

    /// The `studio.cast` event that records these settings, with the
    /// card marker a card's execution carries.
    pub fn event_kind(&self, card: Option<String>) -> EventKind {
        EventKind::StudioCast {
            roles: Box::new(self.roles.clone()),
            candidates: self.candidates.clone(),
            rework_cap: self.rework_cap,
            stall_limit_s: self.stall_limit_s,
            nudge_after_s: self.nudge_after_s,
            escalate_after_s: self.escalate_after_s,
            check_env: self.check_env.clone(),
            checks: self.checks.clone(),
            task_budget_s: self.task_budget_s,
            limits: self.limits.clone(),
            compaction: self.compaction.clone(),
            park_after_s: self.park_after_s,
            max_actors: self.max_actors,
            push: self.push.clone(),
            design_gate: self.design_gate,
            check_timeout_s: self.check_timeout_s,
            verify_auto_allow: self.verify_auto_allow,
            readonly_roots: self.readonly_roots.clone(),
            card,
        }
    }
}

/// The runnable cast rules, at the append boundary and in the CLI and a
/// card's proposal alike: the studio exists and is not finished, the new
/// settings change something, every limit is positive, every identity
/// holds the effort / cline-model / permission-profile rules, and
/// `[limits]` can still seat the fixed roles.
pub fn check(state: &StudioState, new: &CastSettings) -> Result<(), Refusal> {
    // The effective cast, not the recorded one: a role swapped by
    // `role.recast` already plays the new identity, so a file that
    // spells it does change nothing.
    if CastSettings::of(state).is_none_or(|old| old.same_cast(new)) {
        if state.studio.is_none() {
            return Err(Refusal::NoStudio);
        }
        if state.finished.is_some() {
            return Err(Refusal::AlreadyFinished);
        }
        return Err(Refusal::CastUnchanged);
    }
    check_runnable(state, new)
}

/// The runnable rules without the "nothing changes" comparison — what
/// the append boundary applies to the `studio.cast` event. A cast change
/// is recorded as its recasts first (each named by the file), then the
/// settings event; by the time the settings land, the effective cast
/// already carries the moved identities, so comparing them again would
/// refuse the very event that records the file. The CLI and a card's
/// proposal run [`check`], which is where "nothing changes" is said.
pub fn check_runnable(state: &StudioState, new: &CastSettings) -> Result<(), Refusal> {
    if state.studio.is_none() {
        return Err(Refusal::NoStudio);
    }
    if state.finished.is_some() {
        return Err(Refusal::AlreadyFinished);
    }
    if state
        .studio
        .as_ref()
        .is_some_and(|cfg| !cfg.members.is_empty() || cfg.no_git)
        && !new.checks.is_empty()
    {
        return Err(Refusal::InvalidOutward(
            "[[checks]] need a single git repository — a workspace or no-git studio cannot run them".into(),
        ));
    }
    for (runner, cap) in &new.limits {
        if *cap == 0 {
            return Err(Refusal::CastBadLimit {
                runner: runner.clone(),
            });
        }
    }
    crate::compaction::validate_map(&new.compaction)?;
    if !crate::park::validate_park_after_s(new.park_after_s) {
        return Err(Refusal::CastBadParkAfter {
            seconds: new.park_after_s,
        });
    }
    if !validate_check_timeout_s(new.check_timeout_s) {
        return Err(Refusal::CastBadCheckTimeout {
            seconds: new.check_timeout_s.unwrap_or(0),
        });
    }
    validate_readonly_roots(&new.readonly_roots)?;
    crate::protected_paths::validate_protected_paths(&new.protected_paths)?;
    // A studio with no actor slot can never cast: the cap is a real
    // number like every other cast value.
    if new.max_actors < 1 {
        return Err(Refusal::CastBadMaxActors);
    }
    for actor in new.identities() {
        if !matches!(
            actor.permission_profile.as_str(),
            "standard" | "worktree" | "readonly"
        ) {
            return Err(Refusal::ProfileNotSupported(
                actor.permission_profile.clone(),
            ));
        }
        crate::recast::check_effort(&actor)?;
        crate::recast::check_model(&actor)?;
    }
    crate::recast::seats(
        &new.roles.producer,
        &new.roles.director,
        &new.roles.writer,
        new.roles.supervisor.as_ref().map(|s| s.actor()),
        &new.candidates,
        &new.limits,
    )
}

/// Validate checks proposed by a buildability entry against existing
/// non-design checks (`Cast` or `User`) so proposals cannot collide with
/// or replace checks declared in `cast.toml` or `studio check add`.
pub fn validate_proposed_checks(
    existing: &[crate::event::CheckDecl],
    proposed: &[crate::event::CheckDecl],
) -> Result<(), Refusal> {
    let mut seen = std::collections::BTreeSet::new();
    for c in proposed {
        if c.name.trim().is_empty() || c.run.trim().is_empty() || c.timeout_s == 0 {
            return Err(Refusal::InvalidDesign(format!(
                "invalid proposed check '{}'",
                c.name
            )));
        }
        if c.min_matches == Some(0) || (c.min_matches.is_some() && c.expect.is_none()) {
            return Err(Refusal::InvalidDesign(format!(
                "invalid proposed check '{}' min_matches",
                c.name
            )));
        }
        if let Some(pat) = &c.expect
            && pat.is_empty()
        {
            return Err(Refusal::InvalidDesign(format!(
                "proposed check '{}' has empty expect",
                c.name
            )));
        }
        if !seen.insert(c.name.as_str()) {
            return Err(Refusal::InvalidDesign(format!(
                "proposed check '{}' is declared twice",
                c.name
            )));
        }
        if existing
            .iter()
            .any(|e| e.origin != crate::event::CheckOrigin::Design && e.name == c.name)
        {
            return Err(Refusal::InvalidDesign(format!(
                "proposed check '{}' collides with an existing cast or user check",
                c.name
            )));
        }
    }
    Ok(())
}

/// Replace any previously design-activated checks in `existing` with
/// `proposed` (stamped [`CheckOrigin::Design`]), preserving all `Cast`
/// and `User` checks intact.
pub fn merge_design_checks(
    existing: &[crate::event::CheckDecl],
    proposed: &[crate::event::CheckDecl],
) -> Result<Vec<crate::event::CheckDecl>, Refusal> {
    validate_proposed_checks(existing, proposed)?;
    let mut merged: Vec<crate::event::CheckDecl> = existing
        .iter()
        .filter(|c| c.origin != crate::event::CheckOrigin::Design)
        .cloned()
        .collect();
    for c in proposed {
        let mut decl = c.clone();
        decl.origin = crate::event::CheckOrigin::Design;
        merged.push(decl);
    }
    Ok(merged)
}
