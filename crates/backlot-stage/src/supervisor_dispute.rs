//! Supervisor Phase 2 (审片) dispute bridging: proposes `CardAction::Dispute`
//! cards from `task.disputed` and upholds supervision rework when cancelled.

use std::fs;
use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::{EventKind, NewEvent};
use backlot_model::hollywood::{
    CardAction, CardBase, CardState, HollywoodKind, HollywoodState, NewHollywoodEvent,
};
use backlot_model::state::TaskStatus;
use backlot_model::supervise::DisputeDecision;

use crate::cli::Fail;
use crate::daemon::Stage;
use crate::store::{self, HPending, Pending};

/// Propose `CardAction::Dispute` cards for `studio_name` when an open
/// `task.disputed` event does not yet have a recorded dispute card.
pub(crate) fn propose_disputes_for_studio(base: &Path, studio_name: &str) -> Result<bool, Fail> {
    let sdir = store::studio_dir(base, studio_name);
    let hdir = store::hollywood_dir(base);
    let Ok(state) = store::load_state(&sdir) else {
        return Ok(false);
    };
    let hstate = store::load_hstate(&hdir).unwrap_or_else(|_| HollywoodState::default());
    propose_disputes_for_state(base, studio_name, &state, &hstate)
}

fn propose_disputes_for_state(
    base: &Path,
    studio_name: &str,
    state: &backlot_model::state::StudioState,
    hstate: &HollywoodState,
) -> Result<bool, Fail> {
    let hdir = store::hollywood_dir(base);

    let mut proposed = false;
    for t in state.tasks.values() {
        if t.status != TaskStatus::PendingSupervision {
            continue;
        }
        let Some(outcome) = t.latest_supervision.as_ref() else {
            continue;
        };
        let source_seq = outcome.dispute_seq.unwrap_or(0);
        if !outcome.disputed
            || outcome.dispute_decision.is_some()
            || hstate.has_dispute_card(studio_name, source_seq)
        {
            continue;
        }
        let range = t
            .deliveries
            .iter()
            .find(|d| d.n == outcome.delivery)
            .map(|d| d.commits.clone())
            .unwrap_or_default();
        let reason = outcome.dispute_reason.clone().unwrap_or_default();
        let why = if reason.trim().is_empty() {
            format!(
                "dispute supervision changes-requested on {} d{}",
                t.id, outcome.delivery
            )
        } else {
            format!("dispute {} d{}: {reason}", t.id, outcome.delivery)
        };
        let action = CardAction::Dispute {
            studio: studio_name.to_string(),
            task: t.id.clone(),
            delivery: outcome.delivery,
            audit_task: outcome.audit_task.clone(),
            range,
            reason,
            findings: outcome.findings.clone(),
            source_seq,
        };
        let base_fact = CardBase::DisputePending {
            studio: studio_name.to_string(),
            task: t.id.clone(),
            delivery: outcome.delivery,
            audit_task: outcome.audit_task.clone(),
        };
        fs::create_dir_all(&hdir).map_err(|e| Fail::refused(format!("{}: {e}", hdir.display())))?;
        let ev = NewHollywoodEvent::new(
            EventBy::role("stage"),
            HollywoodKind::CardProposed {
                action,
                why,
                base: base_fact,
            },
        );
        let res = store::append_hollywood_many(&hdir, |hs, _| {
            if hs.has_dispute_card(studio_name, source_seq) {
                return Ok::<_, std::convert::Infallible>(Vec::new());
            }
            Ok(vec![HPending {
                event: ev.clone(),
                files: Vec::new(),
            }])
        })
        .map_err(crate::hwood::store_fail)?;
        if !res.is_empty() {
            proposed = true;
        }
    }
    Ok(proposed)
}

impl Stage {
    /// Bridge disputed supervision audits into `CardAction::Dispute` person cards.
    pub(crate) fn propose_disputes(&self, hdir: &Path) -> Result<(), Fail> {
        let names = store::studios(&self.base).map_err(|e| Fail::refused(e.to_string()))?;
        let mut any = false;
        for name in names {
            if let Some(state) = self.cached.get(&name) {
                let hstate = self.hstate.borrow().clone();
                if propose_disputes_for_state(&self.base, &name, state, &hstate)? {
                    any = true;
                }
            } else if propose_disputes_for_studio(&self.base, &name)? {
                any = true;
            }
        }
        if any {
            self.hrefresh(hdir);
        }
        Ok(())
    }

    /// Uphold supervision `changes-requested` for every cancelled `CardAction::Dispute`
    /// card whose target task is still waiting on that dispute decision.
    pub(crate) fn reconcile_cancelled_disputes(&self) {
        let cancelled: Vec<(String, String, u32, String, String)> = self
            .hstate
            .borrow()
            .cards
            .values()
            .filter(|c| c.state == CardState::Cancelled)
            .filter_map(|c| match &c.action {
                CardAction::Dispute {
                    studio,
                    task,
                    delivery,
                    audit_task,
                    ..
                } => Some((
                    studio.clone(),
                    task.clone(),
                    *delivery,
                    audit_task.clone(),
                    c.detail.clone(),
                )),
                _ => None,
            })
            .collect();

        for (studio, task, delivery, audit_task, detail) in cancelled {
            if !crate::cli::valid_studio_name(&studio) {
                continue;
            }
            let sdir = store::studio_dir(&self.base, &studio);
            if !sdir.join("events.jsonl").is_file() {
                continue;
            }
            let _ = store::append(&sdir, |state, _| {
                let Some(t) = state.tasks.get(&task) else {
                    return Err("task absent".to_string());
                };
                if t.status != TaskStatus::PendingSupervision
                    || !t.latest_supervision.as_ref().is_some_and(|o| {
                        o.audit_task == audit_task
                            && o.delivery == delivery
                            && o.disputed
                            && o.dispute_decision.is_none()
                    })
                {
                    return Err("already decided".to_string());
                }
                let reason = (!detail.trim().is_empty()).then_some(detail.clone());
                Ok(Pending {
                    event: NewEvent::new(
                        EventBy::role("user"),
                        EventKind::DisputeDecided {
                            task: task.clone(),
                            audit_task: audit_task.clone(),
                            delivery,
                            decision: DisputeDecision::Uphold,
                            reason,
                        },
                    ),
                    files: Vec::new(),
                })
            });
        }
    }
}
