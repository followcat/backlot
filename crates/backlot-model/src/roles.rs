//! Who may record what (S9b part 1): append-time role rules keyed on
//! `by.role`, run from `validate` so every append path is covered.
//! Replay stays permissive — an old log replays whatever it holds.
//!
//! - An actor key (`actor-<task>-c<n>`) may record only its own
//!   task's delivery while it is the current cast, its own task's
//!   `blocked` state, and purpose-free `tell`/`ask` messages.
//! - The bare `actor` kind name is no caller at all (S9g): every
//!   kind refuses, pointing at the key an actor records under.
//! - The writer may record only `plan.published` and the same
//!   messages.
//! - `hollywood` — the overseer — may record only a plain `tell`
//!   message to a studio's producer (R26); its own ledger holds
//!   everything else it says.
//! - `task.delivered` from anyone who is not that task's current
//!   actor is the user's alone — producer and director do not
//!   deliver.
//! - Answering a role's permission prompt (`role.approval`) is the
//!   user's alone (C2B-05) — no producer or director answers it.

use crate::design::DesignSlot;
use crate::event::{EventKind, NewEvent, TaskStateChange};
use crate::refusal::Refusal;
use crate::state::{StudioState, actor_task};

/// The fixed seats a studio cast can name, in display and slot order.
pub const FIXED_ROLES: &[&str] = &["producer", "director", "writer", "supervisor"];

/// Whether `role` is one fixed seat's key. The supervisor is optional
/// in a cast, but its key is fixed wherever fixed-role rules apply.
pub fn is_fixed(role: &str) -> bool {
    FIXED_ROLES.contains(&role)
}

/// The refusal a refused role sees: `role '<r>' cannot do this; <who> can`.
fn cannot(role: &str, who: &'static str) -> Refusal {
    Refusal::RoleBound {
        role: role.into(),
        who,
    }
}

/// `task.delivered` is the task's current cast's own step —
/// `actor-<task>-c<casts.len()>` — or the user's. `check` calls it,
/// and the CLI calls it before resolving the commit range so a
/// refused role hears "cannot do this", not a git error.
pub fn may_deliver(state: &StudioState, role: &str, task: &str) -> Result<(), Refusal> {
    // The bare kind name is no caller — an actor delivers under its
    // `actor-<task>-c<n>` key (S9g).
    if role == "actor" {
        return Err(Refusal::BareActor);
    }
    let allowed = match actor_task(role) {
        Some(own) if own == task => {
            let n = state.tasks.get(task).map(|t| t.casts.len()).unwrap_or(0);
            n > 0 && role == format!("actor-{task}-c{n}")
        }
        None => role == "user",
        Some(_) => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(cannot(role, "the task's current actor or the user"))
    }
}

/// The gate: whitelists for actor and writer keys, then the
/// user-only delivery rule. Runs before the per-kind state checks so
/// a refused role hears "cannot do this" ahead of any other refusal.
pub fn check(state: &StudioState, new: &NewEvent) -> Result<(), Refusal> {
    let role = new.by.role.as_str();
    // The bare kind name is no caller — a pre-key terminal would
    // record the forbidden kinds under it otherwise (S9g).
    if role == "actor" {
        return Err(Refusal::BareActor);
    }
    // Hollywood talks *to* studios, never inside them: `tell producer`,
    // `coach`, and `studio.held`/`studio.unheld` are all a studio
    // ledger takes from it — no reports, no other kind.
    if role == crate::hollywood::HOLLYWOOD {
        return match &new.kind {
            EventKind::MessageQueued {
                to, purpose: None, ..
            } if to == "producer" => Ok(()),
            EventKind::MessageQueued {
                purpose: Some(p), ..
            } if p == "coach" => Ok(()),
            EventKind::StudioHeld { .. }
            | EventKind::StudioUnheld { .. }
            | EventKind::StudioParked { .. }
            | EventKind::StudioUnparked { .. } => Ok(()),
            _ => Err(cannot(
                role,
                "its 'tell <studio> producer' or a studio person",
            )),
        };
    }
    if let EventKind::PermitGranted { .. }
    | EventKind::PermitConstraints { .. }
    | EventKind::PermitRevoked { .. } = &new.kind
    {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    // Answering any role's permission prompt is the person's alone
    // (C2B-05): the once-only and scoped approve paths share this rule,
    // so no producer or director records `role.approval`.
    if let EventKind::RoleApproval { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if let EventKind::PermitUsed { .. } = &new.kind {
        return if role == "stage" {
            Ok(())
        } else {
            Err(cannot(role, "the stage"))
        };
    }
    // Recasting a fixed role is the user's — a card's execution appends
    // it under `by: user` too, so a role terminal never records one.
    if let EventKind::RoleRecast { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    // Changing the studio's cast after creation is the person's alone:
    // a card's execution appends `studio.cast` under `by: user` too, so
    // no role terminal can change the roles, candidates or limits.
    if matches!(
        &new.kind,
        EventKind::StudioCast { .. } | EventKind::StudioPolicy { .. }
    ) {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    // Adding a repository records outward-push facts and is therefore
    // the person's alone on every layer, exactly like changing the cast.
    if matches!(
        &new.kind,
        EventKind::StudioMemberAdded { .. } | EventKind::StudioConverted { .. }
    ) {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if let Some(own) = actor_task(role) {
        return match &new.kind {
            EventKind::TaskDelivered { task, .. } | EventKind::SupervisionVerdict { task, .. } => {
                may_deliver(state, role, task)
            }
            EventKind::TaskState { task, state, .. }
                if *state == TaskStateChange::Blocked && task == own =>
            {
                Ok(())
            }
            EventKind::MessageQueued {
                to,
                purpose,
                for_role: None,
                ..
            } if purpose.as_deref().is_none_or(|p| p == "ask")
                || (purpose.as_deref() == Some("consult") && to == "supervisor") =>
            {
                Ok(())
            }
            EventKind::RoleRefused { .. }
            | EventKind::OutwardRequested { .. }
            | EventKind::StudioHalted { .. } => Ok(()),
            EventKind::ArtifactFrozen { source_task, .. }
                if source_task.as_deref().is_none_or(|t| t == own) =>
            {
                Ok(())
            }
            EventKind::DeliveryEvidence { task, .. }
            | EventKind::EvidencePreflightPassed { task, .. }
            | EventKind::EvidenceRunRecorded { task, .. }
                if task == own =>
            {
                Ok(())
            }
            EventKind::RoleProgress {
                role: target, task, ..
            } if target == role && task.as_deref().is_none_or(|t| t == own) => Ok(()),
            _ => Err(cannot(role, who_can(&new.kind))),
        };
    }
    if role == "supervisor" {
        let ok = match &new.kind {
            EventKind::MessageQueued {
                to,
                purpose,
                for_role: None,
                ..
            } => {
                (purpose.as_deref() == Some("consult-answer"))
                    || (to == "user" && matches!(purpose.as_deref(), None | Some("ask")))
            }
            EventKind::TaskState { state, .. } if *state == TaskStateChange::Blocked => true,
            EventKind::RoleProgress {
                role: target,
                task: None,
                ..
            } if target == role => true,
            EventKind::RoleRefused { .. } | EventKind::OutwardRequested { .. } => true,
            _ => false,
        };
        return if ok {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if role == "writer" {
        let ok = match &new.kind {
            EventKind::PlanPublished { .. }
            | EventKind::ArtifactFrozen { .. }
            | EventKind::RoleRefused { .. }
            | EventKind::OutwardRequested { .. }
            | EventKind::StudioHalted { .. } => true,
            EventKind::DesignEntry {
                slot: DesignSlot::Proposal | DesignSlot::Supplement,
                ..
            } => true,
            EventKind::MessageQueued {
                purpose,
                for_role: None,
                ..
            } => purpose.as_deref().is_none_or(|p| p == "ask"),
            EventKind::RoleProgress {
                role: target,
                task: None,
                ..
            } => target == role,
            _ => false,
        };
        return if ok {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    // Task tiering is creation/casting metadata: the same people who
    // may create and cast a task, and never the stage automation.
    if matches!(
        &new.kind,
        EventKind::TaskTier { .. } | EventKind::TaskPolicy { .. }
    ) {
        return if matches!(role, "user" | "producer" | "director") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    // `task.checked` is the stage's own word — the actor's `--check`
    // stays actor-reported on `task.delivered`, never here.
    if let EventKind::TaskChecked { .. } = &new.kind {
        return if role == "stage" {
            Ok(())
        } else {
            Err(cannot(role, "the stage"))
        };
    }
    if let EventKind::AskAnswered { .. }
    | EventKind::OutwardCompleted { .. }
    | EventKind::SupervisionStarted { .. }
    | EventKind::SupervisionRetry { .. }
    | EventKind::SupervisionSkipped { .. } = &new.kind
    {
        return if role == "stage" {
            Ok(())
        } else {
            Err(cannot(role, "the stage"))
        };
    }
    if let EventKind::DisputeDecided { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if let EventKind::TaskSupervised { .. } | EventKind::TaskDisputed { .. } = &new.kind {
        return if matches!(role, "user" | "producer" | "director") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if let EventKind::AskAcknowledged { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if let EventKind::TaskDelivered { task, .. }
    | EventKind::DeliveryEvidence { task, .. }
    | EventKind::SupervisionVerdict { task, .. } = &new.kind
    {
        return may_deliver(state, role, task);
    }
    if let EventKind::RoleProgress {
        role: target, task, ..
    } = &new.kind
    {
        return if matches!(role, "producer" | "director" | "supervisor")
            && target == role
            && task.is_none()
        {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if let EventKind::StudioDeleted { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    // Reopening a finished studio is the person's alone: a card's
    // execution appends it `by: user` too, and Hollywood may only ask
    // with a `reopen-studio` card.
    if let EventKind::StudioReopened { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if let EventKind::StudioWorker { .. } = &new.kind {
        return if role == "stage" {
            Ok(())
        } else {
            Err(cannot(role, "the stage"))
        };
    }
    // Recording or changing the studio's kind is the person's, or the
    // producer's when it writes down what the person agreed.
    if let EventKind::StudioKindSet { .. } = &new.kind {
        return if matches!(role, "user" | "producer") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if let EventKind::StudioHalted { .. } = &new.kind {
        return if matches!(role, "user" | "producer" | "director") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if let EventKind::StudioResumed { .. } = &new.kind {
        return if matches!(role, "user" | "producer" | "director") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if let EventKind::StudioCoach { .. } = &new.kind {
        return if role == "user" {
            Ok(())
        } else {
            Err(cannot(role, "the user"))
        };
    }
    if matches!(
        &new.kind,
        EventKind::StudioHeld { .. } | EventKind::StudioUnheld { .. }
    ) {
        return if matches!(role, "user" | crate::hollywood::HOLLYWOOD) {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    if matches!(
        &new.kind,
        EventKind::StudioParked { .. } | EventKind::StudioUnparked { .. }
    ) {
        return if matches!(role, "user" | crate::hollywood::HOLLYWOOD | "stage") {
            Ok(())
        } else {
            Err(cannot(role, who_can(&new.kind)))
        };
    }
    match &new.kind {
        EventKind::DesignOpened { .. } => {
            if !matches!(role, "producer" | "user") {
                return Err(cannot(role, who_can(&new.kind)));
            }
        }
        EventKind::DesignEntry { slot, .. } => {
            let ok = match slot {
                DesignSlot::Proposal => role == "writer",
                DesignSlot::Buildability => role == "director",
                DesignSlot::Summary => role == "producer",
                DesignSlot::Supplement => matches!(role, "writer" | "director"),
                DesignSlot::UserInput => matches!(role, "user" | "producer" | "stage"),
                DesignSlot::Unknown => false,
            };
            if !ok {
                return Err(cannot(role, who_can(&new.kind)));
            }
        }
        EventKind::DesignSigned { .. } if role != "user" => {
            return Err(cannot(role, who_can(&new.kind)));
        }
        EventKind::MessageQueued {
            purpose: Some(purpose),
            ..
        } if matches!(purpose.as_str(), "decision" | "repo_note")
            && !matches!(role, "director" | "producer" | "user") =>
        {
            return Err(cannot(role, who_can(&new.kind)));
        }
        EventKind::MessageQueued {
            purpose: Some(purpose),
            ..
        } if purpose == "coach" => {
            return Err(cannot(role, who_can(&new.kind)));
        }
        EventKind::MessageQueued {
            purpose: Some(purpose),
            ..
        } if purpose == "house_rules" && role != "stage" => {
            return Err(cannot(role, who_can(&new.kind)));
        }
        EventKind::MessageQueued {
            for_role: Some(_), ..
        } if role != "stage" => {
            return Err(cannot(role, who_can(&new.kind)));
        }
        _ => {}
    }
    Ok(())
}

/// Who may record `kind`, for the refusal's "… can": the step's
/// owner per `docs/studio/guide.md`, matching the CLI's own gates,
/// or the stage for the ledger-internal events.
fn who_can(kind: &EventKind) -> &'static str {
    match kind {
        EventKind::StudioCreated { .. }
        | EventKind::StudioCast { .. }
        | EventKind::StudioPolicy { .. }
        | EventKind::StudioMemberAdded { .. }
        | EventKind::StudioConverted { .. }
        | EventKind::StudioDeleted { .. } => "the user",
        EventKind::RoleStarted { .. }
        | EventKind::RoleLost { .. }
        | EventKind::RoleResumed { .. }
        | EventKind::RoleClosed { .. }
        | EventKind::RoleSession { .. }
        | EventKind::StageAnswered { .. }
        | EventKind::AskAnswered { .. }
        | EventKind::MessageDelivered { .. }
        | EventKind::MessageDropped { .. }
        | EventKind::AttentionRaised { .. }
        | EventKind::AttentionEscalated { .. }
        | EventKind::AttentionCleared { .. }
        | EventKind::TaskChecked { .. }
        | EventKind::StudioWorker { .. }
        | EventKind::OutwardCompleted { .. }
        | EventKind::SupervisionStarted { .. }
        | EventKind::SupervisionRetry { .. }
        | EventKind::SupervisionSkipped { .. } => "the stage",
        EventKind::AskAcknowledged { .. } => "the user",
        EventKind::PermitGranted { .. }
        | EventKind::PermitConstraints { .. }
        | EventKind::PermitRevoked { .. } => "the user",
        EventKind::RoleApproval { .. } => "the user",
        EventKind::PermitUsed { .. } => "the stage",
        EventKind::RoleReopen { .. }
        | EventKind::RoleRelease { .. }
        | EventKind::RoleRestart { .. }
        | EventKind::TaskPriority { .. } => "the user or the director",
        EventKind::RoleRecast { .. } => "the user",
        EventKind::ReqVersion { .. } => "the producer or the user",
        EventKind::PlanPublished { .. } => "the writer",
        EventKind::TaskDelivered { .. }
        | EventKind::DeliveryEvidence { .. }
        | EventKind::SupervisionVerdict { .. } => "the task's current actor or the user",
        EventKind::TaskState {
            state: TaskStateChange::Blocked,
            ..
        } => "the task's own actor or a person",
        EventKind::TaskCreated { .. }
        | EventKind::TaskTier { .. }
        | EventKind::TaskPolicy { .. }
        | EventKind::TaskCast { .. }
        | EventKind::TaskState { .. }
        | EventKind::TaskReviewed { .. }
        | EventKind::TaskFinding { .. }
        | EventKind::TaskSupervised { .. }
        | EventKind::TaskDisputed { .. }
        | EventKind::Correction { .. } => "the user, the producer or the director",
        EventKind::DisputeDecided { .. } => "the user",
        EventKind::Unknown { .. } => "nobody (read-only unknown record)",
        EventKind::MessageQueued {
            purpose, for_role, ..
        } => {
            if for_role.is_some() {
                "the stage"
            } else if purpose.is_none() {
                "a person"
            } else if matches!(purpose.as_deref(), Some("decision") | Some("repo_note")) {
                "the user, the producer or the director"
            } else if purpose.as_deref() == Some("coach") {
                "hollywood"
            } else if purpose.as_deref() == Some("house_rules") {
                "the stage"
            } else {
                "the producer or the stage"
            }
        }
        EventKind::ReportSent { .. } => "the director or the producer",
        EventKind::RoleRefused { .. } => "a role or the stage",
        EventKind::OutwardRequested { .. } => "a studio role",
        EventKind::RoleProgress { .. } => "a studio role",
        EventKind::StudioFinished { .. } => "the user",
        EventKind::StudioReopened { .. } => "the user",
        EventKind::DesignOpened { .. } => "the producer or the user",
        EventKind::DesignEntry { slot, .. } => match slot {
            crate::design::DesignSlot::Proposal => "the writer",
            crate::design::DesignSlot::Buildability => "the director",
            crate::design::DesignSlot::Summary => "the producer",
            crate::design::DesignSlot::Supplement => "the writer or the director",
            crate::design::DesignSlot::UserInput => "the user, the producer or the stage",
            crate::design::DesignSlot::Unknown => "no role (unknown design slot)",
        },
        EventKind::DesignSigned { .. } => "the user",
        EventKind::StudioKindSet { .. } => "the user or the producer",
        EventKind::StudioHalted { .. } => "any studio role or the user",
        EventKind::StudioResumed { .. } => "the user, the producer or the director",
        EventKind::StudioCoach { .. } => "the user",
        EventKind::StudioHeld { .. } | EventKind::StudioUnheld { .. } => "the user or hollywood",
        EventKind::StudioParked { .. } | EventKind::StudioUnparked { .. } => {
            "the user, hollywood, or the stage"
        }
        EventKind::ArtifactFrozen { .. } => "a studio role, the user, or the stage",
        EventKind::EvidencePreflightPassed { .. } | EventKind::EvidenceRunRecorded { .. } => {
            "the task's actor, the director, the producer, the user, or the stage"
        }
    }
}
