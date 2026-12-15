//! The reduced studio state's types. Folding lives in `reduce`; the
//! `apply`/`replay`/`reduce_task` names are re-exported here so the
//! `state::` path keeps working.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::correct::SeqTarget;
use crate::event::*;
use crate::follow_up::FollowUpSpec;

pub use crate::reduce::{apply, replay};
pub use crate::task_reduce::reduce_task;

/// Studio configuration from `studio.created`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioConfig {
    pub title: String,
    /// The bound path (D4): the repository itself, the workspace
    /// directory, or the plain directory.
    pub repo: String,
    /// Workspace member repositories, as absolute paths — empty unless
    /// the bound path is a workspace (D4, D10).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// Bound with no git at all: every role shares `repo`, no
    /// worktree isolation (D4, D10).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_git: bool,
    pub mode: StudioMode,
    pub roles: RoleConfigs,
    pub candidates: Vec<Candidate>,
    pub rework_cap: u32,
    /// Seconds a live role's unchanged screen counts as a stall.
    pub stall_limit_s: u32,
    /// Seconds an owed step's owner may idle before the nudge.
    #[serde(default = "default_nudge_after_s")]
    pub nudge_after_s: u32,
    /// Seconds a delivered nudge may go unanswered before escalation.
    #[serde(default = "default_escalate_after_s")]
    pub escalate_after_s: u32,
    /// Environment variable names passed to every stage-run check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check_env: Vec<String>,
    /// The checks the stage runs on each delivery, in declared order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckDecl>,
    /// The optional per-task running budget in seconds (S9e).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_budget_s: Option<u32>,
    /// Runner name → maximum live roles in this studio (S9e).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limits: BTreeMap<String, u32>,
    /// Role kind → compaction threshold in tokens (`[compaction]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub compaction: BTreeMap<String, u32>,
    /// Seconds of quiet before the stage parks the idle fixed seats;
    /// zero disables automatic parking.
    #[serde(default = "crate::park::default_park_after_s")]
    pub park_after_s: u32,
    /// At most this many actors live at once; fixed roles never count.
    #[serde(default = "default_max_actors")]
    pub max_actors: u32,
    /// Studio outward push policy and recorded remote URLs.
    #[serde(default, skip_serializing_if = "PushPolicy::is_default")]
    pub push: PushPolicy,
    /// Opening design gate policy; absent on old logs reads as `Off`.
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
    /// The machine the studio's roles run on (B4). `None` — the default
    /// and every ledger written before B4 — is the hub. A named machine
    /// launches its role terminals there and addresses them
    /// `machine/t7`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// A machine studio's base directory on its machine (B4 decision 1):
    /// `<XDG_STATE_HOME:-$HOME/.local/state>/backlot/remote/<studio>/`.
    /// It holds the work areas, the role dirs, the hooks, the prompts
    /// and `signals.jsonl`; the ledger and the summary stay on the hub.
    /// `None` for a hub studio and for a machine studio before its base
    /// is first found — the stage records it in a `studio.worker` event,
    /// and a replay reads it back without calling the machine again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_dir: Option<String>,
}

/// Task lifecycle (ledger.md task-state diagram). `Running` covers the
/// diagram's `cast` edge: casting dispatches the task to the actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Created,
    Running,
    Delivered,
    PendingSupervision,
    Accepted,
    PartiallyAccepted,
    Paused,
    Blocked,
    Abandoned,
    AtCap,
    TakenOver,
}

impl TaskStatus {
    /// States a task never leaves under its own events.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Accepted
                | TaskStatus::PartiallyAccepted
                | TaskStatus::Abandoned
                | TaskStatus::TakenOver
        )
    }
}

/// Frozen immutable studio artifact recorded by `artifact.frozen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRecord {
    pub id: String,
    pub sha256: String,
    pub file: String,
    pub kind: ArtifactKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task: Option<String>,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub by: String,
    pub seq: u64,
    pub ts_ms: u64,
}

/// Offline preflight pass pinned to one clean `head_commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePreflightRecord {
    pub task: String,
    pub check_name: String,
    pub head_commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
    pub by: String,
    pub seq: u64,
    pub ts_ms: u64,
}

/// One consumed live evidence run attempt recorded in `evidence.run_recorded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRunRecord {
    pub task: String,
    pub requirement_version: u32,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permit_id: Option<String>,
    pub attempt: u32,
    pub head_commit: String,
    pub outcome: EvidenceOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub by: String,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReqRecord {
    pub version: u32,
    pub file: String,
    pub summary: String,
    pub seq: u64,
    #[serde(default)]
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanRecord {
    pub plan_kind: PlanKind,
    pub file: String,
    pub requirement_version: u32,
    pub seq: u64,
    #[serde(default)]
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastRecord {
    pub candidate: String,
    pub actor: ActorIdentity,
    pub reason: String,
    /// The display priority this cast set, when it set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Whether this cast knowingly overrode the tier rule. Old logs
    /// carry no field and read false.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub tier_override: bool,
    /// Who recorded the cast (`by.role`); a light-path producer cast
    /// routes the task's delivery notice to the producer. Empty on
    /// logs that predate the field.
    #[serde(default)]
    pub by: String,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveryRecord {
    pub n: u32,
    pub actor: ActorIdentity,
    pub commits: String,
    pub report: String,
    pub requirement_version: u32,
    pub checks: Vec<Check>,
    /// Runner-reported token/cost figures (P4a); absent when the
    /// delivery carried none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    /// Frozen artifact ids persisted with this delivery (`delivery.evidence`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_artifacts: Vec<String>,
    /// Evidence paths verified/persisted with this delivery (`delivery.evidence`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_paths: Vec<String>,
    pub seq: u64,
    pub ts_ms: u64,
}

/// A `task.checked` record: one stage run of one declared check on
/// one delivery — kept apart from the actor-reported `checks` the
/// delivery itself carries (S9b part 2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckedRecord {
    pub delivery: u32,
    pub name: String,
    /// The exit code; `None` when a signal killed the run or it
    /// never started — either way not a pass.
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_failed: Option<String>,
    /// The capped log under `checks/` in the studio dir.
    pub output: String,
    pub duration_ms: u64,
    pub seq: u64,
    pub ts_ms: u64,
}

impl CheckedRecord {
    /// A check passes only on a clean exit with no timeout and no failed `expect`.
    pub fn passed(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out && self.expect_failed.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub delivery: u32,
    pub reviewer: String,
    pub verdict: Verdict,
    #[serde(default)]
    pub conclusion: String,
    /// `#[serde(default)]` on `conclusion` and `findings`: the default
    /// `status --json` leaves a superseded review's conclusion and settled
    /// reviews' findings out (only `findings_count` stays).
    #[serde(default)]
    pub findings: Vec<Finding>,
    pub upstream_changes: Vec<UpstreamChange>,
    /// Low-severity polish accepted with this review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<FollowUpSpec>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supervised: bool,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditTarget {
    pub task: String,
    pub delivery: u32,
    pub review_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingSupervision {
    pub delivery: u32,
    pub delivery_seq: u64,
    pub review_seq: u64,
    pub verdict: Verdict,
    pub conclusion: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream_changes: Vec<UpstreamChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_task: Option<String>,
    #[serde(default)]
    pub audit_failures: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisionOutcome {
    pub audit_task: String,
    pub delivery: u32,
    pub review_seq: u64,
    pub verdict: AuditVerdict,
    pub verdict_seq: u64,
    pub report: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub disputed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_decision: Option<DisputeDecision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupervisionStep {
    Passed,
    ChangesRequested,
    Skipped,
    Disputed,
    DisputeUphold,
    DisputeOverrule,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisionEventRecord {
    pub step: SupervisionStep,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditReportRecord {
    pub verdict: AuditVerdict,
    pub report: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    /// Low-severity polish accepted with this audit verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<FollowUpSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateChangeRecord {
    pub state: TaskStateChange,
    pub reason: String,
    /// Role that recorded it (the event's `by`).
    #[serde(default)]
    pub by: String,
    /// The status a `resumed` restored — `Running` when the actor
    /// should carry on. `reduce_task` fills it during replay, so
    /// `None` only ever marks a non-resume change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_to: Option<TaskStatus>,
    pub seq: u64,
    pub ts_ms: u64,
}

/// A `task.finding` record: defects reported outside the review loop,
/// attributed to whoever made `delivery`. A defect id already seen on
/// the task keeps its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindingRecord {
    pub delivery: u32,
    /// Role that recorded it (the event's `by`).
    pub by: String,
    pub findings: Vec<Finding>,
    pub seq: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub task_kind: String,
    /// Requirement version the task was dispatched under (its pin).
    pub requirement_version: u32,
    pub acceptance: String,
    pub dependencies: Vec<String>,
    pub status: TaskStatus,
    /// The status `paused` suspended, restored by `resumed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_from: Option<TaskStatus>,
    /// `changes_requested` reviews so far.
    pub rework_rounds: u32,
    /// Display priority (D11): panel order only, never scheduling.
    #[serde(default)]
    pub priority: Priority,
    /// Difficulty tier set before casting. Absent means untiered and
    /// keeps the pre-tier casting behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast: Option<CastRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub casts: Vec<CastRecord>,
    #[serde(default)]
    pub deliveries: Vec<DeliveryRecord>,
    /// `task.checked` records, in log order — the stage's results,
    /// separate from each delivery's actor-reported `checks`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checked: Vec<CheckedRecord>,
    #[serde(default)]
    pub reviews: Vec<ReviewRecord>,
    /// Defects reported by `task.finding` events, in log order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finding_reports: Vec<FindingRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_changes: Vec<StateChangeRecord>,
    pub created_seq: u64,
    pub created_ts_ms: u64,
    /// Who recorded the `task.created` (`by.role`) — the role an
    /// uncast task's cast step is owed to. Empty on logs that
    /// predate the field.
    #[serde(default)]
    pub created_by: String,
    pub last_ts_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_ts_ms: Option<u64>,
    /// The seq of the event that took the task terminal — the key
    /// of the step that follows it. `None` on logs that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_seq: Option<u64>,
    /// The task's first actor `role.started` — the budget clock's
    /// origin (S9e): a cast that waits on a runner cap accrues
    /// nothing before it, and a recast does not rewind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_started_ms: Option<u64>,
    /// Marked for supervision under `review = "requested"` (`task.supervised`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supervised: bool,
    /// When this task is an automated supervision audit, points at `(task, delivery, review_seq)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_for: Option<AuditTarget>,
    /// The accepted task this follow-up was carved out of (`-fu<n>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_for: Option<String>,
    /// Active pending supervision episode while waiting on audit or dispute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_supervision: Option<PendingSupervision>,
    /// Most recent supervision outcome (including audit findings and any dispute state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_supervision: Option<SupervisionOutcome>,
    /// Supervision lifecycle events on this build task (`seq`, `ts_ms`, `step`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supervision_events: Vec<SupervisionEventRecord>,
    /// Audit task ids already disputed once (enforces one dispute per audit).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub disputed_audits: std::collections::BTreeSet<String>,
    /// Delivered verdicts recorded when this task is a supervision audit task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audit_verdicts: Vec<AuditReportRecord>,
    /// Per-task repo-relative globs protected against agent deletion/overwrite.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protect_paths: Vec<String>,
    /// Delivery evidence persistence gate (`none`, `vcs`, or `artifact`).
    #[serde(default, skip_serializing_if = "EvidencePolicy::is_none")]
    pub evidence_policy: EvidencePolicy,
    /// Optional declared check name that must pass on clean `HEAD` before evidence runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight_check: Option<String>,
    /// Frozen studio artifact ids/names required before evidence runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_artifacts: Vec<String>,
}

impl Task {
    /// Whether this task is a read-only audit (`audit` kind or `readonly` cast).
    pub fn is_readonly_or_audit(&self) -> bool {
        self.task_kind == "audit"
            || self
                .cast
                .as_ref()
                .is_some_and(|c| c.actor.permission_profile == "readonly")
    }

    /// Unfinished work whose pin is older than `current`.
    pub fn is_behind(&self, current: u32) -> bool {
        !self.status.is_terminal() && self.requirement_version < current
    }

    /// Whether this task is work the design signed at `signed_seq`
    /// (for `design_version`) still owes.
    ///
    /// A task created after the sign — or pinned to the signed version
    /// — counts, except for automated work the sign itself did not
    /// ask for: a stage-created supervision audit (`audit_for`, with
    /// `task_kind == "audit"` and `created_by == "stage"` as the
    /// fallback) and a cross-version auto follow-up (`follow_up_for`
    /// pinned behind `design_version`). A formal audit the person or
    /// director created and a follow-up pinned to the signed version
    /// still count.
    pub fn counts_as_post_sign_work(&self, signed_seq: u64, design_version: u32) -> bool {
        (self.created_seq > signed_seq || self.requirement_version == design_version)
            && self.audit_for.is_none()
            && !(self.task_kind == "audit" && self.created_by == "stage")
            && !(self.follow_up_for.is_some() && self.requirement_version < design_version)
    }

    pub fn review_of(&self, delivery: u32) -> Option<&ReviewRecord> {
        self.reviews.iter().find(|r| r.delivery == delivery)
    }

    /// The stage-check records on `delivery`, in log order.
    pub fn checked_of(&self, delivery: u32) -> impl Iterator<Item = &CheckedRecord> {
        self.checked.iter().filter(move |c| c.delivery == delivery)
    }

    /// Declared checks with no `task.checked` record on `delivery`
    /// yet, in declaration order.
    pub fn checks_missing(&self, delivery: u32, declared: &[CheckDecl]) -> Vec<String> {
        declared
            .iter()
            .filter(|c| !self.checked_of(delivery).any(|r| r.name == c.name))
            .map(|c| c.name.clone())
            .collect()
    }

    /// Declared checks recorded as not passing on `delivery` — a
    /// nonzero exit, a signal or a timeout — in declaration order.
    pub fn checks_failed(&self, delivery: u32, declared: &[CheckDecl]) -> Vec<String> {
        declared
            .iter()
            .filter(|c| {
                self.checked_of(delivery)
                    .any(|r| r.name == c.name && !r.passed())
            })
            .map(|c| c.name.clone())
            .collect()
    }

    /// Who the task's review-side obligations go to: `producer`
    /// when the producer cast it — the light path has no director —
    /// and the director in every other case.
    pub fn reviewer(&self) -> &'static str {
        match self.cast.as_ref().map(|c| c.by.as_str()) {
            Some("producer") => "producer",
            _ => "director",
        }
    }

    /// Dependencies still open (S9e): not `accepted` or
    /// `partially-accepted` — a name no task carries counts as open
    /// too, so a bad correction keeps the gate shut. The cast
    /// refusal and the `waits for` status marker read the same list.
    pub fn open_dependencies<'s>(&'s self, state: &'s StudioState) -> Vec<&'s str> {
        self.dependencies
            .iter()
            .filter(|d| {
                !matches!(
                    state.tasks.get(d.as_str()).map(|t| t.status),
                    Some(TaskStatus::Accepted | TaskStatus::PartiallyAccepted)
                )
            })
            .map(String::as_str)
            .collect()
    }
}

/// Where a recorded role stands: `live` while its terminal should be
/// up, `lost` when it vanished unexpectedly, `closed` after the stage
/// released it on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleLifecycle {
    Live,
    Lost,
    Closed,
}

/// A `role.restart` the stage still owes (L2): stop the role's
/// terminal, then launch it again under the same identity — resuming
/// the recorded session, or `fresh` starting a new one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestartRequest {
    /// The `role.restart` event's seq.
    pub seq: u64,
    /// Start a new session instead of resuming the recorded one.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub fresh: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RoleState {
    /// True while the role should have a live terminal.
    pub live: bool,
    /// The stage released this role on purpose (`role.closed`); the
    /// person stays listed and resumable — `actor` and `session_id`
    /// are kept. A later `role.started`/`role.resumed` clears it.
    #[serde(default)]
    pub closed: bool,
    /// Why the current closed state was recorded (`role.closed`).
    /// Rebuilt from the ledger; old serialized states simply lack it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_reason: Option<String>,
    /// `role.reopen` asked for this closed person back (R19): the
    /// stage keeps it desired with a resume until `role.release` or
    /// `role.closed` clears the hold. A resumed role stays held — the
    /// hold is what keeps it desired once live.
    #[serde(default)]
    pub held: bool,
    /// When the current lifecycle state began.
    #[serde(default)]
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Every `role.lost` timestamp — the resume guard's crash-loop
    /// history, kept so a stage restart does not lose the count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub losses: Vec<u64>,
    /// Every `role.closed` timestamp with reason `restarted` — the
    /// restart budget gate's history, rebuilt from the ledger like
    /// `losses`, so a stage restart does not lose the count. A later
    /// start or resume does not clear it; the gate's window filter
    /// decides relevance. Bounded during reduction.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restarts: Vec<u64>,
    /// The seq of the `role.resumed` with reason `recovered`, while
    /// the recovered notice is owed — any other resume or start
    /// clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_seq: Option<u64>,
    /// The last recorded SHA-256 hex of the role's rendered prompt —
    /// `role.started`'s or `role.resumed`'s. A resume compares its own
    /// render against it to tell whether the prompt changed. Absent on
    /// ledgers written before resumes carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_hash: Option<String>,
    /// Ledger `seq` when the role's current runner session began (`role.started` / `role.resumed`).
    #[serde(default)]
    pub session_seq: u64,
    /// When the stage last answered a dialog on this role's screen
    /// (`stage.answered`) — the drawer's `trust answered by stage`
    /// line. Bookkeeping only: no attention, nothing to clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_answer_ms: Option<u64>,
    /// A `role.restart` the stage still owes this role — cleared by
    /// the `role.closed` (reason `restarted`) that carries it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<RestartRequest>,
    /// The newest time the stage restarted the role in place — the
    /// `restarted` word the summary and Hollywood show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted_ms: Option<u64>,
    /// The role's last one-line progress note from the ledger (`role.progress`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<crate::progress::RoleProgress>,
    /// The role's newest progress notes, newest first — filled in for
    /// `status --json` only; the persisted reduced state leaves it empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_progress: Vec<crate::progress::RoleProgress>,
    /// Live deepest descendant process (`status --json` overlay only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<crate::progress::RoleRunning>,
}

impl RoleState {
    /// Live, lost or closed — never more than one.
    pub fn lifecycle(&self) -> RoleLifecycle {
        if self.live {
            RoleLifecycle::Live
        } else if self.closed {
            RoleLifecycle::Closed
        } else {
            RoleLifecycle::Lost
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub seq: u64,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `plan`, `dispatch` or `nudge` when the message carries a fixed
    /// meaning; unset for `tell`/`ask`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// For a stage-generated notice, the seq of the source event it
    /// relays — the dedup key that keeps a restart from repeating it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_seq: Option<u64>,
    /// For a stage-initiated `consult`, the studio role it is for
    /// (`"for"` in JSON).
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub for_role: Option<String>,
    /// Permission-prompt advice when this ask is linked to a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<crate::event::PromptAdvice>,
    pub delivered: bool,
    /// `message.dropped` landed: a queued message skipped at send time
    /// — never pending again.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub dropped: bool,
    /// Reason recorded by `message.dropped`, omitted until dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_reason: Option<String>,
    /// The `message.queued` event's time — the obligation it can
    /// create owes from then.
    #[serde(default)]
    pub ts_ms: u64,
    /// `agent:<name>` when a coding agent wrote it for the person (the
    /// `BACKLOT_VIA`/`--via` record); `"doc"` for the server queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// When the `message.delivered` landed — a nudge's escalation
    /// clock starts there. `None` on logs that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportRecord {
    pub seq: u64,
    pub from: String,
    pub to: String,
    pub node: String,
    pub file: String,
    /// `message.delivered` on this report's seq — reports to a role
    /// deliver like messages (`to: user` is never sent anywhere).
    #[serde(default)]
    pub delivered: bool,
    /// The `report.sent` event's time.
    #[serde(default)]
    pub ts_ms: u64,
    /// When the `message.delivered` on this report landed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attention {
    pub seq: u64,
    pub role: String,
    pub reason: String,
    pub detail: String,
    pub open: bool,
    /// When the raise was recorded; a permission-prompt episode
    /// dedups on "an attention at or after the episode's start".
    #[serde(default)]
    pub ts_ms: u64,
    /// A `permission prompt` the director may not answer (S9b): the
    /// saved screen reached for the `BACKLOT_*` identity variables
    /// or environment-clearing env flags. Old records carry no
    /// field.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub needs_user: bool,
    /// The `attention.cleared` reason once closed — `sent <key>`
    /// marks a bound permission request as answered (S9f), so the
    /// stage can rebuild that set from the ledger alone. Old
    /// records carry no field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_reason: Option<String>,
    /// Implicit/resolved quota account when `reason == "rate limited"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Unclamped reset epoch ms when known on `reason == "rate limited"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<u64>,
}

/// A recorded `role.approval` — a permission-prompt decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub seq: u64,
    pub role: String,
    /// Who recorded the decision — the deny notice names them.
    /// Older ledgers have no `by`.
    #[serde(default)]
    pub by: String,
    pub decision: ApprovalDecision,
    pub ts_ms: u64,
}

/// The `studio.finished` record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinishRecord {
    pub seq: u64,
    pub reason: String,
    pub ts_ms: u64,
}

/// The `studio.reopened` record — the last time the person brought a
/// finished studio back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReopenRecord {
    pub seq: u64,
    pub reason: String,
    pub ts_ms: u64,
    /// The `c<n>` marker a card's execution carries — the gate's
    /// "already done" key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectionRecord {
    pub seq: u64,
    pub target: u64,
    pub reason: String,
    pub set: BTreeMap<String, String>,
}

/// A `role.recast` record: the newest identity a fixed role plays
/// from `seq` on. Earlier deliveries and reviews keep the identity
/// they were recorded with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecastRecord {
    pub role: String,
    pub actor: ActorIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The `c<n>` marker a card's execution carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    pub seq: u64,
    pub ts_ms: u64,
}

/// A `role.restart` record, in log order — the card gate's
/// "already done" marker reads the reason it carried.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestartRecord {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub seq: u64,
    pub ts_ms: u64,
}

/// An `ask.answered` record: the stage saw `role` start a new turn in
/// its terminal after the `tell user` at `target`, clearing the
/// waiting indicator while keeping the question in the exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskAnswerRecord {
    pub seq: u64,
    pub role: String,
    pub target: u64,
    pub ts_ms: u64,
}

/// The newest ledger event written by a role (`event.by.role`), used
/// as ledger liveness evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleLastEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub kind: String,
}

/// The `studio.converted` fact retained for repo-note lookup, `repos`,
/// audit and repair. The member itself lives on `StudioConfig.members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertedRecord {
    pub seq: u64,
    pub workspace: String,
    pub name: String,
    pub path: String,
    pub source: String,
    pub base_sha: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

/// One `studio.member_added` fact retained for notices, audit and
/// card idempotence. The member itself lives on `StudioConfig.members`;
/// this record carries the event-local metadata the reducer otherwise
/// could not expose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberAddedRecord {
    pub seq: u64,
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    pub base_sha: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_repo: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

/// A whole studio folded from its log.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StudioState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio: Option<StudioConfig>,
    /// Latest requirement version; 0 before any `req.version`.
    pub requirement_version: u32,
    #[serde(default)]
    pub requirements: Vec<ReqRecord>,
    #[serde(default)]
    pub plans: Vec<PlanRecord>,
    #[serde(default)]
    pub tasks: BTreeMap<String, Task>,
    #[serde(default)]
    pub roles: BTreeMap<String, RoleState>,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub reports: Vec<ReportRecord>,
    #[serde(default)]
    pub attention: Vec<Attention>,
    /// Active remembered permission grants by id; revocations remove
    /// their entries, so native writers never see a revoked rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub permits: BTreeMap<String, PermitRecord>,
    /// `role.approval` records, in log order.
    #[serde(default)]
    pub approvals: Vec<ApprovalRecord>,
    /// `role.recast` records, in log order — the newest identity for
    /// a fixed role wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recasts: Vec<RecastRecord>,
    /// `role.restart` records, in log order — the card gate's
    /// idempotence marker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restarts: Vec<RestartRecord>,
    /// `ask.answered` records, in log order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask_answers: Vec<AskAnswerRecord>,
    /// Role key → highest seq where the stage sent into that role's
    /// terminal or changed its lifecycle since an ask.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub role_stage_touch_seq: BTreeMap<String, u64>,
    /// `studio.finished`; `Some` means the studio ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<FinishRecord>,
    /// The newest `studio.reopened` — `Some` with `finished` `None`
    /// while the studio runs again. A finish newer than this is the
    /// state that counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened: Option<ReopenRecord>,
    #[serde(default)]
    pub corrections: Vec<CorrectionRecord>,
    /// The seq of the newest `studio.cast` — the settings event a
    /// `cast` card bases on, so a change in between makes it stale.
    /// `None` on a studio whose cast has never changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_seq: Option<u64>,
    /// The `c<n>` marker on the newest `studio.cast`, when a card
    /// carried the change out — the gate's "already done" key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_card: Option<String>,
    /// The single-repository conversion fact, when this studio was converted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converted_from: Option<ConvertedRecord>,
    /// Repositories added after creation, in ledger order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_additions: Vec<MemberAddedRecord>,
    /// seq → what the event touched, for corrections and links.
    #[serde(default)]
    pub targets: BTreeMap<u64, SeqTarget>,
    /// Token/cost totals summed over every delivery's `usage` (P4a)
    /// — strictly factual, never a score (D8). Absent while zero so
    /// states with no usage serialize exactly as before.
    #[serde(default, skip_serializing_if = "UsageTotals::is_empty")]
    pub usage: UsageTotals,
    /// `by.role` → the newest event written by that role.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last_by_role: BTreeMap<String, RoleLastEvent>,
    /// `by.role` → the newest event by that role that counts as work on
    /// an actor's delivery step (everything except bare `role.progress`;
    /// `job:` progress counts). Skipped on serialization: replay
    /// rebuilds it.
    #[serde(default, skip_serializing)]
    pub last_act_by_role: BTreeMap<String, RoleLastEvent>,
    /// Role key → latest `role.progress` note (even before `role.started`);
    /// skipped on serialization because `status --json` publishes `progress` once per role.
    #[serde(default, skip_serializing)]
    pub progress: BTreeMap<String, crate::progress::RoleProgress>,
    /// Role key → newest [`crate::progress::MAX_RECENT_PROGRESS`]
    /// `role.progress` notes, newest first. Cleared on a recast or a
    /// fresh restart, so it always describes the role's current turn.
    /// Skipped on serialization: replay rebuilds it.
    #[serde(default, skip_serializing)]
    pub progress_recent: BTreeMap<String, Vec<crate::progress::RoleProgress>>,
    /// Carded outward requests (`role.refused` with `disposition: Card`, or
    /// `outward.requested`) recorded in seq order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outward_requests: Vec<OutwardRequestRecord>,
    /// Completed/failed/denied/stale outward outcomes recorded by `stage`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outward_completions: Vec<OutwardCompletedRecord>,
    /// `EventKind::Unknown` kind names encountered during replay.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unknown_kinds: std::collections::BTreeSet<String>,
    /// Active opening design discussion state for the current requirement version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<crate::design::DesignState>,
    /// Signed design records retained from prior requirement versions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub design_history: BTreeMap<u32, crate::design::DesignState>,
    /// The studio's kind from `studio.created` or the newest
    /// `studio.kind`; `None` when the person has not chosen one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StudioKind>,
    /// Active line stop from `studio.halted`, cleared by `studio.resumed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halted: Option<HaltRecord>,
    /// Chronological halt/resume episodes for metrics and audit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub halts: Vec<HaltEpisode>,
    /// Non-probe and probe `role.refused` records rebuilt on replay.
    #[serde(skip)]
    pub role_refusals: Vec<RoleRefusalRecord>,
    /// `attention.seq` -> clear timestamp (`ts_ms`) rebuilt on replay.
    #[serde(skip)]
    pub attention_cleared_ms: BTreeMap<u64, u64>,
    /// Whether Hollywood coaching is muted on this studio (`studio.coach`).
    /// Default is unmuted (`false`).
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub coach_muted: bool,
    /// Whether this studio's READY row is held (`studio.held`); cleared when
    /// new work arrives (`task.created`, `req.version`, `studio.reopened`),
    /// by `studio.unheld`, or when the studio finishes.
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub held: bool,
    /// The active parked mark (`studio.parked`); independent of `held`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked: Option<crate::park::ParkedRecord>,
    /// Chronological park/unpark episodes for metrics and audit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parks: Vec<crate::park::ParkEpisode>,
    /// Frozen immutable studio artifacts (`artifact.frozen`), keyed by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artifacts: BTreeMap<String, ArtifactRecord>,
    /// Offline preflight passes pinned to clean `head_commit`s (`evidence.preflight_passed`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_preflights: Vec<EvidencePreflightRecord>,
    /// Consumed live evidence runs (`evidence.run_recorded`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_runs: Vec<EvidenceRunRecord>,
    /// Every known event `seq` seen in this ledger, rebuilt on replay.
    #[serde(skip)]
    pub event_seqs: std::collections::BTreeSet<u64>,
    /// Highest `seq` that woke each role (`role.started`, `role.resumed`, or
    /// `message.delivered` for a message/report addressed to it), rebuilt on
    /// replay so wake-delta rendering avoids re-reading `events.jsonl`.
    #[serde(skip)]
    pub role_last_wake_seq: BTreeMap<String, u64>,
    pub last_seq: u64,
    /// The final ledger event's timestamp in log order, rebuilt on replay.
    #[serde(skip)]
    pub last_event_ts_ms: u64,
}

/// Active explicit line stop (`studio.halted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HaltRecord {
    pub seq: u64,
    pub by: String,
    pub reason: String,
    pub since_ms: u64,
}

/// One halt/resume cycle stored on [`StudioState::halts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HaltEpisode {
    pub halted_seq: u64,
    pub by: String,
    pub reason: String,
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub false_positive: bool,
}

/// Compact reduced record for one `role.refused` ledger event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRefusalRecord {
    pub seq: u64,
    pub ts_ms: u64,
    pub role: String,
    pub command: String,
    pub rule: Option<String>,
    pub disposition: RefusalDisposition,
    pub is_probe: bool,
    pub hosts: Vec<String>,
}

/// One carded outward command request (`role.refused` with `Card` or `outward.requested`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutwardRequestRecord {
    pub seq: u64,
    pub ts_ms: u64,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    pub command: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "crate::event::is_false")]
    pub explicit: bool,
}

/// One `outward.completed` record in the studio ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutwardCompletedRecord {
    pub seq: u64,
    pub ts_ms: u64,
    pub card: u64,
    pub source_seq: u64,
    pub outcome: OutwardOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<String>,
}

impl StudioState {
    pub fn rework_cap(&self) -> u32 {
        self.studio
            .as_ref()
            .map(|s| s.rework_cap)
            .unwrap_or_else(default_rework_cap)
    }

    pub fn stall_limit_s(&self) -> u32 {
        self.studio
            .as_ref()
            .map(|s| s.stall_limit_s)
            .unwrap_or_else(default_stall_limit_s)
    }

    pub fn nudge_after_s(&self) -> u32 {
        self.studio
            .as_ref()
            .map(|s| s.nudge_after_s)
            .unwrap_or_else(default_nudge_after_s)
    }

    pub fn escalate_after_s(&self) -> u32 {
        self.studio
            .as_ref()
            .map(|s| s.escalate_after_s)
            .unwrap_or_else(default_escalate_after_s)
    }

    /// Whether `role` is currently cast from a candidate with `long_job = true`.
    pub fn is_long_job_role(&self, role: &str) -> bool {
        let Some(cast) = self.role_cast_record(role) else {
            return false;
        };
        self.studio.as_ref().is_some_and(|s| {
            s.candidates
                .iter()
                .any(|c| c.name == cast.candidate && c.long_job)
        })
    }

    fn role_floor_ms(&self, role: &str, base_s: u32) -> u64 {
        let base_ms = u64::from(base_s).saturating_mul(1000);
        if self.is_long_job_role(role) {
            base_ms.saturating_mul(LONG_JOB_MULTIPLIER)
        } else {
            base_ms
        }
    }

    /// Effective stall limit for `role` in milliseconds (`long_job` gets 10x).
    pub fn stall_limit_ms(&self, role: &str) -> u64 {
        self.role_floor_ms(role, self.stall_limit_s())
    }

    /// Effective nudge floor for `role` in milliseconds (`long_job` gets 10x).
    pub fn nudge_after_ms(&self, role: &str) -> u64 {
        self.role_floor_ms(role, self.nudge_after_s())
    }

    /// Effective escalation floor for `role` in milliseconds (`long_job` gets 10x).
    pub fn escalate_after_ms(&self, role: &str) -> u64 {
        self.role_floor_ms(role, self.escalate_after_s())
    }

    pub fn open_attention(&self) -> impl Iterator<Item = &Attention> {
        self.attention.iter().filter(|a| a.open)
    }

    pub fn has_outward_completion(&self, card: u64) -> bool {
        self.outward_completions
            .iter()
            .any(|c| c.card != 0 && c.card == card)
    }

    pub fn has_outward_source_completed(&self, source_seq: u64) -> bool {
        self.outward_completions
            .iter()
            .any(|c| c.source_seq == source_seq)
    }

    /// True if `(role, role_key, host)` had a declined (`OutwardOutcome::Denied`)
    /// remote-access card during `role`'s current session strictly before `before_seq`,
    /// without a later explicit `ask --remote` (`explicit == true`) or active remote grant.
    pub fn remote_host_declined_before(
        &self,
        role: &str,
        role_key: &str,
        host: &str,
        before_seq: u64,
    ) -> bool {
        let session_start = self.roles.get(role).map_or(0, |r| r.session_seq);
        let denied_seq = self
            .outward_completions
            .iter()
            .filter(|c| {
                c.outcome == OutwardOutcome::Denied && c.seq >= session_start && c.seq < before_seq
            })
            .filter(|c| {
                self.outward_requests.iter().any(|r| {
                    r.seq == c.source_seq
                        && r.role == role
                        && crate::permit::role_key(self, &r.role) == role_key
                        && r.hosts.iter().any(|h| h == host)
                })
            })
            .map(|c| c.seq)
            .max();
        let Some(denied_at) = denied_seq else {
            return false;
        };
        let explicit_reset = self
            .outward_requests
            .iter()
            .filter(|r| {
                r.explicit
                    && r.seq > denied_at
                    && r.seq < before_seq
                    && r.role == role
                    && crate::permit::role_key(self, &r.role) == role_key
                    && r.hosts.iter().any(|h| h == host)
            })
            .any(|_| true);
        let permit_reset = self.permits.values().any(|p| {
            p.kind == PermitKind::Remote
                && p.reaches(role_key)
                && p.rule == host
                && p.seq > denied_at
                && p.seq < before_seq
        });
        !(explicit_reset || permit_reset)
    }

    /// Current opening design phase for [`Self::requirement_version`].
    pub fn design_phase(&self) -> crate::design::DesignPhase {
        self.design
            .as_ref()
            .filter(|d| d.version == self.requirement_version)
            .map(|d| d.phase)
            .unwrap_or(crate::design::DesignPhase::Idle)
    }

    /// The identity a fixed role plays now: the newest `role.recast`
    /// for it, else the `studio.created` cast. `None` for an actor
    /// key — an actor's identity lives on its task's newest cast
    /// record (`Task.cast`), which a recast of the actor key rewrites.
    pub fn fixed_identity(&self, role: &str) -> Option<&ActorIdentity> {
        let cfg = self.studio.as_ref()?;
        if !crate::roles::is_fixed(role) {
            return None;
        }
        self.recasts
            .iter()
            .rev()
            .find(|r| r.role == role)
            .map(|r| &r.actor)
            .or(match role {
                "producer" => Some(&cfg.roles.producer),
                "director" => Some(&cfg.roles.director),
                "writer" => Some(&cfg.roles.writer),
                "supervisor" => cfg.roles.supervisor.as_ref().map(|s| s.actor()),
                _ => None,
            })
    }

    fn role_cast_record(&self, role: &str) -> Option<&CastRecord> {
        let task_id = actor_task(role)?;
        let task = self.tasks.get(task_id)?;
        let (_, num) = role.rsplit_once("-c")?;
        let n = num.parse::<usize>().ok().filter(|&n| n >= 1)?;
        if task.casts.len() == n
            && let Some(c) = &task.cast
        {
            return Some(c);
        }
        task.casts.get(n - 1)
    }

    /// Current effective identity of any studio role (`producer`, `director`,
    /// `writer`, or `actor-<task>-c<n>`).
    pub fn role_actor(&self, role: &str) -> Option<ActorIdentity> {
        if crate::roles::is_fixed(role) {
            return self.fixed_identity(role).cloned();
        }
        if let Some(c) = self.role_cast_record(role) {
            return Some(c.actor.clone());
        }
        self.roles.get(role).and_then(|r| r.actor.clone())
    }

    /// Number of recorded live evidence runs consumed under `requirement_version`.
    pub fn evidence_runs_used(&self, requirement_version: u32) -> u32 {
        self.evidence_runs
            .iter()
            .filter(|r| r.requirement_version == requirement_version)
            .count() as u32
    }

    /// Remaining live evidence run budget for `requirement_version`, or `None` when unlimited.
    pub fn evidence_budget_remaining(&self, requirement_version: u32) -> Option<u32> {
        let cap = self.studio.as_ref()?.evidence_budget_per_req?;
        Some(cap.saturating_sub(self.evidence_runs_used(requirement_version)))
    }

    /// Whether `requirement_version` has exhausted `evidence_budget_per_req`.
    pub fn evidence_budget_exhausted(&self, requirement_version: u32) -> bool {
        self.evidence_budget_remaining(requirement_version) == Some(0)
    }

    /// Whether `task` has a clean `HEAD`-pinned preflight pass for `(check_name, head_commit)`.
    pub fn has_preflight_for_head(&self, task: &str, check_name: &str, head_commit: &str) -> bool {
        self.evidence_preflights
            .iter()
            .any(|p| p.task == task && p.check_name == check_name && p.head_commit == head_commit)
    }

    /// Most recent recorded evidence run referencing `permit_id`.
    pub fn latest_evidence_run_for_permit(&self, permit_id: &str) -> Option<&EvidenceRunRecord> {
        self.evidence_runs
            .iter()
            .rev()
            .find(|r| r.permit_id.as_deref() == Some(permit_id))
    }
}

/// Multiplier applied to `stall_limit_s`, `nudge_after_s` and
/// `escalate_after_s` for an actor cast from a `long_job = true`
/// candidate.
pub const LONG_JOB_MULTIPLIER: u64 = 10;

/// The task an actor role key works on: `actor-<task>-c<n>` →
/// `<task>`, `None` for any other key.
pub fn actor_task(role: &str) -> Option<&str> {
    let (task, n) = role.strip_prefix("actor-")?.rsplit_once("-c")?;
    if task.is_empty() || n.parse::<usize>().is_err() {
        return None;
    }
    Some(task)
}
