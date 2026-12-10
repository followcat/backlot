//! Automatic studio parking. The model answers what the ledger owes;
//! this pass adds the stage-only facts — live work readings, hook
//! signal times, running checks and in-memory outward executions — and
//! appends `studio.parked` / `studio.unparked` at most once per tick.

use std::path::Path;

use backlot_model::event::EventKind;
use backlot_model::state::StudioState;
use backlot_model::summary::Work;

use crate::cli::Fail;
use crate::daemon::Stage;

/// The work condition whose arrival unparks a studio. A message alone
/// is absent by design: it wakes only the addressed fixed seat.
pub(crate) fn unpark_cause(state: &StudioState) -> Option<&'static str> {
    if state.finished.is_some() || state.parked.is_none() {
        return None;
    }
    if backlot_model::park::actor_wanted(state).is_some() {
        return Some("task.created");
    }
    if backlot_model::wanted::writer_wanted(state) {
        return Some("writer wanted");
    }
    if !backlot_model::wanted::owed_consults(state).is_empty() {
        return Some("consult owed");
    }
    if backlot_model::park::role_step(state).is_some() {
        return Some("next step");
    }
    None
}

fn fixed_reading(stage: &Stage, studio: &str, role: &str) -> Option<Work> {
    stage
        .work
        .borrow()
        .get(&(studio.to_string(), role.to_string()))
        .copied()
}

fn latest_hook_work_ms(stage: &Stage, studio: &str, state: &StudioState) -> u64 {
    let map = stage.last_signal.borrow();
    state
        .roles
        .keys()
        .filter_map(|role| map.get(&(studio.to_string(), role.clone())))
        .filter(|s| matches!(s.work(), Some(Work::Working | Work::Blocked)))
        .map(|s| s.ts_ms)
        .max()
        .unwrap_or(0)
}

fn resumable_seat(state: &StudioState, role: &str) -> bool {
    let Some(r) = state.roles.get(role) else {
        return false;
    };
    r.session_id.is_some()
        && state
            .fixed_identity(role)
            .or(r.actor.as_ref())
            .is_some_and(|a| backlot_model::park::resumable_runner(&a.runner))
}

/// Every reason the full automatic park predicate must wait. The order
/// is stable so a refusal names the most actionable fact first.
pub(crate) fn automatic_blockers(
    stage: &Stage,
    studio: &str,
    state: &StudioState,
    now_ms: u64,
) -> Vec<String> {
    let Some(cfg) = &state.studio else {
        return vec!["the studio is not created".into()];
    };
    if state.finished.is_some() || state.parked.is_some() || cfg.park_after_s == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = backlot_model::park::ledger_blockers(state)
        .into_iter()
        .map(|b| b.detail)
        .collect();
    if stage.checking.borrow().contains_key(studio) {
        out.push("a stage check is running".into());
    }
    if stage
        .outward_running
        .borrow()
        .values()
        .any(|run| run.studio == studio)
    {
        out.push("an outward request is executing".into());
    }
    // S7-4a: never park while a wake batch is inside its coalesce window,
    // nor while a live role still owns mail the stage has not sent.
    if stage
        .coalesce_deadlines
        .borrow()
        .keys()
        .any(|(s, _)| s == studio)
    {
        out.push("a coalesced wake is waiting".into());
    }
    if live_role_mail_pending(state) {
        out.push("a live role has undelivered mail".into());
    }
    for role in backlot_model::roles::FIXED_ROLES {
        let Some(r) = state.roles.get(*role) else {
            continue;
        };
        if !r.live {
            continue;
        }
        if fixed_reading(stage, studio, role) != Some(Work::Waiting) {
            out.push(format!("{role} is not idle"));
        }
    }
    for role in ["producer", "director"] {
        if !resumable_seat(state, role) {
            out.push(format!("{role} has no resumable recorded session"));
        }
    }
    if out.is_empty() {
        let park_after_ms = u64::from(cfg.park_after_s) * 1000;
        let quiet_since = backlot_model::park::last_role_or_person_activity_ms(state)
            .max(latest_hook_work_ms(stage, studio, state));
        if quiet_since == 0 || now_ms.saturating_sub(quiet_since) < park_after_ms {
            out.push("the studio has not been quiet long enough".into());
        }
    }
    out
}

/// Whether a live role still has mail the stage has not sent: an
/// undelivered message (a `repo_note` is bridged, never delivered, and
/// `to: user` belongs to the person) or an undelivered report. Parking
/// must never strand one of them.
fn live_role_mail_pending(state: &StudioState) -> bool {
    state.roles.iter().any(|(role, r)| {
        r.live
            && (state.messages.iter().any(|m| {
                m.to == *role
                    && m.to != "user"
                    && !m.delivered
                    && !m.dropped
                    && m.purpose.as_deref() != Some("repo_note")
            }) || state
                .reports
                .iter()
                .any(|rep| rep.to == *role && rep.to != "user" && !rep.delivered))
    })
}

fn append(dir: &Path, kind: EventKind) -> Result<bool, Fail> {
    match crate::act::record(dir, kind) {
        Ok(_) => Ok(true),
        // A concurrent append can make the predicate stale between the
        // snapshot and the ledger lock. That is a next-tick decision,
        // not a stage failure.
        Err(Fail::Refused(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Append the park state transition this tick calls for. Returns true
/// when the ledger changed and the caller must reload its reduced
/// state before reconciling roles.
pub(crate) fn pass(
    stage: &Stage,
    studio: &str,
    dir: &Path,
    state: &StudioState,
    now_ms: u64,
) -> Result<bool, Fail> {
    if let Some(cause) = unpark_cause(state) {
        return append(
            dir,
            EventKind::StudioUnparked {
                cause: cause.into(),
                reason: None,
            },
        );
    }
    let Some(cfg) = &state.studio else {
        return Ok(false);
    };
    if state.finished.is_some() || state.parked.is_some() || cfg.park_after_s == 0 {
        return Ok(false);
    }
    if !automatic_blockers(stage, studio, state, now_ms).is_empty() {
        return Ok(false);
    }
    let quiet_since = backlot_model::park::last_role_or_person_activity_ms(state)
        .max(latest_hook_work_ms(stage, studio, state));
    append(
        dir,
        EventKind::StudioParked {
            quiet_since_ms: Some(quiet_since),
            reason: None,
        },
    )
}

/// Whether a parked wake seat may close yet. It must have written after
/// the delivery (the model then drops it from the wanted set) and then
/// read waiting continuously for five minutes.
pub(crate) fn wake_close_ready(
    stage: &Stage,
    studio: &str,
    role: &str,
    state: &StudioState,
    now_ms: u64,
) -> bool {
    if state.parked.is_none() || !matches!(role, "producer" | "director") {
        return false;
    }
    if backlot_model::wanted::park_message_holds(state, role) {
        return false;
    }
    let Some(idle_since) = stage
        .idle_since
        .borrow()
        .get(&(studio.to_string(), role.to_string()))
        .copied()
    else {
        return false;
    };
    now_ms.saturating_sub(idle_since) >= backlot_model::park::PARK_WAKE_IDLE_MS
}

/// Whether the close reconciliation emitted for a wake seat must wait.
/// The seats closed by the park transition itself have `session_seq`
/// before the park event; a wake is the later resume, and only it is
/// held to the five-minute idle rule.
pub(crate) fn defer_close(
    stage: &Stage,
    studio: &str,
    state: &StudioState,
    action: &super::Action,
    now_ms: u64,
) -> bool {
    let super::Action::Stop { role, reason, .. } = action else {
        return false;
    };
    if reason != backlot_model::event::PARKED {
        return false;
    }
    let Some(parked) = &state.parked else {
        return false;
    };
    let Some(r) = state.roles.get(role) else {
        return false;
    };
    r.session_seq > parked.seq && !wake_close_ready(stage, studio, role, state, now_ms)
}
