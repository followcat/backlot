//! Ledger event types, per `docs/studio/ledger.md`. Events are the
//! source of truth; every event has `seq`, `ts_ms`, `by` and `kind`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::follow_up::FollowUpSpec;

pub use crate::design::{DesignGate, DesignQuestion, DesignSlot, EntrySource, SignMode};
pub use crate::permit::{PermitKind, PermitRecord, PermitScope};
pub use crate::progress::{
    MAX_PROGRESS_CHARS, MAX_RUNNING_CHARS, ProgressKind, age_short, is_job_progress,
    normalize_progress_text,
};
pub use crate::push_policy::{PushPolicy, RecordedRemote};
pub use crate::tier::Tier;
/// `Usage`/`UsageTotals` live in `crate::usage`; the `event::`
/// path keeps working for the event payloads that carry them.
pub use crate::usage::{Usage, UsageTotals};

/// Who recorded the event: the role and, when known, the hc terminal id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventBy {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Additive transport origin (`"doc"` when submitted through `plugin.backlot.req`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl EventBy {
    pub fn role(role: impl Into<String>) -> Self {
        EventBy {
            role: role.into(),
            session: None,
            via: None,
        }
    }

    pub fn doc(role: impl Into<String>) -> Self {
        EventBy {
            role: role.into(),
            session: None,
            via: Some("doc".into()),
        }
    }

    /// `user (via claude-code)` when an agent recorded the event for the
    /// person; the bare role otherwise. `"doc"` is a transport, not an
    /// agent, and never shows.
    pub fn label(&self) -> String {
        let agent = self.via.as_deref().and_then(|v| v.strip_prefix("agent:"));
        crate::studio_exchange::sender_label(&self.role, agent)
    }
}

/// The complete configuration that did the work (ledger.md "Actor
/// identity"). `runner_version` is optional until runner adapters land.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActorIdentity {
    pub runner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_version: Option<String>,
    pub model: String,
    /// Thinking depth — absent for a runner that carries it in the
    /// model id or takes no flag (`cursor`, `devin`, `cmd`,
    /// `opencode`); never written when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub permission_profile: String,
}

/// A named actor configuration the director may cast from (R11).
/// Kept flat (not `#[serde(flatten)]`) so it also parses from TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub name: String,
    pub runner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_version: Option<String>,
    pub model: String,
    /// Thinking depth — absent for a runner that carries it in the
    /// model id or takes no flag (`cursor`, `devin`, `cmd`,
    /// `opencode`); never written when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub permission_profile: String,
    /// The difficulty tier this candidate is meant to take. Absent
    /// means untiered, which keeps the pre-tier casting behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    /// Actors cast from a `long_job` candidate typically run long
    /// commands, multiplying stall, nudge and escalate floors by 10.
    #[serde(default, skip_serializing_if = "is_false")]
    pub long_job: bool,
}

impl Candidate {
    pub fn actor(&self) -> ActorIdentity {
        ActorIdentity {
            runner: self.runner.clone(),
            runner_version: self.runner_version.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            permission_profile: self.permission_profile.clone(),
        }
    }
}

/// The default number of supervisor consults one task may carry.
pub const fn default_consult_cap() -> u32 {
    2
}

pub use crate::supervise::{AuditVerdict, DisputeDecision, Evidence, ReviewMode};

/// The optional supervisor's configuration: the fixed-role identity
/// plus `consult_cap` and `review`, the Phase 2 review mode.
/// Duplicated rather than flattened so the cast file can keep strict
/// unknown-key handling on this table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorConfig {
    #[serde(flatten)]
    pub actor: ActorIdentity,
    #[serde(default = "default_consult_cap")]
    pub consult_cap: u32,
    #[serde(default, skip_serializing_if = "ReviewMode::is_default")]
    pub review: ReviewMode,
}

impl SupervisorConfig {
    /// The identity half, as every fixed-role rule consumes it.
    pub fn actor(&self) -> &ActorIdentity {
        &self.actor
    }

    /// This configuration with its identity half replaced (a recast),
    /// keeping `consult_cap` and `review` — policy, not identity.
    pub fn with_actor(&self, actor: &ActorIdentity) -> Self {
        SupervisorConfig {
            actor: actor.clone(),
            consult_cap: self.consult_cap,
            review: self.review,
        }
    }
}

/// Configured identities of the long-lived roles. `supervisor` is
/// optional and absent on ledgers written before the role existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleConfigs {
    pub producer: ActorIdentity,
    pub director: ActorIdentity,
    pub writer: ActorIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<SupervisorConfig>,
}

/// Studio process mode; experimental production is a later milestone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioMode {
    #[default]
    Standard,
    Experimental,
}

/// The kind of development a studio carries out (0.5.0 phase C): the
/// flow, templates, evidence and questions it uses. Absent until the
/// person passes `--kind` or the producer records the kind it chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioKind {
    Fix,
    Feature,
    Investigate,
    Review,
}

impl StudioKind {
    /// The wire and display word.
    pub fn as_str(self) -> &'static str {
        match self {
            StudioKind::Fix => "fix",
            StudioKind::Feature => "feature",
            StudioKind::Investigate => "investigate",
            StudioKind::Review => "review",
        }
    }
}

impl std::fmt::Display for StudioKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the writer publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanKind {
    Plan,
    Acceptance,
}

/// A recorded `role.approval` decision answering an open `permission
/// prompt` attention (D9). The stage sends the runner's approval key
/// only while the prompt still shows — never without one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Allow,
    Deny,
}

/// Advice one role or the person attaches to another role's open
/// permission prompt. It rides on the ask-purpose `message.queued`
/// that carries it; `attention` is the prompt attention's seq.
/// Additive: ledgers written before it replay unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAdvice {
    /// The prompted role (`actor-t1-c1`, …), not the adviser.
    pub role: String,
    /// The open `permission prompt` attention this advice answers.
    pub attention: u64,
    pub advise: ApprovalDecision,
    /// The adviser's complete reason, shown behind the prompt's peek.
    pub why: String,
}

/// Disposition of a `role.refused` guard verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalDisposition {
    #[default]
    Refused,
    Card,
}

impl RefusalDisposition {
    pub(crate) fn is_default(d: &Self) -> bool {
        *d == Self::Refused
    }
}

/// Terminal outcome recorded in `outward.completed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutwardOutcome {
    Succeeded,
    Failed,
    TimedOut,
    Denied,
    Stale,
}

/// The `attention` reason a permission prompt raises (D9): a role
/// sampled `blocked` for two samples raises one per blocked episode.
pub const PERMISSION_PROMPT: &str = "permission prompt";

/// The `attention` reason an interactive question or unrecognised
/// dialog picker raises (R7b, D2): an actor's routes to its task
/// reviewer, the director's and writer's to the producer, and the
/// producer's surfaces `needs_user` for the user.
pub const QUESTION: &str = "question";

/// The `attention` reason a stalled role raises (S6): a live role's
/// screen unchanged for the studio's `stall_limit_s`.
pub const STALLED: &str = "stalled";

/// The `attention` reason for a lost role the stage cannot bring
/// back (S6b): no recorded session id, or too many losses inside
/// the guard window.
pub const CANNOT_RESUME: &str = "cannot resume";

/// `role.resumed` reason for a held person `role.reopen` asked back.
pub const REOPENED: &str = "reopened";

/// `role.resumed` reason for a lost role the stage resumed after a
/// restart — and the notice label that tells it so.
pub const RECOVERED: &str = "recovered";

/// The `role.closed` reason the stage records when it stops a role to
/// restart it, and the `role.started`/`role.resumed` reason of the
/// start that follows: one deliberate stop, never counted as a loss.
pub const RESTARTED: &str = "restarted";

/// `role.closed` reason for a fixed seat the stage or person parked.
pub use crate::park::PARKED;

/// `message.dropped` reason when queued mail targets an actor whose
/// session has closed for good (finished, abandoned, closed, or
/// replaced) with no resume and no live terminal for that actor id.
pub const ACTOR_CLOSED: &str = "actor_closed";

/// The `dialog` a `stage.answered` names today: Claude Code's
/// first-use folder-trust dialog.
pub const FOLDER_TRUST: &str = "folder-trust";

/// The `attention` reason an outward-action guard refusal raises
/// (D3): a shim or git hook stopped an outward command, so the user
/// decides whether to run it outside backlot.
pub const OUTWARD_ACTION: &str = "outward action";

/// The `attention` reason a looping role raises (Rule A): the same
/// role hit `>= 5` matching `role.refused` events within 10 minutes.
pub const LOOPING: &str = "looping";

/// The informational `attention` reason raised when an audit task is
/// abandoned or fails twice so accept completes without blocking.
pub const SUPERVISION_SKIPPED: &str = "supervision skipped";
/// Requirement-level live evidence run budget (`evidence_budget_per_req`) reached.
pub const EVIDENCE_BUDGET_EXHAUSTED: &str = "evidence budget exhausted";

/// The `attention` reason a coding actor raises after `2 * stall_limit_s`
/// of active `Running` time with no work-area file or commit change (Rule B).
pub const NO_PROGRESS: &str = "no progress";

/// A task's display priority (R20, D11): it orders people in the
/// panel — and, since S9e, the actors a runner cap picks first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
        };
        f.write_str(s)
    }
}

impl std::str::FromStr for Priority {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "low" => Ok(Priority::Low),
            "normal" => Ok(Priority::Normal),
            "high" => Ok(Priority::High),
            _ => Err(()),
        }
    }
}

/// Review verdict (ledger.md task-state diagram).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Accepted,
    PartiallyAccepted,
    ChangesRequested,
    Blocked,
}

/// Explicit task state changes carried by `task.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStateChange {
    Paused,
    Resumed,
    Abandoned,
    TakenOver,
    /// Recorded by `backlot block`: the actor cannot proceed.
    Blocked,
}

/// A check the actor ran before delivering (`--check name=pass|fail`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
}

/// Where a declared check originated so re-signing an opening design
/// replaces only checks added by the design proposal flow without
/// disturbing `cast.toml` or `studio check add` entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOrigin {
    #[default]
    Cast,
    Design,
    User,
}

impl CheckOrigin {
    pub fn is_cast(origin: &Self) -> bool {
        *origin == Self::Cast
    }
}

/// A check the cast declares for the stage to run on each delivery
/// (`[[checks]]`, S9b part 2). The stage runs `run` under a stripped
/// environment in a worktree of the delivery's tip and records
/// `task.checked`; `timeout_s` bounds it. When `expect` is set, stdout+stderr
/// must match the regex at least `effective_min_matches()` times even if
/// the command exits `0`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckDecl {
    pub name: String,
    pub run: String,
    pub timeout_s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_matches: Option<u32>,
    #[serde(default, skip_serializing_if = "CheckOrigin::is_cast")]
    pub origin: CheckOrigin,
}

impl CheckDecl {
    /// Construct a `Cast`-origin check with no output expectation.
    pub fn new(name: impl Into<String>, run: impl Into<String>, timeout_s: u64) -> Self {
        Self {
            name: name.into(),
            run: run.into(),
            timeout_s,
            expect: None,
            min_matches: None,
            origin: CheckOrigin::Cast,
        }
    }

    /// Minimum regex match count when `expect` is set (defaults to 1).
    pub fn effective_min_matches(&self) -> u32 {
        self.min_matches.unwrap_or(1)
    }

    /// Compare behavioral specification ignoring `origin`.
    pub fn same_spec(&self, other: &Self) -> bool {
        self.name == other.name
            && self.run == other.run
            && self.timeout_s == other.timeout_s
            && self.expect == other.expect
            && self.min_matches == other.min_matches
    }
}

/// Finding severity; the ledger names the field but not the values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Low,
    Medium,
    High,
}

/// Why a defect happened (ledger.md cause table).
///
/// A newer ledger may carry a cause this build does not know. Reader-first
/// tolerance (AD-5) folds it into [`Cause::Unknown`] instead of failing the
/// whole line; nothing in this build emits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    DeliveryDefect,
    UnresolvedRework,
    RegressionFromFix,
    RequirementChange,
    UpstreamError,
    Environment,
    ResearchNegative,
    /// The default until there is evidence.
    #[default]
    Unattributed,
    Unknown,
}

impl<'de> Deserialize<'de> for Cause {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "delivery_defect" => Cause::DeliveryDefect,
            "unresolved_rework" => Cause::UnresolvedRework,
            "regression_from_fix" => Cause::RegressionFromFix,
            "requirement_change" => Cause::RequirementChange,
            "upstream_error" => Cause::UpstreamError,
            "environment" => Cause::Environment,
            "research_negative" => Cause::ResearchNegative,
            "unattributed" => Cause::Unattributed,
            _ => Cause::Unknown,
        })
    }
}

impl Cause {
    /// Causes counted as the actor's own failure in the record view.
    pub fn is_actor_fault(self) -> bool {
        matches!(
            self,
            Cause::DeliveryDefect | Cause::UnresolvedRework | Cause::RegressionFromFix
        )
    }
}

/// One defect record, stable across rework rounds via `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub id: String,
    pub summary: String,
    pub severity: Severity,
    #[serde(default)]
    pub cause: Cause,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

impl Finding {
    /// Whether this finding carries non-empty concrete evidence.
    pub fn has_valid_evidence(&self) -> bool {
        self.evidence.as_ref().is_some_and(Evidence::is_valid)
    }
}

/// A fix the director made itself on a delivery. `defect` links it to
/// a defect only when the delivery really had one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamChange {
    pub summary: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defect: Option<String>,
}

/// The event body. `kind` is the serde tag, so payload fields that the
/// ledger calls "kind" are spelled `plan_kind` / `task_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Input,
    Evidence,
}

impl std::fmt::Display for ArtifactKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArtifactKind::Input => f.write_str("input"),
            ArtifactKind::Evidence => f.write_str("evidence"),
        }
    }
}

/// Persistence requirement for delivery evidence (`--evidence-policy`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidencePolicy {
    #[default]
    None,
    Vcs,
    Artifact,
}

impl EvidencePolicy {
    pub fn is_none(&self) -> bool {
        *self == EvidencePolicy::None
    }
}

impl std::fmt::Display for EvidencePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EvidencePolicy::None => f.write_str("none"),
            EvidencePolicy::Vcs => f.write_str("vcs"),
            EvidencePolicy::Artifact => f.write_str("artifact"),
        }
    }
}

impl std::str::FromStr for EvidencePolicy {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "none" => Ok(EvidencePolicy::None),
            "vcs" => Ok(EvidencePolicy::Vcs),
            "artifact" => Ok(EvidencePolicy::Artifact),
            _ => Err("want none|vcs|artifact"),
        }
    }
}

/// Structured outcome of a recorded live evidence run (`evidence.run_recorded`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceOutcome {
    Pass,
    HarnessFault,
    ExternalBlocked,
    DomainFail,
}

impl std::fmt::Display for EvidenceOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EvidenceOutcome::Pass => f.write_str("pass"),
            EvidenceOutcome::HarnessFault => f.write_str("harness-fault"),
            EvidenceOutcome::ExternalBlocked => f.write_str("external-blocked"),
            EvidenceOutcome::DomainFail => f.write_str("domain-fail"),
        }
    }
}

impl std::str::FromStr for EvidenceOutcome {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pass" => Ok(EvidenceOutcome::Pass),
            "harness-fault" | "harness_fault" => Ok(EvidenceOutcome::HarnessFault),
            "external-blocked" | "external_blocked" => Ok(EvidenceOutcome::ExternalBlocked),
            "domain-fail" | "domain_fail" => Ok(EvidenceOutcome::DomainFail),
            _ => Err("want pass|harness-fault|external-blocked|domain-fail"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum EventKind {
    #[serde(rename = "studio.created")]
    StudioCreated {
        title: String,
        /// The bound path (D4): repository, workspace directory or
        /// plain directory.
        repo: String,
        /// Workspace member repositories, as absolute paths — empty
        /// unless the bound path is a workspace.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        members: Vec<String>,
        /// Bound with no git at all: every role shares `repo`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_git: bool,
        #[serde(default)]
        mode: StudioMode,
        /// The kind the person chose at creation (`fix`, `feature`,
        /// `investigate`, `review`). Absent on ledgers written before
        /// kinds, and on a studio whose producer has not recorded one
        /// yet. Spelled `studio_kind` because the event tag is `kind`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        studio_kind: Option<StudioKind>,
        roles: Box<RoleConfigs>,
        candidates: Vec<Candidate>,
        #[serde(default = "default_rework_cap")]
        rework_cap: u32,
        /// Seconds a live role's unchanged screen counts as a stall.
        #[serde(default = "default_stall_limit_s")]
        stall_limit_s: u32,
        /// Seconds an owed step's owner may idle before the nudge.
        #[serde(default = "default_nudge_after_s")]
        nudge_after_s: u32,
        /// Seconds a delivered nudge may go unanswered, still idle,
        /// before the `owed` attention.
        #[serde(default = "default_escalate_after_s")]
        escalate_after_s: u32,
        /// Environment variable names passed through to every
        /// stage-run check (`check_env` in the cast file).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check_env: Vec<String>,
        /// The checks the stage runs on each delivery, in declared
        /// order. Absent on logs that predate the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<CheckDecl>,
        /// The optional per-task running budget in seconds (S9e): a
        /// running or delivered task past it raises one `over
        /// budget` attention. Absent means no budget.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_budget_s: Option<u32>,
        /// The cast's `[limits]` table (S9e): runner name → maximum
        /// live roles in this studio; a missing runner is unlimited.
        /// Absent on logs that predate the field.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        limits: BTreeMap<String, u32>,
        /// The cast's `[compaction]` table: role kind → token limit;
        /// absent kinds use built-in defaults in stage launch plans.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        compaction: BTreeMap<String, u32>,
        /// Seconds of quiet before the stage parks the idle fixed seats;
        /// zero disables automatic parking.
        #[serde(default = "crate::park::default_park_after_s")]
        park_after_s: u32,
        /// The studio-wide actor cap: at most this many actors live at
        /// once, fixed roles never counting. Absent on logs that
        /// predate the field reads as [`default_max_actors`].
        #[serde(default = "default_max_actors")]
        max_actors: u32,
        /// Studio outward push policy and recorded remote URLs.
        #[serde(default, skip_serializing_if = "PushPolicy::is_default")]
        push: PushPolicy,
        /// Opening design gate policy; absent on old logs reads as `Off`.
        #[serde(default, skip_serializing_if = "DesignGate::is_off")]
        design_gate: DesignGate,
        /// Optional studio default per-check timeout in seconds (`1..=3600`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_timeout_s: Option<u64>,
        /// Optional opt-in for verification hooks to auto-allow safe commands.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        verify_auto_allow: bool,
        /// Optional external directories declared as read-only reference roots.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        readonly_roots: Vec<String>,
        /// The machine the studio's roles run on (B4): `None` — the
        /// common case, and every ledger written before B4 — means the
        /// hub. A named machine launches its role terminals there
        /// (`terminal.run{on}`) and addresses them `machine/t7`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
    /// `studio.cast`: the studio's cast changed after creation — the
    /// person's own `studio cast set`, or a card the stage carries out
    /// as the user. It carries the full new settings; the reducer uses
    /// the newest `studio.cast` (or `studio.created`) from then on and
    /// earlier events keep what they recorded. The binding — `repo`,
    /// `members`, `no_git`, `mode` — is not cast and never travels
    /// here; `push.remotes` are facts recorded at creation and are
    /// kept.
    #[serde(rename = "studio.cast")]
    StudioCast {
        roles: Box<RoleConfigs>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        candidates: Vec<Candidate>,
        #[serde(default = "default_rework_cap")]
        rework_cap: u32,
        #[serde(default = "default_stall_limit_s")]
        stall_limit_s: u32,
        #[serde(default = "default_nudge_after_s")]
        nudge_after_s: u32,
        #[serde(default = "default_escalate_after_s")]
        escalate_after_s: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check_env: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<CheckDecl>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_budget_s: Option<u32>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        limits: BTreeMap<String, u32>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        compaction: BTreeMap<String, u32>,
        /// Seconds of quiet before the stage parks the idle fixed seats;
        /// zero disables automatic parking.
        #[serde(default = "crate::park::default_park_after_s")]
        park_after_s: u32,
        /// The studio-wide actor cap; see [`StudioCreated`]'s.
        #[serde(default = "default_max_actors")]
        max_actors: u32,
        #[serde(default, skip_serializing_if = "PushPolicy::is_default")]
        push: PushPolicy,
        /// Opening design gate policy (`required` or `off`).
        #[serde(default, skip_serializing_if = "DesignGate::is_off")]
        design_gate: DesignGate,
        /// Optional studio default per-check timeout in seconds (`1..=3600`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_timeout_s: Option<u64>,
        /// Optional opt-in for verification hooks to auto-allow safe commands.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        verify_auto_allow: bool,
        /// Optional external directories declared as read-only reference roots.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        readonly_roots: Vec<String>,
        /// The `c<n>` marker when a card carried the change out — the
        /// idempotence key on a restart, like `role.recast`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<String>,
    },
    /// `studio.member_added`: one repository joined a running workspace
    /// studio. `path` is the canonical materialized member under the
    /// studio directory; `source` is the person's checkout for `--member`
    /// and `None` for a repository created in place. The push remotes are
    /// facts probed in this member only, each scoped with `repo: Some(path)`.
    #[serde(rename = "studio.member_added")]
    StudioMemberAdded {
        name: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
        base_sha: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new_repo: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        push_remotes: Vec<RecordedRemote>,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<String>,
    },
    /// `studio.converted`: a finished single-repository studio became a
    /// one-member workspace. `workspace` replaces `cfg.repo`; `path` is the
    /// materialized original repository under it; `source` is the checkout
    /// the studio was bound to before conversion.
    #[serde(rename = "studio.converted")]
    StudioConverted {
        workspace: String,
        name: String,
        path: String,
        source: String,
        base_sha: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<String>,
    },
    /// `studio.kind`: the studio's kind changed after creation. The
    /// person or the producer records it; the producer chooses it
    /// without asking. The reduced state keeps the newest kind.
    #[serde(rename = "studio.kind")]
    StudioKindSet {
        /// The new kind. Spelled `studio_kind` because the event tag
        /// is `kind`.
        studio_kind: StudioKind,
        reason: String,
    },
    /// `studio.worker`: the machine base a machine studio's files and work
    /// areas live under on its machine (B4 decision 1). The stage records
    /// it once, on the first `ensure`, after one `machine.exec` finds the
    /// machine's state dir; a replay reads the path back from here and
    /// never calls the machine again. It is the stage's own bookkeeping —
    /// no role records it — and a hub studio never has one.
    #[serde(rename = "studio.worker")]
    StudioWorker { path: String },
    #[serde(rename = "role.started")]
    RoleStarted {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<ActorIdentity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_hash: Option<String>,
        /// Byte length of the rendered role prompt — a count only,
        /// never its text. Absent on older ledgers and when no
        /// prompt could be rendered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_bytes: Option<u64>,
        /// The effective compaction threshold applied to this launch —
        /// a count only. Absent when no threshold applies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact_tokens: Option<u32>,
    },
    #[serde(rename = "role.lost")]
    RoleLost {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[serde(rename = "role.resumed")]
    RoleResumed {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<ActorIdentity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// SHA-256 hex of the role prompt rendered for this resume, so a
        /// later resume can tell whether the prompt changed since. Absent
        /// on ledgers written before the field, and when no prompt could
        /// be rendered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_hash: Option<String>,
        /// Byte length of the rendered role prompt — a count only,
        /// never its text. Absent on older ledgers and when no
        /// prompt could be rendered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_bytes: Option<u64>,
        /// The effective compaction threshold applied to this launch —
        /// a count only. Absent when no threshold applies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact_tokens: Option<u32>,
        /// Byte length of the resumed runner's conversation database,
        /// read locally without spawning a runner — a count only,
        /// never a path. Absent when the runner keeps no such
        /// database, the file is missing, or the read failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_db_bytes: Option<u64>,
    },
    /// The stage released the role on purpose (no longer desired, a
    /// recast replacement, an orphan). Distinct from `role.lost`: the
    /// role did not vanish unexpectedly, so the reduced state keeps
    /// `actor` and `session_id` — a closed role stays resumable. A
    /// later `role.started` or `role.resumed` clears the closed state.
    #[serde(rename = "role.closed")]
    RoleClosed {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The session id a runner reports after launch, found by the
    /// stage once the role is live (`role.started` already carries
    /// the ids adapters choose at launch).
    #[serde(rename = "role.session")]
    RoleSession { role: String, session_id: String },
    /// Recast a fixed role onto a new identity (the user's, or a
    /// card's carried out by the stage as the user). The reduced
    /// state uses the newest identity for that role from then on;
    /// every earlier event keeps the identity it recorded, so
    /// deliveries and reviews stay attributed to whoever made them.
    #[serde(rename = "role.recast")]
    RoleRecast {
        role: String,
        actor: ActorIdentity,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The `c<n>` marker when a card carried the event out — the
        /// idempotence key on a restart, like `task.state`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<String>,
    },
    /// Ask to reopen a closed person (R19): sets `held` so the stage
    /// wants it back, resumed in the session it closed with. Refused
    /// unless the role is closed, has a session id and is not already
    /// held — and while another live role uses its terminal name.
    #[serde(rename = "role.reopen")]
    RoleReopen { role: String },
    /// Let a held person go: `held` clears, the role stops being
    /// desired and the existing Stop path closes it. Refused unless
    /// the role is held.
    #[serde(rename = "role.release")]
    RoleRelease { role: String },
    /// Restart a live or lost person in place: the stage stops its
    /// terminal (`role.closed`, reason `restarted`) and launches it
    /// again under the same identity — resuming the recorded session,
    /// or `fresh` starting a new one with the role's prompt. Refused
    /// for a closed person (reopen is that) and a finished studio.
    #[serde(rename = "role.restart")]
    RoleRestart {
        role: String,
        #[serde(default, skip_serializing_if = "is_false")]
        fresh: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[serde(rename = "req.version")]
    ReqVersion {
        version: u32,
        file: String,
        summary: String,
    },
    #[serde(rename = "plan.published")]
    PlanPublished {
        plan_kind: PlanKind,
        file: String,
        requirement_version: u32,
    },
    #[serde(rename = "task.created")]
    TaskCreated {
        task: String,
        title: String,
        task_kind: String,
        requirement_version: u32,
        acceptance: String,
        #[serde(default)]
        dependencies: Vec<String>,
        /// The task this follow-up was carved out of (`-fu<n>` tasks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow_up_for: Option<String>,
    },
    /// Set or correct a task's difficulty tier before its first cast.
    /// The tier is absent when no such event has landed; this event
    /// intentionally does not extend `task.created` (AD-5).
    #[serde(rename = "task.tier")]
    TaskTier { task: String, tier: Tier },
    #[serde(rename = "task.cast")]
    TaskCast {
        task: String,
        candidate: String,
        actor: ActorIdentity,
        /// The cast reason; on a `tier_override` cast this is the
        /// override reason later metrics count.
        #[serde(default)]
        reason: String,
        /// Whether the caster knowingly overrode the tier rule.
        /// Absent on old logs and omitted whenever false.
        #[serde(default, skip_serializing_if = "is_false")]
        tier_override: bool,
        /// Display priority at cast time; absent keeps the task's
        /// current one. Old logs carry no field and still load.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
    },
    /// A display-priority change (D11): order only, never
    /// scheduling. The task must exist — open or closed.
    #[serde(rename = "task.priority")]
    TaskPriority { task: String, priority: Priority },
    #[serde(rename = "task.delivered")]
    TaskDelivered {
        task: String,
        delivery: u32,
        actor: ActorIdentity,
        commits: String,
        report: String,
        requirement_version: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<Check>,
        /// Runner-reported token/cost figures (P4a) — absent on logs
        /// that predate the field and on deliveries that report none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
    #[serde(rename = "task.reviewed")]
    TaskReviewed {
        task: String,
        delivery: u32,
        reviewer: String,
        verdict: Verdict,
        conclusion: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<Finding>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        upstream_changes: Vec<UpstreamChange>,
        /// Low-severity polish accepted alongside `Verdict::Accepted`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        follow_ups: Vec<FollowUpSpec>,
        #[serde(default, skip_serializing_if = "is_false")]
        supervised: bool,
    },
    /// `task.checked`: the stage's own run of one declared check on
    /// one delivery — never the actor's say-so (S9b part 2).
    #[serde(rename = "task.checked")]
    TaskChecked {
        task: String,
        /// The delivery it ran on (`task.delivered`'s `delivery`).
        delivery: u32,
        /// The declared check's name.
        name: String,
        /// The exit code; `None` when a signal killed the run or
        /// it never started — either way not a pass.
        exit_code: Option<i32>,
        /// The run hit its `timeout_s` and the stage killed it.
        #[serde(default, skip_serializing_if = "is_false")]
        timed_out: bool,
        /// Reason an `exit_code == Some(0)` check failed its `expect` assertion.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_failed: Option<String>,
        /// The capped log under `checks/` in the studio dir.
        output: String,
        duration_ms: u64,
    },
    /// A defect found outside the review loop — integration, real
    /// use — attributed to whoever made `delivery`. Never changes the
    /// task's status. `by` on the envelope is who recorded it.
    #[serde(rename = "task.finding")]
    TaskFinding {
        task: String,
        delivery: u32,
        findings: Vec<Finding>,
    },
    #[serde(rename = "task.state")]
    TaskState {
        task: String,
        state: TaskStateChange,
        #[serde(default)]
        reason: String,
    },
    #[serde(rename = "message.queued")]
    MessageQueued {
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        /// What the message is for, when a command sends one with a
        /// fixed meaning: `plan` for `plan request`, `dispatch` for
        /// `dispatch`. Plain `tell`/`ask` leave it unset — the stage
        /// reads it to know when the writer is wanted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        /// The seq of the source event a stage-generated notice
        /// relays, so a notice is owed only while no message carries
        /// its source's seq — a stage restart repeats nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_seq: Option<u64>,
        /// The studio a Hollywood-bound line is about, when scoped.
        /// Additive: ledgers written before this field replay unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<String>,
        /// The studio role a stage-initiated `consult` is for (`"for"` in
        /// JSON). Additive: ledgers written before this field replay
        /// unchanged.
        #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
        for_role: Option<String>,
        /// Permission-prompt advice linked to the prompt's attention.
        /// Present only on an ask-purpose message to the user. Additive:
        /// ledgers written before this field replay unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<PromptAdvice>,
    },
    /// `target` is the seq of the `message.queued` event.
    #[serde(rename = "message.delivered")]
    MessageDelivered { target: u64 },
    /// `message.dropped` (S9d): a queued notice's source no longer
    /// stands — recorded instead of sent, with `reason` naming the
    /// rule that caught it. `target` is the `message.queued` seq.
    #[serde(rename = "message.dropped")]
    MessageDropped { target: u64, reason: String },
    #[serde(rename = "report.sent")]
    ReportSent {
        to: String,
        node: String,
        file: String,
    },
    #[serde(rename = "attention.raised")]
    AttentionRaised {
        role: String,
        reason: String,
        #[serde(default)]
        detail: String,
        /// A `permission prompt` the director may not answer (S9b):
        /// the stage flagged the saved screen on the `BACKLOT_*`
        /// identity variables or environment-clearing env flags, so
        /// the attention is the user's. Absent on old logs.
        #[serde(default, skip_serializing_if = "is_false")]
        needs_user: bool,
        /// Canonical `<runner>:<label>` account when `reason == "rate limited"`.
        /// Absent on older logs and non-rate-limit attentions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// Unclamped epoch ms when the quota is expected to reset, when known
        /// on `reason == "rate limited"`. Absent on older logs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_at_ms: Option<u64>,
    },
    /// `attention.escalated`: the same open attention becomes the
    /// person's — one stall keeps one attention rather than a close
    /// plus a fresh raise. `detail` replaces the display detail.
    #[serde(rename = "attention.escalated")]
    AttentionEscalated { target: u64, detail: String },
    /// `target` is the seq of the `attention.raised` event.
    #[serde(rename = "attention.cleared")]
    AttentionCleared {
        target: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `stage.answered`: the stage answered a dialog on a role's
    /// screen itself — keys the user never saw, so the ledger names
    /// who pressed them. Bookkeeping, not an attention: it feeds no
    /// `!N` count, no digest and no notice, and it needs no clearing.
    #[serde(rename = "stage.answered")]
    StageAnswered {
        role: String,
        /// Which dialog was answered — [`FOLDER_TRUST`] today.
        dialog: String,
        /// The key the answer went out as (`enter` accepts).
        key: String,
        /// The working directory the dialog was answered in.
        cwd: String,
    },
    /// `ask.answered`: the stage saw `role` start a new turn in its
    /// terminal with nothing sent to it since the queued `tell user`
    /// at `target`. Clears `RoleSummary.asks` while keeping the
    /// question in `StudioSummary.exchange`.
    #[serde(rename = "ask.answered")]
    AskAnswered { role: String, target: u64 },
    /// `ask.acknowledged`: the user marked the open question at
    /// `target` seen without answering it. Clears
    /// `RoleSummary.asks` while keeping the question in the exchange.
    #[serde(rename = "ask.acknowledged")]
    AskAcknowledged { role: String, target: u64 },
    /// `role.refused`: an outward-action shim or git hook refused a
    /// command run by a role (D3) or routed it to a user card.
    #[serde(rename = "role.refused")]
    RoleRefused {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        command: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
        #[serde(default, skip_serializing_if = "RefusalDisposition::is_default")]
        disposition: RefusalDisposition,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hosts: Vec<String>,
    },
    /// `outward.requested`: a role explicitly asked the person to run a
    /// carded outward write via `backlot ask --run` (push-perms spec §2.2),
    /// or asked for remote host access via `backlot ask --remote`.
    #[serde(rename = "outward.requested")]
    OutwardRequested {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        command: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hosts: Vec<String>,
    },
    /// `outward.completed`: the stage recorded completion, denial, or
    /// staleness of a carded outward action (`by: stage`).
    #[serde(rename = "outward.completed")]
    OutwardCompleted {
        card: u64,
        source_seq: u64,
        outcome: OutwardOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        output_tail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_file: Option<String>,
    },
    /// `role.progress`: a role's optional one-line step update (D5).
    #[serde(rename = "role.progress")]
    RoleProgress {
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        text: String,
        /// `kind` is the event's own serde tag, so the note's kind is
        /// spelled `progress_kind` on the wire (like `plan_kind` and
        /// `task_kind`). The default `note` is never written.
        #[serde(default, skip_serializing_if = "ProgressKind::is_note")]
        progress_kind: ProgressKind,
    },
    /// `permit.granted`: the person remembered an allowed prompt as a
    /// narrow rule. `role` is set exactly on `scope == role` and holds
    /// the fixed role, `hollywood`, or the actor candidate name.
    #[serde(rename = "permit.granted")]
    PermitGranted {
        id: String,
        scope: PermitScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        permit_kind: PermitKind,
        rule: String,
        #[serde(default, skip_serializing_if = "is_false")]
        outward: bool,
        from: u64,
        runner: String,
    },
    /// `permit.revoked`: the person withdrew a remembered grant.
    #[serde(rename = "permit.revoked")]
    PermitRevoked { id: String, reason: String },
    /// `permit.used`: the stage auto-answered a covered prompt instead
    /// of raising an attention. `grants` names the grant ids used.
    #[serde(rename = "permit.used")]
    PermitUsed { grants: Vec<String>, role: String },
    /// `role.approval`: a permission-prompt decision (D9). Refused
    /// unless `role` has an open `permission prompt` attention.
    #[serde(rename = "role.approval")]
    RoleApproval {
        role: String,
        decision: ApprovalDecision,
    },
    /// `studio.finished`: the producer or user ended the studio.
    /// Refused while any task is not terminal. From here on only
    /// explicitly reopened people are desired.
    #[serde(rename = "studio.finished")]
    StudioFinished {
        #[serde(default)]
        reason: String,
    },
    /// `studio.reopened`: the person reopened a finished studio. Recs
    /// and cast changes work again, and the fixed seats are wanted as
    /// before. The `studio.finished` record stays in the log — it is
    /// the past, and a question it answered stays answered.
    #[serde(rename = "studio.reopened")]
    StudioReopened {
        #[serde(default)]
        reason: String,
        /// The `c<n>` marker a card's execution carries, so a restart
        /// between the append and `card.done` repeats nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<String>,
    },
    /// `studio.deleted`: the user archived the finished studio's
    /// ledger directory under `archive/<id>-<stamp>`.
    #[serde(rename = "studio.deleted")]
    StudioDeleted { archive: String },
    /// `design.opened`: opens Round 1 (or `--suggest-skip`, or Round `N+1` from `waiting_user`).
    #[serde(rename = "design.opened")]
    DesignOpened {
        version: u32,
        round: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        suggest_skip: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        doc_file: String,
    },
    /// `design.entry`: appends one immutable slot entry (`proposal`, `buildability`, `summary`, `user_input`, `supplement`).
    #[serde(rename = "design.entry")]
    DesignEntry {
        version: u32,
        round: u32,
        slot: DesignSlot,
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<EntrySource>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refs: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        questions: Vec<DesignQuestion>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<CheckDecl>,
    },
    /// `design.signed`: user-only sign-off (`approved` or `skipped`) for the current requirement version.
    #[serde(rename = "design.signed")]
    DesignSigned {
        version: u32,
        round: u32,
        mode: SignMode,
        doc_file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Explicit line stop raised by a studio role or the user: freezes new
    /// `task.cast` dispatches without killing or pausing running tasks.
    #[serde(rename = "studio.halted")]
    StudioHalted { reason: String },
    /// Explicit line stop cleared by the director, producer, or user.
    #[serde(rename = "studio.resumed")]
    StudioResumed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        false_positive: bool,
    },
    /// `studio.coach`: mute or unmute Hollywood coaching on this studio.
    /// Person-only; reduced into `StudioState::coach_muted`.
    #[serde(rename = "studio.coach")]
    StudioCoach {
        muted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `task.supervised`: explicitly marks a task for supervision under `review = "requested"`.
    #[serde(rename = "task.supervised")]
    TaskSupervised { task: String },
    /// `supervision.started`: stage created and cast the audit task for a pending accept.
    #[serde(rename = "supervision.started")]
    SupervisionStarted {
        task: String,
        delivery: u32,
        review_seq: u64,
        audit_task: String,
    },
    /// `supervision.retry`: stage retried a failed supervision audit attempt.
    #[serde(rename = "supervision.retry")]
    SupervisionRetry {
        task: String,
        delivery: u32,
        audit_task: String,
        reason: String,
    },
    /// `supervision.verdict`: audit actor delivers `pass` or `changes_requested` on an audit task.
    #[serde(rename = "supervision.verdict")]
    SupervisionVerdict {
        task: String,
        verdict: AuditVerdict,
        report: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<Finding>,
        /// Low-severity polish the auditor accepted alongside `Pass`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        follow_ups: Vec<FollowUpSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
    /// `supervision.skipped`: stage completes the pending accept after audit abandon/twice-failure.
    #[serde(rename = "supervision.skipped")]
    SupervisionSkipped {
        task: String,
        delivery: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audit_task: Option<String>,
        reason: String,
    },
    /// `task.disputed`: director disputes a `changes-requested` audit verdict once per audit.
    #[serde(rename = "task.disputed")]
    TaskDisputed {
        task: String,
        delivery: u32,
        audit_task: String,
        reason: String,
    },
    /// `dispute.decided`: person upholds (rework) or overrules (accept completes) a dispute.
    #[serde(rename = "dispute.decided")]
    DisputeDecided {
        task: String,
        delivery: u32,
        audit_task: String,
        decision: DisputeDecision,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `studio.held`: hold a studio's READY-to-finish needs-you row until
    /// new work arrives (`task.created`, `req.version`, `studio.reopened`),
    /// `studio.unheld`, or `studio.finished`. User or Hollywood only.
    #[serde(rename = "studio.held")]
    StudioHeld {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `studio.unheld`: clear `studio.held` immediately. User or Hollywood only.
    #[serde(rename = "studio.unheld")]
    StudioUnheld {},
    /// `studio.parked`: the fixed seats were deliberately closed while
    /// the studio was quiet. `quiet_since_ms` is the measured quiet
    /// window's start for the stage's automatic park; manual parks may
    /// omit it and carry `reason` instead.
    #[serde(rename = "studio.parked")]
    StudioParked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quiet_since_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `studio.unparked`: producer and director are wanted as fixed
    /// seats again. `cause` names the ledger condition that ended the
    /// park (`task.created`, `next step`, `manual`, ...).
    #[serde(rename = "studio.unparked")]
    StudioUnparked {
        cause: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Freeze an immutable read-only file into `<studio>/artifacts/` (`0444`).
    #[serde(rename = "artifact.frozen")]
    ArtifactFrozen {
        id: String,
        sha256: String,
        file: String,
        #[serde(rename = "artifact_kind")]
        kind: ArtifactKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_task: Option<String>,
        size_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Studio-wide evidence protection paths and per-requirement evidence run budget.
    #[serde(rename = "studio.policy")]
    StudioPolicy {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        protected_paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence_budget_per_req: Option<u32>,
    },
    /// Per-task evidence protection paths, delivery persistence policy,
    /// preflight check binding, and required frozen input artifacts.
    #[serde(rename = "task.policy")]
    TaskPolicy {
        task: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        protect_paths: Vec<String>,
        #[serde(default, skip_serializing_if = "EvidencePolicy::is_none")]
        evidence_policy: EvidencePolicy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preflight_check: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        required_artifacts: Vec<String>,
    },
    /// Evidence artifacts / VCS paths persisted alongside a delivery.
    #[serde(rename = "delivery.evidence")]
    DeliveryEvidence {
        task: String,
        delivery: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence_artifacts: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence_paths: Vec<String>,
    },
    /// Offline preflight check passed on a clean worktree pinned to `head_commit`.
    #[serde(rename = "evidence.preflight_passed")]
    EvidencePreflightPassed {
        task: String,
        check_name: String,
        head_commit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_path: Option<String>,
    },
    /// One consumed live evidence run attempt for `(task, requirement_version)`.
    #[serde(rename = "evidence.run_recorded")]
    EvidenceRunRecorded {
        task: String,
        requirement_version: u32,
        run_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permit_id: Option<String>,
        attempt: u32,
        head_commit: String,
        outcome: EvidenceOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Usage cap and fix-gated retry rules attached to an existing `permit.granted`.
    #[serde(rename = "permit.constraints")]
    PermitConstraints {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_uses: Option<u32>,
        #[serde(default, skip_serializing_if = "is_false")]
        retry_after_fix: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        evidence_run: bool,
        /// Invocations already consumed at grant time (e.g. `1` when granting
        /// alongside a live `role.approval` that executes attempt 1 now).
        #[serde(default, skip_serializing_if = "crate::permit::is_zero_u32")]
        initial_uses: u32,
    },
    /// `target` is the seq of the event being corrected; `set` holds
    /// the changed fields. The earlier event stays in the log.
    #[serde(rename = "correction")]
    Correction {
        target: u64,
        reason: String,
        set: BTreeMap<String, String>,
    },
    /// Read-only placeholder for a valid line with `v <= LEDGER_VERSION`
    /// whose `kind` was added by a newer backlot.
    #[serde(skip)]
    Unknown { raw_kind: String },
}

/// `skip_serializing_if` for a bool flag that only carries meaning
/// when set — an unset flag writes nothing, and old logs with no
/// field deserialize `false`.
pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// Default rework cap per task (design.md "Stop conditions").
pub fn default_rework_cap() -> u32 {
    2
}

/// Default stall limit in seconds (design.md "Watching agents").
pub fn default_stall_limit_s() -> u32 {
    600
}

/// Seconds an owed step's owner may idle before one nudge (S9a).
pub fn default_nudge_after_s() -> u32 {
    180
}

/// Seconds a delivered nudge may go unanswered before the `owed`
/// attention (S9a).
pub fn default_escalate_after_s() -> u32 {
    600
}

/// The studio-wide actor cap when the cast does not set one — actors
/// playing at once, fixed roles never counting.
pub fn default_max_actors() -> u32 {
    4
}

impl EventKind {
    /// The wire name, identical to the serde tag (`"unknown"` for [`EventKind::Unknown`]).
    pub fn name(&self) -> &'static str {
        match self {
            EventKind::StudioCreated { .. } => "studio.created",
            EventKind::StudioCast { .. } => "studio.cast",
            EventKind::StudioMemberAdded { .. } => "studio.member_added",
            EventKind::StudioConverted { .. } => "studio.converted",
            EventKind::StudioKindSet { .. } => "studio.kind",
            EventKind::StudioWorker { .. } => "studio.worker",
            EventKind::RoleStarted { .. } => "role.started",
            EventKind::RoleLost { .. } => "role.lost",
            EventKind::RoleResumed { .. } => "role.resumed",
            EventKind::RoleClosed { .. } => "role.closed",
            EventKind::RoleSession { .. } => "role.session",
            EventKind::RoleRecast { .. } => "role.recast",
            EventKind::RoleReopen { .. } => "role.reopen",
            EventKind::RoleRelease { .. } => "role.release",
            EventKind::RoleRestart { .. } => "role.restart",
            EventKind::ReqVersion { .. } => "req.version",
            EventKind::PlanPublished { .. } => "plan.published",
            EventKind::TaskCreated { .. } => "task.created",
            EventKind::TaskTier { .. } => "task.tier",
            EventKind::TaskCast { .. } => "task.cast",
            EventKind::TaskPriority { .. } => "task.priority",
            EventKind::TaskDelivered { .. } => "task.delivered",
            EventKind::TaskReviewed { .. } => "task.reviewed",
            EventKind::TaskChecked { .. } => "task.checked",
            EventKind::TaskFinding { .. } => "task.finding",
            EventKind::TaskState { .. } => "task.state",
            EventKind::MessageQueued { .. } => "message.queued",
            EventKind::MessageDelivered { .. } => "message.delivered",
            EventKind::MessageDropped { .. } => "message.dropped",
            EventKind::ReportSent { .. } => "report.sent",
            EventKind::AttentionRaised { .. } => "attention.raised",
            EventKind::AttentionEscalated { .. } => "attention.escalated",
            EventKind::AttentionCleared { .. } => "attention.cleared",
            EventKind::StageAnswered { .. } => "stage.answered",
            EventKind::AskAnswered { .. } => "ask.answered",
            EventKind::AskAcknowledged { .. } => "ask.acknowledged",
            EventKind::RoleRefused { .. } => "role.refused",
            EventKind::OutwardRequested { .. } => "outward.requested",
            EventKind::OutwardCompleted { .. } => "outward.completed",
            EventKind::RoleProgress { .. } => "role.progress",
            EventKind::PermitGranted { .. } => "permit.granted",
            EventKind::PermitRevoked { .. } => "permit.revoked",
            EventKind::PermitUsed { .. } => "permit.used",
            EventKind::RoleApproval { .. } => "role.approval",
            EventKind::StudioFinished { .. } => "studio.finished",
            EventKind::StudioReopened { .. } => "studio.reopened",
            EventKind::StudioDeleted { .. } => "studio.deleted",
            EventKind::DesignOpened { .. } => "design.opened",
            EventKind::DesignEntry { .. } => "design.entry",
            EventKind::DesignSigned { .. } => "design.signed",
            EventKind::StudioHalted { .. } => "studio.halted",
            EventKind::StudioResumed { .. } => "studio.resumed",
            EventKind::StudioCoach { .. } => "studio.coach",
            EventKind::TaskSupervised { .. } => "task.supervised",
            EventKind::SupervisionStarted { .. } => "supervision.started",
            EventKind::SupervisionRetry { .. } => "supervision.retry",
            EventKind::SupervisionVerdict { .. } => "supervision.verdict",
            EventKind::SupervisionSkipped { .. } => "supervision.skipped",
            EventKind::TaskDisputed { .. } => "task.disputed",
            EventKind::DisputeDecided { .. } => "dispute.decided",
            EventKind::StudioHeld { .. } => "studio.held",
            EventKind::StudioUnheld { .. } => "studio.unheld",
            EventKind::StudioParked { .. } => "studio.parked",
            EventKind::StudioUnparked { .. } => "studio.unparked",
            EventKind::ArtifactFrozen { .. } => "artifact.frozen",
            EventKind::StudioPolicy { .. } => "studio.policy",
            EventKind::TaskPolicy { .. } => "task.policy",
            EventKind::DeliveryEvidence { .. } => "delivery.evidence",
            EventKind::EvidencePreflightPassed { .. } => "evidence.preflight_passed",
            EventKind::EvidenceRunRecorded { .. } => "evidence.run_recorded",
            EventKind::PermitConstraints { .. } => "permit.constraints",
            EventKind::Correction { .. } => "correction",
            EventKind::Unknown { .. } => "unknown",
        }
    }

    /// The wire name, returning the original `raw_kind` for [`EventKind::Unknown`].
    pub fn raw_name(&self) -> &str {
        match self {
            EventKind::Unknown { raw_kind } => raw_kind.as_str(),
            other => other.name(),
        }
    }
}

/// The ledger schema version stamped on every `events.jsonl` line
/// (P4a). Lines from before versioning are v1 lines — serde's
/// `default_ledger_version` reads them as such — and a line stamped
/// newer is refused by the `migrate` module, never silently read.
pub const LEDGER_VERSION: u32 = 1;

/// `serde(default)` for the `v` envelope field: absent means a
/// pre-versioning line, which is a v1 line.
pub fn default_ledger_version() -> u32 {
    LEDGER_VERSION
}

/// An event as appended to the log.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    /// Ledger schema version — always written.
    #[serde(default = "default_ledger_version")]
    pub v: u32,
    pub seq: u64,
    pub ts_ms: u64,
    pub by: EventBy,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// An event before sequencing: the store assigns `seq` and `ts_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewEvent {
    pub by: EventBy,
    #[serde(flatten)]
    pub kind: EventKind,
}

impl NewEvent {
    pub fn new(by: EventBy, kind: EventKind) -> Self {
        NewEvent { by, kind }
    }

    /// Stamp with the seq assigned under the append lock.
    pub fn stamp(self, seq: u64, ts_ms: u64) -> Event {
        Event {
            v: LEDGER_VERSION,
            seq,
            ts_ms,
            by: self.by,
            kind: self.kind,
        }
    }
}
