//! Refusals: the one-line reasons `validate` rejects an event. The
//! CLI prints them on stderr with exit code 1.

use std::fmt;

use crate::state::TaskStatus;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NoStudio,
    StudioExists,
    TaskExists(String),
    NoTask(String),
    Terminal {
        task: String,
        status: TaskStatus,
    },
    Paused(String),
    NotRunning {
        task: String,
        status: TaskStatus,
    },
    NotDelivered {
        task: String,
        status: TaskStatus,
    },
    BadDeliveryNumber {
        task: String,
        expected: u32,
        got: u32,
    },
    NotLatestDelivery {
        task: String,
        latest: u32,
        got: u32,
    },
    NoDelivery {
        task: String,
        delivery: u32,
    },
    /// The stage ran a check the cast never declared.
    UnknownCheck {
        name: String,
    },
    /// A `task.checked` for a (delivery, name) already recorded —
    /// a stage restart reruns only what has no record.
    CheckDone {
        task: String,
        delivery: u32,
        name: String,
    },
    /// An accepting verdict while declared checks are still
    /// unrecorded — only the user may accept ahead of the stage.
    ChecksPending {
        task: String,
        checks: Vec<String>,
    },
    /// An accepting verdict over failing checks whose conclusion
    /// does not name every one of them.
    ChecksFailing {
        task: String,
        checks: Vec<String>,
    },
    AtCapVerdict {
        task: String,
    },
    UnknownCandidate(String),
    /// A tier change after the task's first cast — the tier used at
    /// cast time must remain experiment-honest.
    TierLocked {
        task: String,
    },
    /// `tier_override: true` carries no usable override reason.
    TierOverrideReasonEmpty {
        task: String,
    },
    /// A support-tier candidate was cast on a lead-tier task without
    /// the recorded override.
    TierMismatch {
        task: String,
        candidate: String,
    },
    /// A review, finding or verdict carries a cause this build does
    /// not know. Reader-first tolerates it on replay, but nothing may
    /// write one: it would emit an enum value the ledger does not
    /// define.
    UnknownCause {
        finding: String,
    },
    CandidateMismatch {
        candidate: String,
    },
    BadReqVersion {
        expected: u32,
        got: u32,
    },
    ReqPinMismatch {
        task: String,
        pinned: u32,
        got: u32,
    },
    UnknownReqVersion(u32),
    UnknownDependency {
        task: String,
        dep: String,
    },
    /// A `task.cast` while one of the task's dependencies is not
    /// `accepted` or `partially-accepted` (S9e); `deps` names the
    /// ones still open.
    DependencyOpen {
        task: String,
        deps: Vec<String>,
    },
    BadPauseResume {
        task: String,
        state: &'static str,
        status: TaskStatus,
    },
    NoRole(String),
    /// A plain `tell` to an actor key whose task is terminal — the
    /// actor is not woken for a finished or abandoned task.
    TellToClosedActor {
        role: String,
        task: String,
        status: TaskStatus,
    },
    RoleNotClosed {
        role: String,
        state: &'static str,
    },
    RoleNoSession(String),
    RoleHeld(String),
    RoleNotHeld(String),
    /// `close` on one of the three fixed seats: it stays live for the
    /// studio's whole run — restart it, or finish the studio.
    FixedSeat(String),
    /// `restart` on a closed person — `reopen` is that way back.
    RestartClosed(String),
    /// `restart` on a finished studio.
    RestartFinished,
    /// `studio finish` on a studio with no requirement and no tasks.
    NothingBuilt,
    RoleTerminalTaken {
        role: String,
        other: String,
    },
    NoMessage(u64),
    MessageDone(u64),
    MessageDropped(u64),
    NoAsk {
        role: String,
        target: u64,
    },
    AskAnswered(u64),
    NoAttention(u64),
    AttentionDone(u64),
    NoPermissionPrompt(String),
    UnfinishedTasks(Vec<String>),
    AlreadyFinished,
    NotFinished,
    NoCorrectionTarget(u64),
    BadCorrectionKey {
        target: u64,
        key: String,
    },
    BadCorrectionValue {
        target: u64,
        key: String,
        value: String,
    },
    /// A role tried to record an event outside its whitelist (S9b);
    /// `who` names who may.
    RoleBound {
        role: String,
        who: &'static str,
    },
    /// `by.role` is the bare `actor` kind name (S9g): a key, not a
    /// kind — an actor records under `actor-<task>-c<n>`, and the
    /// bare word records nothing at all.
    BareActor,
    /// A `role.approval` the director may not record: the prompt is
    /// the user's (D9) — `why` says which rule flagged it.
    PromptForUser {
        role: String,
        why: String,
    },
    /// `role.recast` names a person that is not one of the three
    /// fixed roles — an actor is recast through `cast`.
    NotFixedRole(String),
    /// `role.recast` names an actor key the task no longer carries —
    /// only its newest cast's key is the person.
    NotCurrentActor(String),
    /// `role.recast` names a runner with no adapter.
    RunnerNotSupported(String),
    /// `role.recast` sets an effort on a runner that carries none
    /// (`cursor`, `cmd`).
    EffortNotAllowed {
        runner: String,
    },
    /// `role.recast` omits the effort a runner's rule requires.
    EffortRequired {
        runner: String,
    },
    /// `role.recast` gives a cline role a model that names no provider.
    ModelNotSupported {
        runner: String,
        model: String,
    },
    /// `role.recast` names an unknown permission profile.
    ProfileNotSupported(String),
    AuditRequiresReadonly {
        task: String,
    },
    ReadonlyDeliveryHasCommits {
        task: String,
    },
    AuditIntegrationRefused {
        task: String,
        why: &'static str,
    },
    /// Blocking `changes-requested` verdict on an audit requires evidence.
    AuditVerdictNeedsEvidence {
        task: String,
    },
    /// Invalid supervision/audit/dispute transition.
    SupervisionRefused(String),
    /// A `role.recast` would leave a runner cap unable to seat the
    /// studio's fixed roles.
    LimitsUnseated {
        runner: String,
        cap: u32,
    },
    /// A `role.recast` whose new identity equals the current one.
    RecastUnchanged(String),
    /// A `studio.cast` whose settings say what the studio already
    /// plays.
    CastUnchanged,
    /// A `studio.cast` setting a runner's limit to zero — a cap seats
    /// nobody; a real number or an absent runner limits it.
    CastBadLimit {
        runner: String,
    },
    /// A `studio.cast` setting `max_actors` below one — a studio with
    /// no actor slot can never cast.
    CastBadMaxActors,
    /// A `[compaction]` entry names an unknown role kind.
    CastBadCompactionKind {
        kind: String,
    },
    /// A `[compaction]` entry sets a threshold outside `64000..=1000000`.
    CastBadCompactionValue {
        kind: String,
        tokens: u32,
    },
    /// `[idle] park_after_s` is neither zero nor a real quiet window.
    CastBadParkAfter {
        seconds: u32,
    },
    /// `check_timeout_s` is outside the supported `1..=3600` range.
    CastBadCheckTimeout {
        seconds: u64,
    },
    /// A `readonly_roots` entry is syntactically invalid, unsafe, or duplicated.
    CastBadReadonlyRoot {
        path: String,
        reason: String,
    },
    /// `studio.parked` while the studio is already parked.
    AlreadyParked,
    /// `studio.unparked` or `studio unpark` with no parked mark to clear.
    NotParked,
    /// A park request saw ledger-visible work in flight.
    ParkBlocked(String),
    /// A `role.progress` text that is empty, too long, or holds control characters.
    BadProgress(String),
    /// An invalid `outward.requested` or `outward.completed` payload.
    InvalidOutward(String),
    /// A follow-up payload that failed one of the four write-time gates.
    InvalidFollowUps(String),
    /// A design event targeted a non-current requirement version.
    DesignWrongVersion {
        current: u32,
        got: u32,
    },
    /// No active design opened for `version`.
    NoActiveDesign(u32),
    /// Design for `version` is already signed off.
    DesignAlreadySigned(u32),
    /// Design event does not match the current phase.
    DesignWrongPhase {
        action: &'static str,
        phase: crate::design::DesignPhase,
    },
    /// Design event carried an unexpected round number.
    DesignBadRound {
        expected: u32,
        got: u32,
    },
    /// Opening the next round requires user input after the last summary.
    DesignNeedsUserInput,
    /// `task.created`, `task.cast`, `plan.published`, or `dispatch` while
    /// `design_gate = required` and the current requirement version is unsigned.
    DesignNotSigned(u32),
    /// Invalid design event payload.
    InvalidDesign(String),
    /// Invalid decision message payload.
    InvalidDecision(String),
    /// Invalid remembered-permission payload or target.
    InvalidPermit(String),
    /// Invalid immutable studio artifact payload or target.
    InvalidArtifact(String),
    /// Invalid `protected_paths` / `protect_paths` entry.
    InvalidProtectedPath(String),
    /// Requirement-level live evidence run budget reached (`evidence_budget_per_req`).
    EvidenceBudgetExhausted {
        requirement_version: u32,
        used: u32,
        budget: u32,
    },
    /// Task requires a clean `HEAD`-pinned offline preflight pass before live evidence runs.
    EvidencePreflightRequired(String),
    /// Ledger contains records from a newer backlot (`EventKind::Unknown`).
    NewerRecords(Vec<String>),
    /// `backlot halt` on a studio that is already halted.
    AlreadyHalted,
    /// `backlot resume` on a studio that is not currently halted.
    NotHalted,
    /// `backlot halt` with an empty or whitespace-only reason.
    EmptyHaltReason,
    /// `studio.kind` with an empty or whitespace-only reason.
    EmptyKindReason,
    /// `studio.worker` recorded for a studio that has no machine — every
    /// hub studio; its work areas are on the hub and need no base.
    WorkerOnHubStudio,
    /// `studio.worker` naming a path that is not absolute on the machine.
    WorkerPathNotAbsolute,
    /// Dispatch (`task.cast`) refused while the studio is halted.
    StudioHalted {
        by: String,
        reason: String,
    },
    /// Coaching is muted on this studio (`studio.coach`).
    CoachMuted,
    /// Invalid coach message payload or target.
    InvalidCoach(String),
}

/// Format the upgrade error shown whenever a ledger contains unknown kinds.
pub fn upgrade_required_message<'a>(kinds: impl IntoIterator<Item = &'a str>) -> String {
    let list: Vec<&str> = kinds.into_iter().collect();
    format!(
        "this ledger has records from a newer backlot ({}); upgrade backlot",
        list.join(", ")
    )
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoStudio => {
                write!(f, "no studio recorded yet; run 'backlot studio new' first")
            }
            Refusal::StudioExists => write!(f, "studio already exists here"),
            Refusal::TaskExists(t) => write!(f, "task '{t}' already exists"),
            Refusal::NoTask(t) => write!(f, "no task '{t}'"),
            Refusal::Terminal { task, status } => {
                write!(
                    f,
                    "task '{task}' is {status:?}; finished tasks take no events"
                )
            }
            Refusal::Paused(t) => write!(f, "task '{t}' is paused"),
            Refusal::NotRunning { task, status } => {
                write!(f, "task '{task}' is {status:?}, not running")
            }
            Refusal::NotDelivered { task, status } => {
                write!(
                    f,
                    "task '{task}' is {status:?}; only a delivered task can be reviewed"
                )
            }
            Refusal::BadDeliveryNumber {
                task,
                expected,
                got,
            } => {
                write!(
                    f,
                    "task '{task}' delivery must be number {expected}, got {got}"
                )
            }
            Refusal::NotLatestDelivery { task, latest, got } => {
                write!(f, "task '{task}' latest delivery is {latest}, got {got}")
            }
            Refusal::NoDelivery { task, delivery } => {
                write!(f, "task '{task}' has no delivery {delivery}")
            }
            Refusal::UnknownCheck { name } => {
                write!(f, "the cast declares no check '{name}'")
            }
            Refusal::CheckDone {
                task,
                delivery,
                name,
            } => {
                write!(
                    f,
                    "task '{task}' delivery {delivery} check '{name}' is already recorded"
                )
            }
            Refusal::ChecksPending { task, checks } => {
                write!(
                    f,
                    "task '{task}' has checks the stage has not recorded yet: {}; only the user may accept ahead of them",
                    checks.join(", ")
                )
            }
            Refusal::ChecksFailing { task, checks } => {
                write!(
                    f,
                    "task '{task}' has failing checks: {}; the conclusion must name every failing check to accept",
                    checks.join(", ")
                )
            }
            Refusal::AtCapVerdict { task } => {
                write!(
                    f,
                    "task '{task}' is at the rework cap; only 'accepted' or 'partially-accepted' can review it"
                )
            }
            Refusal::UnknownCandidate(c) => write!(f, "'{c}' is not a studio candidate"),
            Refusal::TierLocked { task } => {
                write!(f, "task '{task}' already has a cast; its tier is fixed")
            }
            Refusal::TierOverrideReasonEmpty { task } => write!(
                f,
                "task '{task}' cast sets tier_override but the reason is empty"
            ),
            Refusal::TierMismatch { task, candidate } => write!(
                f,
                "task '{task}' is lead-tier; candidate '{candidate}' is support-tier (record a tier override reason to cast anyway)"
            ),
            Refusal::UnknownCause { finding } => write!(
                f,
                "finding '{finding}' has an unknown cause; a review, finding or verdict may not write one"
            ),
            Refusal::CandidateMismatch { candidate } => {
                write!(f, "actor identity does not match candidate '{candidate}'")
            }
            Refusal::BadReqVersion { expected, got } => {
                write!(f, "next requirement version is {expected}, got {got}")
            }
            Refusal::ReqPinMismatch { task, pinned, got } => {
                write!(
                    f,
                    "task '{task}' was dispatched under requirement v{pinned}, got v{got}"
                )
            }
            Refusal::UnknownReqVersion(v) => write!(f, "no requirement version v{v}"),
            Refusal::UnknownDependency { task, dep } => {
                write!(f, "task '{task}' depends on unknown task '{dep}'")
            }
            Refusal::DependencyOpen { task, deps } => {
                write!(
                    f,
                    "task '{task}' waits on open dependencies: {}",
                    deps.join(", ")
                )
            }
            Refusal::BadPauseResume {
                task,
                state,
                status,
            } => {
                write!(f, "task '{task}' is {status:?}; cannot record '{state}'")
            }
            Refusal::NoRole(r) => write!(f, "no role '{r}' recorded"),
            Refusal::TellToClosedActor { role, task, status } => write!(
                f,
                "actor '{role}' works task '{task}', which is {status:?} — a finished task takes no tell"
            ),
            Refusal::RoleNotClosed { role, state } => {
                write!(
                    f,
                    "role '{role}' is {state}; only a closed person can be reopened"
                )
            }
            Refusal::RoleNoSession(r) => {
                write!(f, "role '{r}' has no recorded session to reopen")
            }
            Refusal::RoleHeld(r) => write!(f, "role '{r}' is already held for reopening"),
            Refusal::RoleNotHeld(r) => write!(
                f,
                "the {r} has nothing to close — it closes with its task; use restart to reload it"
            ),
            Refusal::FixedSeat(r) => write!(
                f,
                "the {r} is a fixed seat — use restart, or finish the studio"
            ),
            Refusal::RestartClosed(r) => write!(f, "the {r} is closed — use reopen"),
            Refusal::RestartFinished => {
                write!(f, "the studio is finished — reopen or restore it first")
            }
            Refusal::NothingBuilt => write!(
                f,
                "nothing was built yet (no requirement, no tasks) — add --force to finish anyway"
            ),
            Refusal::RoleTerminalTaken { role, other } => write!(
                f,
                "cannot reopen '{role}': live role '{other}' uses its terminal name"
            ),
            Refusal::NoMessage(seq) => write!(f, "event {seq} is not a queued message"),
            Refusal::MessageDone(seq) => write!(f, "message at {seq} is already delivered"),
            Refusal::MessageDropped(seq) => write!(f, "message at {seq} is already dropped"),
            Refusal::NoAsk { role, target } => {
                write!(f, "event {target} is not a 'tell user' from '{role}'")
            }
            Refusal::AskAnswered(seq) => write!(f, "question at {seq} is already answered"),
            Refusal::NoAttention(seq) => write!(f, "event {seq} is not an attention raise"),
            Refusal::AttentionDone(seq) => write!(f, "attention at {seq} is already cleared"),
            Refusal::NoPermissionPrompt(role) => {
                write!(f, "role '{role}' has no open permission prompt")
            }
            Refusal::UnfinishedTasks(tasks) => {
                write!(f, "cannot finish; open tasks: {}", tasks.join(", "))
            }
            Refusal::AlreadyFinished => write!(f, "studio is already finished"),
            Refusal::NotFinished => write!(f, "studio is not finished; finish it first"),
            Refusal::NoCorrectionTarget(seq) => {
                write!(f, "no correctable event at seq {seq}")
            }
            Refusal::BadCorrectionKey { target, key } => {
                write!(f, "event {target} has no correctable field '{key}'")
            }
            Refusal::BadCorrectionValue { target, key, value } => {
                write!(f, "event {target}: bad value '{value}' for '{key}'")
            }
            Refusal::RoleBound { role, who } => {
                write!(f, "role '{role}' cannot do this; {who} can")
            }
            Refusal::BareActor => write!(
                f,
                "role 'actor' cannot do this; an actor records under its key actor-<task>-c<n>"
            ),
            Refusal::PromptForUser { role, why } => {
                write!(
                    f,
                    "the permission prompt on '{role}' is the user's — {why}; the director cannot answer it"
                )
            }
            Refusal::NotFixedRole(role) => write!(
                f,
                "'{role}' is not a fixed role or an actor of this studio; a new actor is cast with 'backlot cast --task <task> --actor <name>'"
            ),
            Refusal::NotCurrentActor(role) => write!(
                f,
                "'{role}' is not the task's current actor; recast the key its newest cast minted"
            ),
            Refusal::RunnerNotSupported(runner) => write!(
                f,
                "runner '{runner}' is not supported (supported: fake, claude, codex, devin, opencode, cursor, cmd, cline, agy)"
            ),
            Refusal::EffortNotAllowed { runner } => f.write_str(&crate::caps::effort_message(
                runner,
                crate::caps::EffortProblem::NotAllowed,
            )),
            Refusal::EffortRequired { runner } => f.write_str(&crate::caps::effort_message(
                runner,
                crate::caps::EffortProblem::Missing,
            )),
            Refusal::ModelNotSupported { runner, model } => write!(
                f,
                "runner '{runner}' needs a 'cline-pass/<model>' id, not '{model}'"
            ),
            Refusal::ProfileNotSupported(profile) => {
                write!(
                    f,
                    "unknown permission profile '{profile}'; want standard|worktree|readonly"
                )
            }
            Refusal::AuditRequiresReadonly { task } => {
                write!(
                    f,
                    "task '{task}' is an audit task and requires the readonly permission profile"
                )
            }
            Refusal::ReadonlyDeliveryHasCommits { task } => {
                write!(
                    f,
                    "task '{task}' has a readonly actor and cannot deliver commits"
                )
            }
            Refusal::AuditIntegrationRefused { task, why } => {
                write!(
                    f,
                    "audit/readonly task '{task}' cannot be integrated ({why})"
                )
            }
            Refusal::AuditVerdictNeedsEvidence { task } => {
                write!(
                    f,
                    "audit '{task}' changes-requested verdict requires at least one finding with evidence"
                )
            }
            Refusal::SupervisionRefused(msg) => f.write_str(msg),
            Refusal::LimitsUnseated { runner, cap } => write!(
                f,
                "limits.{runner} = {cap} would leave the studio's fixed roles unseated"
            ),
            Refusal::RecastUnchanged(role) => {
                write!(f, "'{role}' already runs that identity")
            }
            Refusal::CastUnchanged => {
                write!(
                    f,
                    "nothing changes: the file says what the studio already plays"
                )
            }
            Refusal::CastBadLimit { runner } => {
                write!(f, "limits.{runner} must be at least 1")
            }
            Refusal::CastBadMaxActors => write!(f, "max_actors must be at least 1"),
            Refusal::CastBadCompactionKind { kind } => write!(
                f,
                "unknown compaction role kind '{kind}' (expected actor, writer, supervisor, director, or producer)"
            ),
            Refusal::CastBadCompactionValue { kind, tokens } => write!(
                f,
                "compaction.{kind} must be between {} and {} (got {tokens})",
                crate::compaction::MIN_COMPACT_TOKENS,
                crate::compaction::MAX_COMPACT_TOKENS,
            ),
            Refusal::CastBadParkAfter { seconds } => write!(
                f,
                "idle.park_after_s must be 0 or between {} and {} (got {seconds})",
                crate::park::MIN_PARK_AFTER_S,
                crate::park::MAX_PARK_AFTER_S,
            ),
            Refusal::CastBadCheckTimeout { seconds } => write!(
                f,
                "check_timeout_s must be between {} and {} (got {seconds})",
                crate::cast::MIN_CHECK_TIMEOUT_S,
                crate::cast::MAX_CHECK_TIMEOUT_S,
            ),
            Refusal::CastBadReadonlyRoot { path, reason } => {
                write!(f, "readonly_roots entry '{path}' {reason}")
            }
            Refusal::AlreadyParked => write!(f, "the studio is already parked"),
            Refusal::NotParked => write!(f, "the studio is not parked"),
            Refusal::ParkBlocked(why) => write!(f, "cannot park while {why}"),
            Refusal::BadProgress(msg)
            | Refusal::InvalidOutward(msg)
            | Refusal::InvalidFollowUps(msg)
            | Refusal::InvalidDesign(msg)
            | Refusal::InvalidDecision(msg)
            | Refusal::InvalidPermit(msg)
            | Refusal::InvalidCoach(msg)
            | Refusal::InvalidArtifact(msg)
            | Refusal::InvalidProtectedPath(msg)
            | Refusal::EvidencePreflightRequired(msg) => f.write_str(msg),
            Refusal::EvidenceBudgetExhausted {
                requirement_version,
                used,
                budget,
            } => write!(
                f,
                "evidence budget exhausted for req v{requirement_version} ({used}/{budget} live evidence runs used; bump req.version to rebaseline or close out without a new live run)"
            ),
            Refusal::DesignWrongVersion { current, got } => write!(
                f,
                "current requirement version is v{current}, got design event for v{got}"
            ),
            Refusal::NoActiveDesign(v) => {
                write!(f, "no active design opened for requirement v{v}")
            }
            Refusal::DesignAlreadySigned(v) => {
                write!(f, "design for requirement v{v} is already signed off")
            }
            Refusal::DesignWrongPhase { action, phase } => {
                write!(f, "cannot {action} while design is in phase '{phase}'")
            }
            Refusal::DesignBadRound { expected, got } => {
                write!(f, "expected design round {expected}, got {got}")
            }
            Refusal::DesignNeedsUserInput => write!(
                f,
                "cannot open next design round before the user has responded"
            ),
            Refusal::DesignNotSigned(0) => write!(
                f,
                "design gate is required, but no requirement version is recorded or signed off yet"
            ),
            Refusal::DesignNotSigned(v) => {
                write!(f, "design for req v{v} is not signed off yet")
            }
            Refusal::NewerRecords(kinds) => {
                f.write_str(&upgrade_required_message(kinds.iter().map(String::as_str)))
            }
            Refusal::AlreadyHalted => write!(f, "studio is already halted"),
            Refusal::NotHalted => write!(f, "studio is not halted"),
            Refusal::EmptyHaltReason => write!(f, "halt reason must not be empty"),
            Refusal::EmptyKindReason => write!(f, "studio kind reason must not be empty"),
            Refusal::WorkerOnHubStudio => write!(f, "a studio with no machine has no machine base"),
            Refusal::WorkerPathNotAbsolute => write!(
                f,
                "the machine base must be an absolute path on the machine"
            ),
            Refusal::StudioHalted { by, reason } => {
                write!(f, "studio is halted by {by}: {reason}")
            }
            Refusal::CoachMuted => write!(f, "coaching is muted on this studio"),
        }
    }
}

impl std::error::Error for Refusal {}
