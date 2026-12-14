//! Carrying applied cards out (Part B, D17-D19): the stage checks
//! the card's base against the studio again — a moved base records
//! `card.stale` and nothing else — then records the action in the
//! studio's ledger exactly as the user's own command would, `by:
//! user` through the same validation. Success is `card.done`, a
//! refusal `card.failed` with the reason.
//!
//! Never twice: every action is idempotent. Before the base check
//! each action asks whether the studio already carries this card's
//! effect — a `task.state`/`role.*` marker, the priority it wanted,
//! or the `studio-new` brief message — and a restart that finds it
//! records `card.done` without re-appending. `studio-new`'s own
//! machinery is `hcard_new.rs`.

use std::path::Path;

use backlot_model::event::{EventKind, TaskStateChange};
use backlot_model::hollywood::{self, Card, CardAction, CardState, HollywoodKind};
use backlot_model::state::StudioState;

use crate::cli::Fail;
use crate::daemon::Stage;
use crate::hcard_new::studio_new_done;
use crate::store::{self, PendingFile};

/// The `task.state` reason a card's change carries — also the
/// restart's "already done" marker.
fn marker(card: u64, why: &str) -> String {
    format!("card c{card}: {why}")
}

/// What one applied card does next.
pub(crate) enum Step {
    /// The effect is already in the studio — record `card.done`.
    Done,
    /// The base moved — record `card.stale`.
    Stale(String),
    /// Record this kind in the studio `by: user`, then `card.done`.
    /// Boxed: `EventKind` dwarfs the other variants.
    Act(Box<EventKind>),
    /// Non-blocking outward command is running — leave `card.applied` until it completes.
    InFlight,
    /// `card.failed` with the reason.
    Fail(String),
}

/// The task-state change an action maps to.
fn state_change(action: &CardAction) -> Option<TaskStateChange> {
    match action {
        CardAction::Pause { .. } => Some(TaskStateChange::Paused),
        CardAction::Resume { .. } => Some(TaskStateChange::Resumed),
        CardAction::Abandon { .. } => Some(TaskStateChange::Abandoned),
        _ => None,
    }
}

/// Did this card's effect already land — the restart check.
fn already_done(card: &Card, s: &StudioState) -> bool {
    match &card.action {
        CardAction::Pause { task, .. }
        | CardAction::Resume { task, .. }
        | CardAction::Abandon { task, .. } => {
            let Some(change) = state_change(&card.action) else {
                return false;
            };
            s.tasks.get(task).is_some_and(|t| {
                t.state_changes.iter().any(|c| {
                    // The colon is part of the tag: `card c1:` must
                    // not match card c12's marker (R1-2).
                    c.state == change && c.reason.starts_with(&format!("card c{}:", card.seq))
                })
            })
        }
        CardAction::Priority { task, level, .. } => {
            s.tasks.get(task).is_some_and(|t| t.priority == *level)
        }
        CardAction::Close { person, .. } => s.roles.get(person).is_some_and(|r| !r.held),
        CardAction::Reopen { person, .. } => s.roles.get(person).is_some_and(|r| r.held),
        CardAction::Recast { .. } => {
            let marker = format!("c{}", card.seq);
            s.recasts
                .iter()
                .any(|r| r.card.as_deref() == Some(marker.as_str()))
        }
        // A restart's marker is the card's `card c<n>:` reason on the
        // recorded `role.restart`.
        CardAction::Restart { person, .. } => {
            let marker = format!("card c{}:", card.seq);
            s.restarts.iter().filter(|r| r.role == *person).any(|r| {
                r.reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with(&marker))
            })
        }
        // A cast change's marker is its `studio.cast` card id.
        CardAction::Cast { .. } => {
            let marker = format!("c{}", card.seq);
            s.cast_card.as_deref() == Some(marker.as_str())
        }
        // A reopen's marker is the card id on the newest `studio.reopened`.
        CardAction::ReopenStudio { .. } => {
            let marker = format!("c{}", card.seq);
            s.reopened.as_ref().and_then(|r| r.card.as_deref()) == Some(marker.as_str())
        }
        CardAction::FinishStudio { .. } => false,
        CardAction::StudioNew { .. } => studio_new_done(s, card.seq),
        CardAction::Setup { .. } => false,
        CardAction::Outward { .. } => s.has_outward_completion(card.seq),
        CardAction::RemoteAccess { .. } => s.has_outward_completion(card.seq),
        CardAction::RepoNote { .. } | CardAction::HouseRule { .. } => false,
        CardAction::Dispute {
            task, audit_task, ..
        } => s
            .tasks
            .get(task)
            .and_then(|t| t.latest_supervision.as_ref())
            .is_some_and(|o| o.audit_task == *audit_task && o.dispute_decision.is_some()),
    }
}

impl Stage {
    /// Every applied card, oldest first. Cards execute whether or
    /// not `[hollywood]` is configured — the config gates the agent,
    /// never the gate.
    #[cfg(test)]
    pub(crate) fn hcards(&self, hdir: &Path) -> Result<(), Fail> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.hcards_at(hdir, now_ms)
    }

    /// Tick-driven card pass with explicit clock for deterministic timeout testing.
    #[cfg(test)]
    pub(crate) fn hcards_at(&self, hdir: &Path, now_ms: u64) -> Result<(), Fail> {
        self.poll_outward_running(hdir, now_ms)?;
        self.hrefresh(hdir);
        let applied: Vec<Card> = self
            .hstate
            .borrow()
            .cards
            .values()
            .filter(|c| c.state == CardState::Applied)
            .cloned()
            .collect();
        for card in applied {
            self.hcard(hdir, &card, now_ms)?;
        }
        self.reconcile_cancelled_outward();
        self.reconcile_cancelled_disputes();
        Ok(())
    }

    /// Async card pass for [`Stage::hollywood`] / async tests: drives
    /// machine-studio outward preflight over `spawn_blocking` cleanly.
    pub(crate) async fn hcards_async(&self, hdir: &Path) -> Result<(), Fail> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.hcards_at_async(hdir, now_ms).await
    }

    pub(crate) async fn hcards_at_async(&self, hdir: &Path, now_ms: u64) -> Result<(), Fail> {
        self.poll_outward_running(hdir, now_ms)?;
        self.hrefresh(hdir);
        let applied: Vec<Card> = self
            .hstate
            .borrow()
            .cards
            .values()
            .filter(|c| c.state == CardState::Applied)
            .cloned()
            .collect();
        for card in applied {
            let sync_studio = matches!(&card.action, CardAction::RemoteAccess { .. })
                .then(|| card.action.studio().to_string());
            self.hcard_async(hdir, &card, now_ms).await?;
            if let Some(studio) = sync_studio
                && crate::cli::valid_studio_name(&studio)
            {
                let sdir = store::studio_dir(&self.base, &studio);
                self.sync_guard_snapshot_at(&studio, &sdir, false, now_ms)
                    .await;
            }
        }
        self.reconcile_cancelled_outward();
        self.reconcile_cancelled_disputes();
        Ok(())
    }

    /// One applied card: already-done, stale-check, then the action
    /// — and its outcome in Hollywood's ledger.
    #[cfg(test)]
    fn hcard(&self, hdir: &Path, card: &Card, now_ms: u64) -> Result<(), Fail> {
        let Some((sdir, sstate)) = self.prepare_card(hdir, card)? else {
            return Ok(());
        };
        let step = match &card.action {
            CardAction::Outward { .. } => match &sstate {
                None => Step::Fail(format!("no studio '{}'", card.action.studio())),
                Some(s) => self.start_outward_card(&sdir, card, s, now_ms),
            },
            _ => self.non_outward_step(hdir, &sdir, card, sstate)?,
        };
        self.finish_card_step(hdir, Some(&sdir), card, step)
    }

    async fn hcard_async(&self, hdir: &Path, card: &Card, now_ms: u64) -> Result<(), Fail> {
        let Some((sdir, sstate)) = self.prepare_card(hdir, card)? else {
            return Ok(());
        };
        let step = match &card.action {
            CardAction::Outward { .. } => match &sstate {
                None => Step::Fail(format!("no studio '{}'", card.action.studio())),
                Some(s) => self.start_outward_card_async(&sdir, card, s, now_ms).await,
            },
            _ => self.non_outward_step(hdir, &sdir, card, sstate)?,
        };
        self.finish_card_step(hdir, Some(&sdir), card, step)
    }

    fn prepare_card(
        &self,
        hdir: &Path,
        card: &Card,
    ) -> Result<
        Option<(
            std::path::PathBuf,
            Option<backlot_model::state::StudioState>,
        )>,
        Fail,
    > {
        if matches!(&card.action, CardAction::RepoNote { .. }) {
            let step = self.repo_note_step(card);
            self.finish_card_step(hdir, None, card, step)?;
            return Ok(None);
        }
        if matches!(&card.action, CardAction::HouseRule { .. }) {
            let step = self.house_rule_step(card);
            self.finish_card_step(hdir, None, card, step)?;
            return Ok(None);
        }
        if matches!(&card.action, CardAction::Setup { .. }) {
            self.setup_step(hdir, card)?;
            return Ok(None);
        }
        // A card's identifiers came in over the ledger — refuse a
        // hostile studio name before it builds a path (D17a).
        if !crate::cli::valid_studio_name(card.action.studio()) {
            self.happend(
                hdir,
                HollywoodKind::CardFailed {
                    card: card.seq,
                    reason: format!("bad studio name '{}'", card.action.studio()),
                },
            )?;
            return Ok(None);
        }
        let sdir = store::studio_dir(&self.base, card.action.studio());
        let sstate = hwood_state(&sdir)?;
        Ok(Some((sdir, sstate)))
    }

    fn non_outward_step(
        &self,
        hdir: &Path,
        sdir: &Path,
        card: &Card,
        sstate: Option<backlot_model::state::StudioState>,
    ) -> Result<Step, Fail> {
        Ok(match &card.action {
            CardAction::StudioNew { .. } => self.studio_new_step(hdir, sdir, card, sstate),
            CardAction::FinishStudio { .. } => self.finish_studio_step(hdir, card, sstate),
            CardAction::RepoNote { .. }
            | CardAction::HouseRule { .. }
            | CardAction::Setup { .. } => unreachable!(),
            CardAction::Cast { .. } => self.cast_step(hdir, sdir, card, sstate),
            CardAction::RemoteAccess { .. } => self.remote_access_step(sdir, card, sstate),
            CardAction::Dispute { .. } => self.dispute_step(sdir, card, sstate),
            _ => match &sstate {
                None => Step::Fail(format!("no studio '{}'", card.action.studio())),
                Some(s) if already_done(card, s) => Step::Done,
                Some(s) => match hollywood::stale(&card.action, &card.base, Some(s)) {
                    Some(r) => Step::Stale(r),
                    None => match action_kind(card) {
                        Ok(kind) => Step::Act(Box::new(kind)),
                        Err(e) => Step::Fail(e),
                    },
                },
            },
        })
    }

    fn repo_note_step(&self, card: &Card) -> Step {
        let CardAction::RepoNote {
            repo,
            entry_id,
            text,
            ..
        } = &card.action
        else {
            return Step::Fail("not a repo-note card".into());
        };
        let path = crate::repo_note::notes_path(&self.base, repo);
        if let Ok(existing) = std::fs::read_to_string(&path)
            && backlot_model::repo_notes::has_card_marker(&existing, entry_id, card.seq)
        {
            return Step::Done;
        }
        let current = crate::repo_note::entry_digest(&self.base, repo, entry_id);
        if let Some(reason) =
            hollywood::stale_repo_note(&card.action, &card.base, current.as_deref())
        {
            return Step::Stale(reason);
        }
        match crate::repo_note::apply_card(&self.base, repo, entry_id, card.seq, text) {
            Ok(_) => Step::Done,
            Err(e) => Step::Fail(e.message().to_string()),
        }
    }

    fn house_rule_step(&self, card: &Card) -> Step {
        let CardAction::HouseRule { id, .. } = &card.action else {
            return Step::Fail("not a house-rule card".into());
        };
        if crate::house_rule::has_card_applied(&self.base, card.seq) {
            return Step::Done;
        }
        let current = crate::house_rule::rule_revision(&self.base, id);
        if let Some(reason) = hollywood::stale_house_rule(&card.action, &card.base, current) {
            return Step::Stale(reason);
        }
        match crate::house_rule::apply_card(&self.base, card.seq, &card.action, store::now_ms()) {
            Ok(_) => Step::Done,
            Err(e) => Step::Fail(e.message().to_string()),
        }
    }

    fn finish_studio_step(
        &self,
        hdir: &Path,
        card: &Card,
        sstate: Option<backlot_model::state::StudioState>,
    ) -> Step {
        let Some(s) = sstate.as_ref() else {
            return Step::Fail(format!("no studio '{}'", card.action.studio()));
        };
        if let Some(fin) = &s.finished
            && fin.reason == card.why
            && crate::hcard_new::applied_ts(hdir, card).is_some_and(|app| fin.ts_ms >= app)
        {
            return Step::Done;
        }
        if let Some(reason) = hollywood::stale(&card.action, &card.base, Some(s)) {
            return Step::Stale(reason);
        }
        match crate::commands::finish_studio(
            &self.base,
            card.action.studio(),
            backlot_model::EventBy::role("user"),
            card.why.clone(),
            false,
        ) {
            Ok(_) => Step::Done,
            Err(e) => Step::Fail(e.message().to_string()),
        }
    }

    fn finish_card_step(
        &self,
        hdir: &Path,
        sdir: Option<&Path>,
        card: &Card,
        step: Step,
    ) -> Result<(), Fail> {
        match step {
            Step::InFlight => {}
            Step::Done => {
                self.happend(
                    hdir,
                    HollywoodKind::CardDone {
                        card: card.seq,
                        note: String::new(),
                    },
                )?;
                crate::stagelog::stage_log!("card c{} done", card.seq);
            }
            Step::Stale(reason) => {
                self.happend(
                    hdir,
                    HollywoodKind::CardStale {
                        card: card.seq,
                        reason,
                    },
                )?;
                crate::stagelog::stage_log!("card c{} stale", card.seq);
            }
            Step::Fail(reason) => {
                self.happend(
                    hdir,
                    HollywoodKind::CardFailed {
                        card: card.seq,
                        reason,
                    },
                )?;
                crate::stagelog::stage_log!("card c{} failed", card.seq);
            }
            Step::Act(kind) => {
                let Some(sdir) = sdir else {
                    unreachable!("Step::Act requires studio dir");
                };
                match append_studio(sdir, *kind) {
                    Ok(note) => {
                        self.happend(
                            hdir,
                            HollywoodKind::CardDone {
                                card: card.seq,
                                note: note.unwrap_or("").into(),
                            },
                        )?;
                        crate::stagelog::stage_log!("card c{} done", card.seq);
                    }
                    Err(e) => {
                        self.happend(
                            hdir,
                            HollywoodKind::CardFailed {
                                card: card.seq,
                                reason: e.clone(),
                            },
                        )?;
                        crate::stagelog::stage_log!("card c{} failed: {e}", card.seq);
                    }
                }
            }
        }
        Ok(())
    }

    /// Apply a `Setup` card: re-check config staleness against
    /// `HollywoodIdentity`, write `[hollywood]` via `hsetup` (keeping
    /// `start` and other keys), record `card.done`, then ask for one
    /// fresh restart (`role.restart`) under the new identity.
    fn setup_step(&self, hdir: &Path, card: &Card) -> Result<(), Fail> {
        let Some(target) = card.action.setup_actor() else {
            self.happend(
                hdir,
                HollywoodKind::CardFailed {
                    card: card.seq,
                    reason: "missing setup target".into(),
                },
            )?;
            return Ok(());
        };
        let env = crate::cli::Env {
            vars: self.env_vars.clone(),
        };
        let current = match crate::config::hollywood(&self.env_vars) {
            Ok(c) => c.map(|cfg| crate::hstage::identity(&cfg)),
            Err(e) => {
                self.happend(
                    hdir,
                    HollywoodKind::CardFailed {
                        card: card.seq,
                        reason: e,
                    },
                )?;
                return Ok(());
            }
        };
        if let Some(reason) = hollywood::stale_hollywood(&card.base, current.as_ref()) {
            self.happend(
                hdir,
                HollywoodKind::CardStale {
                    card: card.seq,
                    reason,
                },
            )?;
            crate::stagelog::stage_log!("card c{} stale", card.seq);
            return Ok(());
        }
        if let Ok(Some(cur)) = crate::handoff::load_handoff(hdir)
            && cur.phase.is_active()
        {
            if cur.card_seq == Some(card.seq) {
                return Ok(());
            }
            let reason = "another handoff is already in progress".to_string();
            self.happend(
                hdir,
                HollywoodKind::CardFailed {
                    card: card.seq,
                    reason,
                },
            )?;
            return Ok(());
        }
        let role = self.hstate.borrow().role.clone();
        if role.live && !role.closed {
            if let Err(e) = crate::hsetup::validate_hollywood_target(
                &env,
                &target.runner,
                &target.model,
                target.effort.as_deref(),
            ) {
                let reason = e.message().to_string();
                self.happend(
                    hdir,
                    HollywoodKind::CardFailed {
                        card: card.seq,
                        reason: reason.clone(),
                    },
                )?;
                return Ok(());
            }
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if let Err(reason) = crate::handoff::stage_handoff_request(
                hdir,
                &target.runner,
                &target.model,
                target.effort.as_deref(),
                crate::handoff::DEFAULT_TIMEOUT_MS,
                true,
                &format!("card c{}", card.seq),
                Some(card.seq),
                now_ms,
            ) {
                self.happend(
                    hdir,
                    HollywoodKind::CardFailed {
                        card: card.seq,
                        reason,
                    },
                )?;
            }
            return Ok(());
        }
        let cfg = crate::config::HollywoodCfg {
            runner: target.runner.clone(),
            model: target.model.clone(),
            effort: target.effort.clone(),
            key: None,
            default_cast: None,
            compact_tokens: None,
        };
        if let Err(e) = crate::hsetup::write_config(&env, &cfg) {
            let reason = e.message().to_string();
            self.happend(
                hdir,
                HollywoodKind::CardFailed {
                    card: card.seq,
                    reason: reason.clone(),
                },
            )?;
            crate::stagelog::stage_log!("card c{} failed: {reason}", card.seq);
            return Ok(());
        }
        let identity = backlot_model::hollywood::format_spaced_identity(
            &target.runner,
            &target.model,
            target.effort.as_deref(),
        );
        self.happend(
            hdir,
            HollywoodKind::CardDone {
                card: card.seq,
                note: format!("Hollywood re-cast to {identity}"),
            },
        )?;
        crate::stagelog::stage_log!("card c{} done", card.seq);
        if self.hstate.borrow().role.restart.is_none() {
            crate::hstage::hrecord_as(
                hdir,
                backlot_model::EventBy::role("user"),
                HollywoodKind::RoleRestart {
                    fresh: true,
                    reason: Some(marker(card.seq, &card.why)),
                },
            )?;
            self.hrefresh(hdir);
        }
        Ok(())
    }
}

/// The studio's reduced state, `None` without a ledger.
fn hwood_state(sdir: &Path) -> Result<Option<StudioState>, Fail> {
    if !sdir.join("events.jsonl").is_file() {
        return Ok(None);
    }
    store::load_state(sdir)
        .map(Some)
        .map_err(crate::hwood::store_fail)
}

/// The `EventKind` a card action records — `by: user` rides the
/// event envelope, not the kind.
fn action_kind(card: &Card) -> Result<EventKind, String> {
    match &card.action {
        CardAction::Close { person, .. } => Ok(EventKind::RoleRelease {
            role: person.clone(),
        }),
        CardAction::Reopen { person, .. } => Ok(EventKind::RoleReopen {
            role: person.clone(),
        }),
        CardAction::Priority { task, level, .. } => Ok(EventKind::TaskPriority {
            task: task.clone(),
            priority: *level,
        }),
        CardAction::Pause { task, .. }
        | CardAction::Resume { task, .. }
        | CardAction::Abandon { task, .. } => Ok(EventKind::TaskState {
            task: task.clone(),
            state: state_change(&card.action).expect("a task-state action"),
            reason: marker(card.seq, &card.why),
        }),
        CardAction::Recast { person, actor, .. } => Ok(EventKind::RoleRecast {
            role: person.clone(),
            actor: actor.clone(),
            reason: Some(card.why.clone()),
            card: Some(format!("c{}", card.seq)),
        }),
        CardAction::Restart { person, fresh, .. } => Ok(EventKind::RoleRestart {
            role: person.clone(),
            fresh: *fresh,
            reason: Some(marker(card.seq, &card.why)),
        }),
        CardAction::ReopenStudio { .. } => Ok(EventKind::StudioReopened {
            reason: card.why.clone(),
            card: Some(format!("c{}", card.seq)),
        }),
        CardAction::FinishStudio { .. } => Err("finish-studio is handled apart".into()),
        // The cast change reads its file in `cast_step`, not here.
        CardAction::Cast { .. } => Err("cast is handled apart".into()),
        CardAction::StudioNew { .. } => Err("studio-new is handled apart".into()),
        CardAction::Setup { .. } => Err("setup is handled apart".into()),
        CardAction::Outward { .. } => Err("outward is handled apart".into()),
        CardAction::RemoteAccess { .. } => Err("remote-access is handled apart".into()),
        CardAction::RepoNote { .. } => Err("repo-note is handled apart".into()),
        CardAction::HouseRule { .. } => Err("house-rule is handled apart".into()),
        CardAction::Dispute { .. } => Err("dispute is handled apart".into()),
    }
}

impl Stage {
    /// Apply a `Dispute` card (`Overrule`): record `dispute.decided` and,
    /// atomically in the same append, spawn any follow-ups the director
    /// recorded on the accepted review being restored.
    fn dispute_step(
        &self,
        sdir: &Path,
        card: &Card,
        sstate: Option<StudioState>,
    ) -> Step {
        let Some(s) = sstate else {
            return Step::Fail(format!("no studio '{}'", card.action.studio()));
        };
        if already_done(card, &s) {
            return Step::Done;
        }
        if let Some(reason) = hollywood::stale(&card.action, &card.base, Some(&s)) {
            return Step::Stale(reason);
        }
        match append_dispute_overrule(sdir, card) {
            Ok(()) => Step::Done,
            Err(e) => Step::Fail(e),
        }
    }
}

fn append_dispute_overrule(dir: &Path, card: &Card) -> Result<(), String> {
    let CardAction::Dispute {
        task,
        audit_task,
        delivery,
        ..
    } = &card.action
    else {
        return Err("not a dispute card".into());
    };
    let task = task.clone();
    let audit_task = audit_task.clone();
    let delivery = *delivery;
    let reason = Some(format!("c{} overruled by user", card.seq));
    let mut keep = None;
    store::append_many(dir, |state, seq| {
        let mut out = vec![store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("user"),
                EventKind::DisputeDecided {
                    task: task.clone(),
                    audit_task: audit_task.clone(),
                    delivery,
                    decision: backlot_model::supervise::DisputeDecision::Overrule,
                    reason: reason.clone(),
                },
            ),
            files: Vec::new(),
        }];
        if let Some(bt) = state.tasks.get(&task)
            && let Some(outcome) = bt.latest_supervision.as_ref()
            && outcome.audit_task == audit_task
            && outcome.delivery == delivery
        {
            let items = crate::follow_up_spawn::director_items(bt, outcome.review_seq);
            let create_seq = seq + out.len() as u64;
            crate::follow_up_spawn::spawn(&mut keep, &mut out, state, bt, items, create_seq)?;
        }
        Ok::<_, Fail>(out)
    })
    .map(|_| ())
    .map_err(|e| match e {
        store::StoreError::Io(e) => format!("append: {e}"),
        store::StoreError::Corrupt(c) => c.to_string(),
        store::StoreError::Refused(r) => r.to_string(),
        store::StoreError::Build(f) => f.message().to_string(),
    })
}

/// Append a `by: user` event to the studio — the same validation a
/// user's own command runs.
fn append_studio(dir: &Path, kind: EventKind) -> Result<Option<&'static str>, String> {
    append_studio_noted(dir, kind, Vec::new())
}

/// Append with carried files — `by: user` through the ledger's own
/// validation, the same boundary a user command crosses.
pub(crate) fn append_studio_files(
    dir: &Path,
    kind: EventKind,
    files: Vec<PendingFile>,
) -> Result<(), String> {
    append_studio_noted(dir, kind, files).map(|_| ())
}

fn append_studio_noted(
    dir: &Path,
    kind: EventKind,
    files: Vec<PendingFile>,
) -> Result<Option<&'static str>, String> {
    let note_cell = std::cell::Cell::new(None);
    let note = &note_cell;
    store::append(dir, move |state, _| {
        if let EventKind::RoleRecast { ref role, .. } = kind {
            note.set(backlot_model::recast::unstarted_note(state, role));
        }
        Ok::<_, std::convert::Infallible>(store::Pending {
            event: backlot_model::NewEvent::new(backlot_model::EventBy::role("user"), kind),
            files,
        })
    })
    .map(|_| note_cell.get())
    .map_err(|e| match e {
        store::StoreError::Io(e) => format!("append: {e}"),
        store::StoreError::Corrupt(c) => c.to_string(),
        store::StoreError::Refused(r) => r.to_string(),
        store::StoreError::Build(_) => "unexpected error".into(),
    })
}
