//! Hollywood's ledger (R21-R27, D13-D21): the overseer's own log at
//! `<state base>/hollywood/` — the same envelope as a studio's
//! (`seq`, `ts_ms`, `by`, `kind`) but its own kinds, so no studio
//! replay, list or limit ever sees it.
//!
//! - A **card** is a proposed change to a studio (D17): Hollywood
//!   proposes, the user applies or cancels, the stage carries it out
//!   (H3) and marks it done or failed. A card whose base no longer
//!   holds records `card.stale` and stays closed.
//! - `hollywood.reported` is Hollywood's own headline — the line its
//!   layer and the summary show.
//! - `message.sent` covers Hollywood's messages — from the user, to
//!   the user or to a studio's producer (R26).

use serde::{Deserialize, Serialize};

use crate::event::{ActorIdentity, ApprovalDecision, EventBy, Finding, Priority, StudioKind};
pub use crate::hollywood_snapshot::{CardSnapshot, SnapshotFile, sha256, sha256_hex};
use crate::state::{RoleLifecycle, StudioState, TaskStatus};

// The reduced state and the append rules live in the two sibling
// files; the `hollywood::` path keeps them all.
pub use crate::hollywood_state::{
    Card, CardState, HMessage, HReport, HWRole, HollywoodState, apply, replay,
};
pub use crate::hollywood_validate::{HRefusal, validate};

/// The role key Hollywood records under — and the reserved studio
/// name, since its ledger sits beside the studios' at `<base>/hollywood`.
pub const HOLLYWOOD: &str = "hollywood";

/// Hollywood's initial terminal name (D13): outside the studios'
/// `bl-<studio>-<role>` shape. Subsequent handoffs use `-next` or `-g<k>`.
pub const HOLLYWOOD_TERMINAL: &str = "bl-hollywood";

/// Whether `name` is Hollywood's primary or handoff-generation terminal name.
pub fn is_hollywood_terminal_name(name: &str) -> bool {
    name == HOLLYWOOD_TERMINAL || name.starts_with("bl-hollywood-")
}

/// The last headlines kept in state (D15's collapsed layer shows one).
pub const HEADLINE_CAP: usize = 10;

// ── Events ─────────────────────────────────────────────────────

/// A stamped Hollywood ledger line — same envelope as [`crate::Event`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HollywoodEvent {
    /// Ledger schema version — always written.
    #[serde(default = "crate::event::default_ledger_version")]
    pub v: u32,
    pub seq: u64,
    pub ts_ms: u64,
    pub by: EventBy,
    #[serde(flatten)]
    pub kind: HollywoodKind,
}

/// A Hollywood event before the store stamps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewHollywoodEvent {
    pub by: EventBy,
    #[serde(flatten)]
    pub kind: HollywoodKind,
}

impl NewHollywoodEvent {
    pub fn new(by: impl Into<EventBy>, kind: HollywoodKind) -> Self {
        NewHollywoodEvent {
            by: by.into(),
            kind,
        }
    }

    pub fn stamp(self, seq: u64, ts_ms: u64) -> HollywoodEvent {
        HollywoodEvent {
            v: crate::event::LEDGER_VERSION,
            seq,
            ts_ms,
            by: self.by,
            kind: self.kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "CardProposed embeds CardAction inline for flat ledger JSON"
)]
#[serde(tag = "kind")]
pub enum HollywoodKind {
    /// A proposed change; `action`, `why` and `base` are the card.
    #[serde(rename = "card.proposed")]
    CardProposed {
        action: CardAction,
        why: String,
        base: CardBase,
    },
    /// The user confirmed the card — execution is the stage's (H3).
    #[serde(rename = "card.applied")]
    CardApplied { card: u64 },
    /// The user dropped the card; `reason` is optional.
    #[serde(rename = "card.cancelled")]
    CardCancelled {
        card: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
    /// Hollywood withdrew its own open card: `role` is who asked, and
    /// `reason` says why. Refused on a card anyone else proposed and on
    /// one that is no longer open.
    #[serde(rename = "card.withdrawn")]
    CardWithdrawn {
        card: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
    /// A newer card replaced this open one — the two target the same
    /// fact (a role's identity, a studio setting), so a batch apply can
    /// never run both. `by_card` is the newer card's seq.
    #[serde(rename = "card.superseded")]
    CardSuperseded {
        card: u64,
        by_card: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
    /// The stage carried the action out (H3); `note` is optional.
    #[serde(rename = "card.done")]
    CardDone {
        card: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
    },
    /// The stage tried and failed; `reason` is required.
    #[serde(rename = "card.failed")]
    CardFailed { card: u64, reason: String },
    /// The base no longer held at apply time; `reason` says what moved.
    #[serde(rename = "card.stale")]
    CardStale {
        card: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
    /// Hollywood's headline, plus an optional body file under `reports/`.
    #[serde(rename = "hollywood.reported")]
    Reported {
        headline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default, skip_serializing_if = "crate::event::is_false")]
        ask: bool,
    },
    /// A message to or from Hollywood. From the user it carries `text`;
    /// to a studio's producer it carries `studio` and a `file` under
    /// `messages/` (the studio ledger's `message.queued` is the actual
    /// delivery record — this is Hollywood's own copy, R26). A
    /// stage-written notice to Hollywood carries `file` under
    /// `messages/` and, when it relays a ledger event, that event's
    /// `source_seq` (and `studio` for a studio's) — the dedup key
    /// that keeps a restart from telling it twice.
    #[serde(rename = "message.sent")]
    MessageSent {
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        studio: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_seq: Option<u64>,
        /// The studio a user's line is about, when scoped. Kept
        /// separate from `studio`, which names a notice/producer
        /// mirror's owning studio.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<String>,
        /// `"coach"` when mirroring a `hollywood coach` send; absent
        /// for user tells, producer tells and stage notices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        /// Coach signal name (`unverified_delivery`, `rework_spiral`,
        /// `open_producer_ask`, `other`) when `purpose == "coach"`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<String>,
    },
    /// The stage's lifecycle word for Hollywood's own terminal (H3):
    /// `started` when the stage ran or adopted it, `resumed` after a
    /// loss, `lost` when it vanished, `closed` when the stage stopped
    /// it on purpose — a studio's four role events folded into one
    /// kind, which is all one role needs.
    #[serde(rename = "role.state")]
    RoleState {
        state: RoleMotion,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<ActorIdentity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The person remembered a permission for Hollywood itself. Scope is
    /// always `role` with role key `hollywood`; Hollywood has no studio.
    #[serde(rename = "permit.granted")]
    PermitGranted {
        id: String,
        scope: crate::event::PermitScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        permit_kind: crate::event::PermitKind,
        rule: String,
        #[serde(default, skip_serializing_if = "crate::event::is_false")]
        outward: bool,
        from: u64,
        runner: String,
    },
    /// The person withdrew one remembered permission.
    #[serde(rename = "permit.revoked")]
    PermitRevoked { id: String, reason: String },
    /// The stage auto-answered a covered prompt instead of leaving it
    /// for the person. `role` is `hollywood`.
    #[serde(rename = "permit.used")]
    PermitUsed { grants: Vec<String>, role: String },
    /// The user's answer to a permission prompt on Hollywood's own
    /// screen — the same decision a studio role's prompt records. The
    /// stage sends the runner's one-time allow key, never "don't ask
    /// again".
    #[serde(rename = "role.approval")]
    RoleApproval { decision: ApprovalDecision },
    /// The stage's guarded send handed the message to the terminal.
    #[serde(rename = "message.delivered")]
    MessageDelivered { target: u64 },
    /// A queued stage notice skipped at send time — the event it
    /// relayed no longer stands; never pending again.
    #[serde(rename = "message.dropped")]
    MessageDropped { target: u64, reason: String },
    /// A queued user tell acknowledged out-of-band via `--answers`.
    #[serde(rename = "message.seen")]
    MessageSeen { target: u64, by_seq: u64 },
    /// The user's `backlot restart --person hollywood`: stop
    /// `bl-hollywood` and launch it again — resuming its recorded
    /// session unless `fresh` asks for a new conversation. The stage
    /// carries it out on the next tick.
    #[serde(rename = "role.restart")]
    RoleRestart {
        #[serde(default, skip_serializing_if = "crate::event::is_false")]
        fresh: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Hollywood's optional one-line progress note (D5).
    #[serde(rename = "role.progress")]
    RoleProgress { text: String },
}

/// The move one `role.state` records — a studio's `role.started`,
/// `role.resumed`, `role.lost`, `role.closed` words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleMotion {
    Started,
    Resumed,
    Lost,
    Closed,
}

impl RoleMotion {
    pub fn as_str(self) -> &'static str {
        match self {
            RoleMotion::Started => "started",
            RoleMotion::Resumed => "resumed",
            RoleMotion::Lost => "lost",
            RoleMotion::Closed => "closed",
        }
    }
}

impl HollywoodKind {
    /// The ledger's `kind` string — the confirmation line's first word.
    pub fn name(&self) -> &'static str {
        match self {
            HollywoodKind::CardProposed { .. } => "card.proposed",
            HollywoodKind::CardApplied { .. } => "card.applied",
            HollywoodKind::CardCancelled { .. } => "card.cancelled",
            HollywoodKind::CardWithdrawn { .. } => "card.withdrawn",
            HollywoodKind::CardSuperseded { .. } => "card.superseded",
            HollywoodKind::CardDone { .. } => "card.done",
            HollywoodKind::CardFailed { .. } => "card.failed",
            HollywoodKind::CardStale { .. } => "card.stale",
            HollywoodKind::Reported { .. } => "hollywood.reported",
            HollywoodKind::MessageSent { .. } => "message.sent",
            HollywoodKind::RoleState { .. } => "role.state",
            HollywoodKind::PermitGranted { .. } => "permit.granted",
            HollywoodKind::PermitRevoked { .. } => "permit.revoked",
            HollywoodKind::PermitUsed { .. } => "permit.used",
            HollywoodKind::RoleApproval { .. } => "role.approval",
            HollywoodKind::MessageDelivered { .. } => "message.delivered",
            HollywoodKind::MessageDropped { .. } => "message.dropped",
            HollywoodKind::MessageSeen { .. } => "message.seen",
            HollywoodKind::RoleRestart { .. } => "role.restart",
            HollywoodKind::RoleProgress { .. } => "role.progress",
        }
    }
}

/// What the card does when the stage carries it out (D18): the whole
/// action set, and nothing else — no card answers a permission prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CardAction {
    /// A complete `studio new` draft (D19): the cast and brief point at
    /// the card's own copies under `cards/c<n>/`, made at propose time.
    /// A card from before snapshots names Hollywood's `drafts/` folder
    /// instead and carries no snapshot.
    StudioNew {
        studio: String,
        title: String,
        /// The bound path (D4): repository, workspace directory or
        /// plain directory; member repositories are classified again
        /// at apply.
        repo: String,
        cast: String,
        brief: String,
        /// A plain directory bound with no git (D4); absent on logs
        /// that predate the field and on every other shape.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_git: bool,
        /// Existing member repositories materialized as linked
        /// worktrees inside `<studio>/workspace/`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        members: Vec<crate::members::MemberSpec>,
        /// New repositories initialized inside `<studio>/workspace/`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        new_repos: Vec<crate::members::NewRepoSpec>,
        /// The proposer's own files and their hashes — the staleness
        /// check for what `cast` and `brief` were copied from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<CardSnapshot>,
    },
    /// Stop a finished person (`role.closed`) — frees the terminal.
    Close { studio: String, person: String },
    /// Ask a closed person back (`role.reopen`).
    Reopen { studio: String, person: String },
    /// Change a task's display priority (D11).
    Priority {
        studio: String,
        task: String,
        level: Priority,
    },
    /// Pause a running task.
    Pause { studio: String, task: String },
    /// Resume a paused or blocked task.
    Resume { studio: String, task: String },
    /// Abandon a task that is not terminal.
    Abandon { studio: String, task: String },
    /// Recast a fixed role onto a new identity (`role.recast`): close
    /// the old terminal and start a fresh conversation. An actor key
    /// (`actor-<task>-c<n>`) does the same for the actor on its task.
    Recast {
        studio: String,
        person: String,
        /// The full new identity; a proposal fills the permission
        /// profile from the role's current one when none is given.
        actor: ActorIdentity,
    },
    /// Reload a live or stuck person in place (`role.restart`): stop the
    /// terminal and launch it again under the same identity, resuming
    /// the recorded session unless `fresh`.
    Restart {
        studio: String,
        person: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fresh: bool,
    },
    /// Change the studio's cast after it started (`studio.cast`), plus a
    /// `role.recast` for every fixed role the file moves. `cast` is the
    /// card's own copy under `cards/c<n>/`, made at propose time.
    Cast {
        studio: String,
        cast: String,
        /// The proposer's own file and its hash, like a `studio-new`
        /// draft's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<CardSnapshot>,
    },
    /// Reopen a finished studio (`studio.reopened`): recasts, cast
    /// changes and new tasks work again. The person's own command is
    /// `backlot studio reopen`; a card is the way Hollywood asks.
    ReopenStudio { studio: String },
    /// Finish a live studio (`studio.finished`): runs the same check and
    /// append as `backlot studio finish`. The person's own command is
    /// `backlot studio finish`; a card is the way Hollywood asks.
    FinishStudio { studio: String },
    /// Change Hollywood's own actor (`[hollywood]` in config plus a
    /// fresh restart so the new agent takes over).
    Setup {
        runner: String,
        model: String,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        permission_profile: Option<String>,
    },
    /// Execute a person-approved outward git push or `gh pr create`
    /// from the studio's validated work area (push-perms spec §2.2).
    Outward {
        studio: String,
        role: String,
        source_seq: u64,
        argv: Vec<String>,
        cwd: String,
        repo: String,
        /// Display identity of the repository the command touches: the
        /// workspace member leaf when there is one, otherwise the repo path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_label: Option<String>,
        remote_url: String,
        rule: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        commits: Vec<String>,
        #[serde(default)]
        commits_total: u32,
    },
    /// Append or update one `<entry_id>` section in the machine-local,
    /// repo-scoped notes file under `<state_dir>/repo-notes/`.
    RepoNote {
        studio: String,
        repo: String,
        entry_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_seq: Option<u64>,
    },
    /// Grant one role permission to connect over `ssh`/`scp`/`rsync` to one
    /// or more normalized remote hosts (`PermitKind::Remote`).
    RemoteAccess {
        studio: String,
        role: String,
        hosts: Vec<String>,
        command: String,
        source_seq: u64,
    },
    /// Person decision card for a director's dispute of a `changes-requested` supervisor audit.
    /// Applying overrules the supervisor (completes accept); cancelling upholds (triggers rework).
    Dispute {
        studio: String,
        task: String,
        delivery: u32,
        audit_task: String,
        range: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<Finding>,
        source_seq: u64,
    },
    /// Add, update, or retire one operator-approved house rule.
    HouseRule {
        id: String,
        op: crate::house_rules::HouseRuleOp,
        roles: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kinds: Option<Vec<StudioKind>>,
        text: String,
        why: String,
    },
}

fn cap_remote_summary_cmd(raw: &str) -> String {
    const CAP: usize = 80;
    let single: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\r' | '\n' | '\0') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = single.trim();
    if trimmed.chars().count() <= CAP {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(CAP - 1).collect();
        s.push('…');
        s
    }
}

impl CardAction {
    /// The studio the action touches.
    pub fn studio(&self) -> &str {
        match self {
            CardAction::StudioNew { studio, .. }
            | CardAction::Close { studio, .. }
            | CardAction::Reopen { studio, .. }
            | CardAction::Priority { studio, .. }
            | CardAction::Pause { studio, .. }
            | CardAction::Resume { studio, .. }
            | CardAction::Abandon { studio, .. }
            | CardAction::Recast { studio, .. }
            | CardAction::Restart { studio, .. }
            | CardAction::Cast { studio, .. }
            | CardAction::ReopenStudio { studio }
            | CardAction::FinishStudio { studio }
            | CardAction::Outward { studio, .. }
            | CardAction::RepoNote { studio, .. }
            | CardAction::RemoteAccess { studio, .. }
            | CardAction::Dispute { studio, .. } => studio,
            CardAction::Setup { .. } | CardAction::HouseRule { .. } => "hollywood",
        }
    }

    /// `close c3` — the one-line action `card list` and the summary show.
    pub fn label(&self) -> String {
        match self {
            CardAction::StudioNew { studio, title, .. } => {
                format!("studio-new {studio} '{title}'")
            }
            CardAction::Close { person, .. } => format!("close {person}"),
            CardAction::Reopen { person, .. } => format!("reopen {person}"),
            CardAction::Priority { task, level, .. } => format!("priority {task} {level}"),
            CardAction::Pause { task, .. } => format!("pause {task}"),
            CardAction::Resume { task, .. } => format!("resume {task}"),
            CardAction::Abandon { task, .. } => format!("abandon {task}"),
            CardAction::Recast { person, actor, .. } => {
                format!("recast {person} → {}", crate::recast::identity_text(actor))
            }
            CardAction::Restart { person, fresh, .. } => {
                format!("restart {person}{}", if *fresh { " (fresh)" } else { "" })
            }
            CardAction::Cast { studio, cast, .. } => format!(
                "cast {studio} ← {}",
                std::path::Path::new(cast)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| cast.clone())
            ),
            CardAction::ReopenStudio { studio } => format!("reopen studio {studio}"),
            CardAction::FinishStudio { studio } => format!("finish studio {studio}"),
            CardAction::Setup { .. } => {
                let actor = self.setup_actor().expect("Setup yields actor");
                format!("setup hollywood → {}", crate::recast::identity_text(&actor))
            }
            CardAction::Outward {
                argv, repo_label, ..
            } => {
                let command = crate::redact::redact_command(&argv.join(" "));
                repo_label
                    .as_deref()
                    .map(|repo| format!("{command} [{repo}]"))
                    .unwrap_or(command)
            }
            CardAction::RepoNote { entry_id, .. } => format!("repo-note {entry_id}"),
            CardAction::RemoteAccess {
                studio,
                role,
                hosts,
                command,
                ..
            } => format!(
                "allow {role} in {studio} to connect to {} \u{2014} {}",
                hosts.join(", "),
                cap_remote_summary_cmd(&crate::redact::redact_command(command))
            ),
            CardAction::Dispute {
                task,
                delivery,
                range,
                ..
            } => {
                if range.trim().is_empty() {
                    format!("dispute {task} d{delivery} (apply=overrule, cancel=uphold)")
                } else {
                    format!("dispute {task} d{delivery} ({range}) (apply=overrule, cancel=uphold)")
                }
            }
            CardAction::HouseRule { id, op, .. } => format!("house-rule {op} {id}"),
        }
    }

    /// Target identity carried by a `Setup` card, defaulting the
    /// permission profile to `"standard"` when omitted.
    pub fn setup_actor(&self) -> Option<ActorIdentity> {
        let CardAction::Setup {
            runner,
            model,
            effort,
            permission_profile,
        } = self
        else {
            return None;
        };
        Some(ActorIdentity {
            runner: runner.clone(),
            runner_version: None,
            model: model.clone(),
            effort: effort.clone(),
            permission_profile: permission_profile
                .clone()
                .unwrap_or_else(|| "standard".into()),
        })
    }
}

/// Format an identity with spaces around `/` for card display.
pub fn format_spaced_identity(runner: &str, model: &str, effort: Option<&str>) -> String {
    match effort {
        Some(e) if !e.is_empty() => format!("{runner} / {model} / {e}"),
        _ => format!("{runner} / {model}"),
    }
}

/// Render `Hollywood: <old> → <new>` for a `Setup` card.
pub fn format_setup_transition(
    old: Option<&ActorIdentity>,
    runner: &str,
    model: &str,
    effort: Option<&str>,
) -> String {
    let new = format_spaced_identity(runner, model, effort);
    let old_str = match old {
        Some(a) => format_spaced_identity(&a.runner, &a.model, a.effort.as_deref()),
        None => "(unset)".into(),
    };
    format!("Hollywood: {old_str} → {new}")
}

/// What a card was proposed against — the fact that must still hold
/// when the user applies it. [`stale`] re-checks it against the
/// studio's state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "base", rename_all = "snake_case")]
pub enum CardBase {
    /// No such studio existed — a `studio-new` goes stale the moment
    /// the name is taken by any path.
    StudioAbsent,
    /// The person was `held` — a `close` that lands on a live,
    /// released or lost role no longer frees anything.
    PersonHeld,
    /// The person was closed and free — a `reopen` that lands on a
    /// live or already-held role is stale.
    PersonClosed,
    /// The task had this priority — a `priority` card only re-states
    /// what it saw; a different one since makes it stale.
    TaskPriority { was: Priority },
    /// The task had this status.
    TaskStatus { was: TaskStatus },
    /// The fixed role played this identity — a recast that lands on
    /// another one, or a finished studio, is stale.
    RoleIdentity { actor: ActorIdentity },
    /// The person was live or lost — a `restart` that lands on a closed
    /// person (reopen is that) or a finished studio is stale.
    PersonRestartable,
    /// The studio's newest `studio.cast` was this seq (`0` = never
    /// changed) — a `cast` card whose settings event has moved since is
    /// stale.
    CastSeq { was: u64 },
    /// The studio was finished — a `studio reopen` that lands on a
    /// studio still running is stale.
    StudioFinished,
    /// The studio was not finished and had this many tasks — a
    /// `finish-studio` card goes stale if the studio was finished or
    /// got a new task since.
    StudioNotFinished { tasks: usize },
    /// Hollywood's configured identity at proposal time (`None` when
    /// `[hollywood]` was not yet set).
    HollywoodIdentity { actor: Option<ActorIdentity> },
    /// Expected git repository `HEAD` and remote ref state at proposal time.
    GitHead {
        repo: String,
        head_oid: String,
        remote_ref: String,
        remote_oid: String,
    },
    /// Expected `(canonical_repo, entry_id)` section digest at proposal time
    /// (`None` when the section did not exist yet).
    RepoNoteEntry {
        repo: String,
        entry_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prev_sha256: Option<String>,
    },
    /// The role key still lacks a `PermitKind::Remote` grant for those hosts.
    MissingRemoteGrants,
    /// Open supervisor dispute awaiting person decision on `(studio, task, delivery, audit_task)`.
    DisputePending {
        studio: String,
        task: String,
        delivery: u32,
        audit_task: String,
    },
    /// Expected house-rule revision at proposal time (`None` when adding a new rule).
    HouseRuleRevision {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prev_revision: Option<u64>,
    },
}

// ── Staleness ──────────────────────────────────────────────────

/// `Some(reason)` when `base` no longer holds against `studio`
/// (`None` = the studio's ledger has no events). A card whose base
/// still stands answers `None` — the apply may proceed.
pub fn stale(action: &CardAction, base: &CardBase, studio: Option<&StudioState>) -> Option<String> {
    let name = action.studio();
    match base {
        CardBase::MissingRemoteGrants => {
            let CardAction::RemoteAccess { role, hosts, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is finished"));
            }
            let granted = crate::permit::remote_hosts_for(s, role);
            if hosts.iter().all(|h| granted.contains(h)) {
                return Some(format!(
                    "{role} already has remote access to {}",
                    hosts.join(", ")
                ));
            }
            None
        }
        CardBase::DisputePending {
            studio: bstudio,
            task: btask,
            delivery: bdel,
            audit_task: baudit,
        } => {
            let CardAction::Dispute {
                studio: astudio,
                task: atask,
                delivery: adel,
                audit_task: aaudit,
                ..
            } = action
            else {
                return Some("base does not match the action".into());
            };
            if (bstudio, btask, bdel, baudit) != (astudio, atask, adel, aaudit) {
                return Some("base does not match the action".into());
            }
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is finished"));
            }
            let Some(t) = s.tasks.get(btask) else {
                return Some(format!("no task '{btask}'"));
            };
            if t.status != TaskStatus::PendingSupervision {
                return Some(format!(
                    "task '{btask}' is {}, not pending supervision",
                    status_str(t.status)
                ));
            }
            let open = t.latest_supervision.as_ref().is_some_and(|o| {
                o.disputed
                    && o.dispute_decision.is_none()
                    && o.audit_task == *baudit
                    && o.delivery == *bdel
            });
            if !open {
                return Some(format!("dispute on '{btask}' is no longer open"));
            }
            None
        }
        CardBase::RepoNoteEntry { .. } => match action {
            CardAction::RepoNote { .. } => None,
            _ => Some("base does not match the action".into()),
        },
        CardBase::HouseRuleRevision { .. } => match action {
            CardAction::HouseRule { .. } => None,
            _ => Some("base does not match the action".into()),
        },
        CardBase::GitHead { .. } => {
            let CardAction::Outward { .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            s.finished
                .is_some()
                .then(|| format!("studio '{name}' is finished"))
        }
        CardBase::HollywoodIdentity { .. } => match action {
            CardAction::Setup { .. } => None,
            _ => Some("base does not match the action".into()),
        },
        CardBase::StudioAbsent => studio
            .is_some()
            .then(|| format!("studio '{name}' exists now")),
        CardBase::PersonHeld => {
            let CardAction::Close { person, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            match s.roles.get(person) {
                None => Some(format!("no role '{person}'")),
                Some(r) if r.held => None,
                Some(r) => Some(format!("'{person}' is {}", lifecycle_str(r.lifecycle()))),
            }
        }
        CardBase::PersonClosed => {
            let CardAction::Reopen { person, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            match s.roles.get(person) {
                None => Some(format!("no role '{person}'")),
                Some(r) if r.held => Some(format!("'{person}' is held again")),
                Some(r) if r.lifecycle() == RoleLifecycle::Closed => None,
                Some(r) => Some(format!("'{person}' is {}", lifecycle_str(r.lifecycle()))),
            }
        }
        CardBase::TaskPriority { was } => {
            let CardAction::Priority { task, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            match s.tasks.get(task) {
                None => Some(format!("no task '{task}'")),
                Some(t) if t.priority == *was => None,
                Some(t) => Some(format!("'{task}' priority is {} now", t.priority)),
            }
        }
        CardBase::TaskStatus { was } => {
            let (CardAction::Pause { task, .. }
            | CardAction::Resume { task, .. }
            | CardAction::Abandon { task, .. }) = action
            else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            match s.tasks.get(task) {
                None => Some(format!("no task '{task}'")),
                Some(t) if t.status == *was => None,
                Some(t) => Some(format!("'{task}' is {} now", status_str(t.status))),
            }
        }
        CardBase::RoleIdentity { actor } => {
            let CardAction::Recast { person, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is finished"));
            }
            // A fixed role or an actor key both answer their current
            // identity through the recast rule.
            match crate::recast::current_identity(s, person) {
                Err(_) => Some(format!("no person '{person}'")),
                Ok(None) => Some(format!("no person '{person}'")),
                Ok(Some(current)) if crate::recast::same_identity(&current, actor) => None,
                Ok(Some(current)) => Some(format!(
                    "'{person}' is {} now",
                    crate::recast::identity_text(&current)
                )),
            }
        }
        CardBase::PersonRestartable => {
            let CardAction::Restart { person, .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is finished"));
            }
            match s.roles.get(person) {
                None => Some(format!("no role '{person}'")),
                Some(r) if r.lifecycle() == RoleLifecycle::Closed => {
                    Some(format!("'{person}' is closed — reopen brings it back"))
                }
                Some(_) => None,
            }
        }
        CardBase::CastSeq { was } => {
            let CardAction::Cast { .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is finished"));
            }
            let now = s.cast_seq.unwrap_or(0);
            if now == *was {
                None
            } else if *was == 0 {
                Some("the studio's cast changed since this card was proposed".into())
            } else {
                Some(format!(
                    "the cast changed again since this card was proposed (now event {now})"
                ))
            }
        }
        CardBase::StudioFinished => {
            let CardAction::ReopenStudio { .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                None
            } else {
                Some(format!("studio '{name}' is not finished"))
            }
        }
        CardBase::StudioNotFinished { tasks } => {
            let CardAction::FinishStudio { .. } = action else {
                return Some("base does not match the action".into());
            };
            let Some(s) = studio else {
                return Some(format!("no studio '{name}'"));
            };
            if s.finished.is_some() {
                return Some(format!("studio '{name}' is already finished"));
            }
            if s.tasks.len() != *tasks {
                return Some(format!(
                    "studio '{name}' got new tasks since this card was proposed"
                ));
            }
            None
        }
    }
}

/// The action kinds that carry one obvious target, and so supersede an
/// older open card on the same target rather than sitting beside it —
/// a batch apply could otherwise run both, the second undoing the
/// first (field notes §1.3):
///
/// - `recast` — one role's identity (a fixed seat or an actor key);
/// - `restart` — one person's terminal;
/// - `cast` — one studio's settings;
/// - `reopen studio` — one studio's finished state;
/// - `finish studio` — one studio's open state;
/// - `studio-new` — one studio name;
/// - `setup` — Hollywood's own identity.
///
/// A task's state, priority and person lifecycle are tasks' and
/// people's own; two cards on different targets never conflict, so
/// nothing else supersedes.
pub fn supersedes(new: &CardAction, old: &CardAction) -> bool {
    match (new, old) {
        (
            CardAction::Recast {
                studio: ns,
                person: np,
                ..
            },
            CardAction::Recast {
                studio: os,
                person: op,
                ..
            },
        ) => ns == os && np == op,
        (
            CardAction::Restart {
                studio: ns,
                person: np,
                ..
            },
            CardAction::Restart {
                studio: os,
                person: op,
                ..
            },
        ) => ns == os && np == op,
        (CardAction::Cast { studio: ns, .. }, CardAction::Cast { studio: os, .. }) => ns == os,
        (CardAction::ReopenStudio { studio: ns }, CardAction::ReopenStudio { studio: os }) => {
            ns == os
        }
        (CardAction::FinishStudio { studio: ns }, CardAction::FinishStudio { studio: os }) => {
            ns == os
        }
        (CardAction::StudioNew { studio: ns, .. }, CardAction::StudioNew { studio: os, .. }) => {
            ns == os
        }
        (CardAction::Setup { .. }, CardAction::Setup { .. }) => true,
        (
            CardAction::RepoNote {
                repo: nr,
                entry_id: ne,
                ..
            },
            CardAction::RepoNote {
                repo: or,
                entry_id: oe,
                ..
            },
        ) => nr == or && ne == oe,
        (
            CardAction::Dispute {
                studio: ns,
                task: nt,
                audit_task: na,
                ..
            },
            CardAction::Dispute {
                studio: os,
                task: ot,
                audit_task: oa,
                ..
            },
        ) => ns == os && nt == ot && na == oa,
        (CardAction::HouseRule { id: ni, .. }, CardAction::HouseRule { id: oi, .. }) => ni == oi,
        _ => false,
    }
}

/// Check a `HouseRule` card's [`CardBase::HouseRuleRevision`] against the
/// rule's current revision on disk (`None` when absent).
pub fn stale_house_rule(
    action: &CardAction,
    base: &CardBase,
    current_revision: Option<u64>,
) -> Option<String> {
    let (
        CardAction::HouseRule { id, op, .. },
        CardBase::HouseRuleRevision {
            id: bid,
            prev_revision,
        },
    ) = (action, base)
    else {
        return Some("base does not match house-rule card".into());
    };
    if id != bid {
        return Some("base target disagrees with house-rule card".into());
    }
    if *prev_revision != current_revision {
        return Some(format!(
            "house rule '{id}' changed since this card was proposed"
        ));
    }
    if *op == crate::house_rules::HouseRuleOp::Add && current_revision.is_some() {
        return Some(format!("house rule '{id}' already exists"));
    }
    if matches!(
        op,
        crate::house_rules::HouseRuleOp::Update | crate::house_rules::HouseRuleOp::Retire
    ) && current_revision.is_none()
    {
        return Some(format!("house rule '{id}' no longer exists"));
    }
    None
}

/// Check a `RepoNote` card's [`CardBase::RepoNoteEntry`] against the current
/// SHA-256 digest of `(canonical_repo, entry_id)` on disk.
pub fn stale_repo_note(
    action: &CardAction,
    base: &CardBase,
    current_sha256: Option<&str>,
) -> Option<String> {
    let (
        CardAction::RepoNote { repo, entry_id, .. },
        CardBase::RepoNoteEntry {
            repo: brepo,
            entry_id: beid,
            prev_sha256,
        },
    ) = (action, base)
    else {
        return Some("base does not match repo-note card".into());
    };
    if repo != brepo || entry_id != beid {
        return Some("base target disagrees with repo-note card".into());
    }
    if prev_sha256.as_deref() != current_sha256 {
        return Some(format!(
            "repo-note '{entry_id}' changed since this card was proposed"
        ));
    }
    None
}

/// Check a `Setup` card's [`CardBase::HollywoodIdentity`] against the
/// current configured `[hollywood]` identity (`None` = unset).
pub fn stale_hollywood(base: &CardBase, current: Option<&ActorIdentity>) -> Option<String> {
    let CardBase::HollywoodIdentity { actor: expected } = base else {
        return Some("base does not match setup card".into());
    };
    match (expected.as_ref(), current) {
        (None, None) => None,
        (None, Some(cur)) => Some(format!(
            "hollywood is configured as {} now",
            crate::recast::identity_text(cur)
        )),
        (Some(exp), None) => Some(format!(
            "hollywood config was cleared (expected {})",
            crate::recast::identity_text(exp)
        )),
        (Some(exp), Some(cur)) if crate::recast::same_identity(exp, cur) => None,
        (Some(_), Some(cur)) => Some(format!(
            "hollywood is {} now",
            crate::recast::identity_text(cur)
        )),
    }
}

fn lifecycle_str(l: RoleLifecycle) -> &'static str {
    match l {
        RoleLifecycle::Live => "live",
        RoleLifecycle::Lost => "lost",
        RoleLifecycle::Closed => "closed",
    }
}

/// A task status as one word — refusals and card details share it.
pub fn status_str(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Created => "created",
        TaskStatus::Running => "running",
        TaskStatus::Delivered => "delivered",
        TaskStatus::PendingSupervision => "pending supervision",
        TaskStatus::Accepted => "accepted",
        TaskStatus::PartiallyAccepted => "partially accepted",
        TaskStatus::Paused => "paused",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Abandoned => "abandoned",
        TaskStatus::AtCap => "at cap",
        TaskStatus::TakenOver => "taken over",
    }
}
