//! Folding events into the reduced state. `apply` folds one event;
//! `replay` folds a log. Facts are never rewritten: a correction is a
//! new event that changes the reduced view, and the log line stays as
//! it was.

use crate::correct::{self, SeqTarget};
use crate::event::*;
use crate::state::*;

/// The newest `RoleState.restarts` timestamps kept. The restart
/// budget gate only reads the ten-minute window, and three restarts
/// inside it already trip the gate, so a bounded tail keeps the vec
/// from growing over a very long-lived role without dropping any
/// timestamp the gate can act on.
const RESTART_HISTORY_MAX: usize = 32;

fn bump_stage_touch(state: &mut StudioState, role: &str, seq: u64) {
    let entry = state
        .role_stage_touch_seq
        .entry(role.to_string())
        .or_insert(0);
    *entry = (*entry).max(seq);
}

fn bump_role_wake(state: &mut StudioState, role: &str, seq: u64) {
    let entry = state
        .role_last_wake_seq
        .entry(role.to_string())
        .or_insert(0);
    *entry = (*entry).max(seq);
}

fn record_executed_restart(entry: &mut RoleState, ts: u64) {
    entry.restarts.push(ts);
    if entry.restarts.len() > RESTART_HISTORY_MAX {
        let excess = entry.restarts.len() - RESTART_HISTORY_MAX;
        entry.restarts.drain(..excess);
    }
}

fn close_prompt_advice(
    state: &mut StudioState,
    seq: u64,
    ts_ms: u64,
    role: &str,
    attention: Option<u64>,
) {
    let mut targets: Vec<(u64, String)> = state
        .messages
        .iter()
        .filter(|m| {
            m.prompt
                .as_ref()
                .is_some_and(|p| p.role == role && attention.is_none_or(|seq| p.attention == seq))
                && !state.ask_answers.iter().any(|a| a.target == m.seq)
        })
        .map(|m| (m.seq, m.from.clone()))
        .collect();
    targets.sort_unstable();
    for (target, owner) in targets {
        state.ask_answers.push(AskAnswerRecord {
            seq,
            role: owner,
            target,
            ts_ms,
        });
    }
}

fn close_park(state: &mut StudioState, seq: u64, by: &str, ts_ms: u64, cause: &str) {
    if state.parked.take().is_some()
        && let Some(ep) = state.parks.last_mut()
        && ep.unparked_seq.is_none()
    {
        ep.unparked_seq = Some(seq);
        ep.unparked_by = Some(by.into());
        ep.unparked_ms = Some(ts_ms);
        ep.unparked_cause = Some(cause.into());
    }
}

/// Fold one event into the state. Total: a line that would have been
/// refused at append time is skipped rather than panicking on replay.
pub fn apply(state: &mut StudioState, event: &Event) {
    state.last_seq = event.seq;
    state.last_event_ts_ms = event.ts_ms;
    if let EventKind::Unknown { raw_kind } = &event.kind {
        state.unknown_kinds.insert(raw_kind.clone());
        return;
    }
    let seq = event.seq;
    let ts = event.ts_ms;
    if !event.by.role.is_empty() {
        let last = RoleLastEvent {
            seq,
            ts_ms: ts,
            kind: event.kind.name().into(),
        };
        let counts_as_act = match &event.kind {
            EventKind::RoleProgress { text, .. } => crate::progress::is_job_progress(text),
            _ => true,
        };
        if counts_as_act {
            state
                .last_act_by_role
                .insert(event.by.role.clone(), last.clone());
        }
        state.last_by_role.insert(event.by.role.clone(), last);
    }
    state.event_seqs.insert(seq);
    let cap = state.rework_cap();
    match &event.kind {
        EventKind::StudioCreated {
            title,
            repo,
            members,
            no_git,
            mode,
            studio_kind,
            roles,
            candidates,
            rework_cap,
            stall_limit_s,
            nudge_after_s,
            escalate_after_s,
            check_env,
            checks,
            task_budget_s,
            limits,
            compaction,
            park_after_s,
            max_actors,
            push,
            design_gate,
            check_timeout_s,
            verify_auto_allow,
            readonly_roots,
            machine,
        } => {
            state.kind = *studio_kind;
            state.studio = Some(StudioConfig {
                title: title.clone(),
                repo: repo.clone(),
                members: members.clone(),
                no_git: *no_git,
                mode: *mode,
                roles: roles.as_ref().clone(),
                candidates: candidates.clone(),
                rework_cap: *rework_cap,
                stall_limit_s: *stall_limit_s,
                nudge_after_s: *nudge_after_s,
                escalate_after_s: *escalate_after_s,
                check_env: check_env.clone(),
                checks: checks.clone(),
                task_budget_s: *task_budget_s,
                limits: limits.clone(),
                compaction: compaction.clone(),
                park_after_s: *park_after_s,
                max_actors: *max_actors,
                push: push.clone(),
                design_gate: *design_gate,
                check_timeout_s: *check_timeout_s,
                verify_auto_allow: *verify_auto_allow,
                readonly_roots: readonly_roots.clone(),
                protected_paths: Vec::new(),
                evidence_budget_per_req: None,
                machine: machine.clone(),
                worker_dir: None,
            });
            state.targets.insert(seq, SeqTarget::Studio);
        }
        // The machine base the stage found on the first `ensure` (B4
        // decision 1): recorded once so a replay never calls the machine
        // again. A newer event wins, so a moved base heals on record.
        EventKind::StudioWorker { path } => {
            if let Some(cfg) = state.studio.as_mut() {
                cfg.worker_dir = Some(path.clone());
            }
            state.targets.insert(seq, SeqTarget::Studio);
        }
        // A cast change after creation: every cast setting moves; the
        // binding (`repo`, `members`, `no_git`, `mode`) and the recorded
        // remote URLs are facts and stay. Earlier events keep what they
        // recorded; the stage reads the newest settings from here on.
        //
        // A fixed role whose identity moved is also recorded as a
        // `role.recast` in the same apply, appended just before this
        // event — that is what makes the stage swap a live terminal.
        // Both read the same identity, so the roles here and
        // `fixed_identity` agree.
        EventKind::StudioCast {
            roles,
            candidates,
            rework_cap,
            stall_limit_s,
            nudge_after_s,
            escalate_after_s,
            check_env,
            checks,
            task_budget_s,
            limits,
            compaction,
            park_after_s,
            max_actors,
            push,
            design_gate,
            check_timeout_s,
            verify_auto_allow,
            readonly_roots,
            card,
        } => {
            if let Some(cfg) = state.studio.as_mut() {
                cfg.roles = roles.as_ref().clone();
                cfg.candidates = candidates.clone();
                cfg.rework_cap = *rework_cap;
                cfg.stall_limit_s = *stall_limit_s;
                cfg.nudge_after_s = *nudge_after_s;
                cfg.escalate_after_s = *escalate_after_s;
                cfg.check_env = check_env.clone();
                cfg.checks = checks.clone();
                cfg.task_budget_s = *task_budget_s;
                cfg.limits = limits.clone();
                cfg.compaction = compaction.clone();
                cfg.park_after_s = *park_after_s;
                cfg.max_actors = *max_actors;
                // The knobs come from the event; the recorded remote
                // URLs are facts from the bound repository and stay.
                let remotes = cfg.push.remotes.clone();
                cfg.push = push.clone();
                cfg.push.remotes = remotes;
                cfg.design_gate = *design_gate;
                cfg.check_timeout_s = *check_timeout_s;
                cfg.verify_auto_allow = *verify_auto_allow;
                cfg.readonly_roots = readonly_roots.clone();
                // The cap and the declared checks change what the
                // tasks' reduced statuses and reviews answer — the
                // same recompute a `correction` of the cap runs.
                for task in state.tasks.values_mut() {
                    reduce_task(task, *rework_cap);
                }
            }
            state.cast_seq = Some(seq);
            state.cast_card = card.clone();
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioConverted {
            workspace,
            name,
            path,
            source,
            base_sha,
            reason,
            card,
        } => {
            if let Some(cfg) = state.studio.as_mut() {
                cfg.repo = workspace.clone();
                cfg.members = vec![path.clone()];
                for remote in &mut cfg.push.remotes {
                    if remote.repo.is_none() {
                        remote.repo = Some(path.clone());
                    }
                }
            }
            for role in state.roles.values_mut() {
                role.session_id = None;
                role.prompt_hash = None;
            }
            state.converted_from = Some(crate::state::ConvertedRecord {
                seq,
                workspace: workspace.clone(),
                name: name.clone(),
                path: path.clone(),
                source: source.clone(),
                base_sha: base_sha.clone(),
                reason: reason.clone(),
                card: card.clone(),
            });
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioMemberAdded {
            name,
            path,
            source,
            git_ref,
            base_sha,
            new_repo,
            push_remotes,
            reason,
            card,
        } => {
            if let Some(cfg) = state.studio.as_mut() {
                if !cfg.members.contains(path) {
                    cfg.members.push(path.clone());
                }
                cfg.push.remotes.extend(push_remotes.clone());
            }
            state.member_additions.push(MemberAddedRecord {
                seq,
                name: name.clone(),
                path: path.clone(),
                source: source.clone(),
                git_ref: git_ref.clone(),
                base_sha: base_sha.clone(),
                new_repo: *new_repo,
                reason: reason.clone(),
                card: card.clone(),
            });
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioKindSet { studio_kind, .. } => {
            state.kind = Some(*studio_kind);
        }
        EventKind::RoleStarted {
            role,
            terminal,
            actor,
            session_id,
            reason,
            prompt_hash,
            ..
        }
        | EventKind::RoleResumed {
            role,
            terminal,
            session_id,
            actor,
            reason,
            prompt_hash,
            ..
        } => {
            let was_lost = state
                .roles
                .get(role)
                .is_some_and(|r| r.lifecycle() == RoleLifecycle::Lost);
            let entry = state.roles.entry(role.clone()).or_default();
            entry.live = true;
            entry.closed = false;
            entry.close_reason = None;
            entry.since_ms = ts;
            entry.session_seq = seq;
            // The prompt a start or resume rendered is the role's latest
            // word on its own instructions: a later resume compares
            // against it. `None` — an older ledger, or a render that
            // failed — leaves whatever the role last recorded.
            if prompt_hash.is_some() {
                entry.prompt_hash = prompt_hash.clone();
            }
            // The start a restart asked for is done; the role's newest
            // move is the `restarted` word the summary shows. Any
            // other start leaves the word behind.
            let restarted = reason.as_deref() == Some(RESTARTED);
            entry.restarted_ms = restarted.then_some(ts);
            if restarted {
                entry.restart = None;
                // A restart from `Lost` skips `role.closed(restarted)`, so
                // record its execution timestamp here as well.
                if was_lost {
                    record_executed_restart(entry, ts);
                }
                // A fresh restart begins a new conversation: the id
                // the launch minted (or none, for a post-launch
                // runner) is the whole truth. A resumed one carries
                // the id it resumed, set below.
                if matches!(event.kind, EventKind::RoleStarted { .. }) {
                    entry.session_id = None;
                }
            }
            if terminal.is_some() {
                entry.terminal = terminal.clone();
            }
            if let Some(actor) = actor {
                // A new identity starts a new conversation: the old
                // session id belongs to the runner that left, so a
                // recast's start never resumes it later. A restarted
                // binary's loader-filled `runner_version` is not a new
                // identity.
                if entry
                    .actor
                    .as_ref()
                    .is_some_and(|old| !crate::recast::same_identity(old, actor))
                {
                    entry.session_id = None;
                    entry.restart = None;
                }
                entry.actor = Some(actor.clone());
            }
            if session_id.is_some() {
                entry.session_id = session_id.clone();
            }
            // A `recovered` resume owes the role a notice; any other
            // start or resume clears the owed seq.
            entry.recovered_seq = match &event.kind {
                EventKind::RoleResumed {
                    reason: Some(reason),
                    ..
                } if reason == RECOVERED => Some(seq),
                _ => None,
            };
            // An actor's start opens its task's budget clock (S9e):
            // the first start ever is the origin — a recast does
            // not rewind it.
            if let Some(t) = actor_task(role).and_then(|id| state.tasks.get_mut(id)) {
                let origin = t.actor_started_ms.get_or_insert(ts);
                *origin = (*origin).min(ts);
            }
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
            bump_stage_touch(state, role, seq);
            bump_role_wake(state, role, seq);
        }
        EventKind::RoleLost { role, .. } => {
            if let Some(entry) = state.roles.get_mut(role) {
                entry.live = false;
                entry.since_ms = ts;
                entry.losses.push(ts);
            }
            bump_stage_touch(state, role, seq);
        }
        EventKind::RoleClosed { role, reason } => {
            // A deliberate release keeps `actor` and `session_id`: the
            // person stays resumable while their studio is live.
            let entry = state.roles.entry(role.clone()).or_default();
            entry.live = false;
            entry.closed = true;
            entry.close_reason = reason.clone();
            entry.held = false;
            entry.since_ms = ts;
            // The stop a restart asked for carries the request on: the
            // start that follows it clears it. Any other close ends it.
            if reason.as_deref() == Some(RESTARTED) {
                // The restart budget gate's history: only the explicit
                // `restarted` close counts, and the reducer bounds the
                // vec so a long-lived role cannot grow it without limit.
                record_executed_restart(entry, ts);
            } else {
                entry.restart = None;
            }
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
            bump_stage_touch(state, role, seq);
        }
        EventKind::RoleSession { role, session_id } => {
            // A found session id lands on a role the log already
            // knows; it never creates the entry.
            if let Some(entry) = state.roles.get_mut(role) {
                entry.session_id = Some(session_id.clone());
            }
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
        }
        // The newest recast is the fixed role's identity from here on;
        // the role's recorded lifecycle — and every earlier delivery
        // and review — keeps the identity it was started with.
        EventKind::RoleRecast {
            role,
            actor,
            reason,
            card,
        } => {
            // An actor key keeps its key and terminal name; only the
            // identity moves, on the task's newest cast — what
            // `wanted_roles` launches and `deliver` attributes to. The
            // task's deliveries, budget clock and rework rounds stay,
            // and no new cast record mints a new key.
            if let Some(task) = actor_task(role)
                && let Some(t) = state.tasks.get_mut(task)
                && let Some(cast) = t.casts.last_mut()
            {
                cast.actor = actor.clone();
                t.cast = t.casts.last().cloned();
            }
            // A recast replaces the role's identity: any pending restart
            // request for the previous identity is superseded.
            if let Some(entry) = state.roles.get_mut(role) {
                entry.restart = None;
            }
            // A recast starts the role's next turn: the progress trail
            // describes the identity that left, so it goes with it.
            state.progress_recent.remove(role);
            state.recasts.push(RecastRecord {
                role: role.clone(),
                actor: actor.clone(),
                reason: reason.clone(),
                card: card.clone(),
                seq,
                ts_ms: ts,
            });
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
            bump_stage_touch(state, role, seq);
        }
        // `held` is the panel's hold on a person: it survives a
        // resume (the hold is what keeps a reopened role desired)
        // and clears on release or on the next close.
        EventKind::RoleReopen { role } => {
            if let Some(entry) = state.roles.get_mut(role) {
                entry.held = true;
            }
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
        }
        EventKind::RoleRelease { role } => {
            if let Some(entry) = state.roles.get_mut(role) {
                entry.held = false;
            }
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
        }
        // The request the stage carries out next tick: stop the
        // terminal, then start the role again.
        EventKind::RoleRestart {
            role,
            fresh,
            reason,
        } => {
            let entry = state.roles.entry(role.clone()).or_default();
            entry.restart = Some(RestartRequest {
                seq,
                fresh: *fresh,
                reason: reason.clone(),
            });
            // A fresh restart begins a new conversation: the trail of
            // done notes belongs to the turn that is ending.
            if *fresh {
                state.progress_recent.remove(role);
            }
            state.restarts.push(RestartRecord {
                role: role.clone(),
                reason: reason.clone(),
                seq,
                ts_ms: ts,
            });
            state.targets.insert(seq, SeqTarget::Role(role.clone()));
            bump_stage_touch(state, role, seq);
        }
        EventKind::ReqVersion {
            version,
            file,
            summary,
        } => {
            crate::design_reduce::apply_req_version(state);
            state.held = false;
            state.requirement_version = *version;
            state.requirements.push(ReqRecord {
                version: *version,
                file: file.clone(),
                summary: summary.clone(),
                seq,
                ts_ms: ts,
            });
            state
                .targets
                .insert(seq, SeqTarget::ReqVersion(state.requirements.len() - 1));
        }
        EventKind::PlanPublished {
            plan_kind,
            file,
            requirement_version,
        } => {
            state.plans.push(PlanRecord {
                plan_kind: *plan_kind,
                file: file.clone(),
                requirement_version: *requirement_version,
                seq,
                ts_ms: ts,
            });
            state
                .targets
                .insert(seq, SeqTarget::Plan(state.plans.len() - 1));
        }
        EventKind::TaskCreated {
            task,
            title,
            task_kind,
            requirement_version,
            acceptance,
            dependencies,
            follow_up_for,
        } => {
            state.tasks.insert(
                task.clone(),
                Task {
                    id: task.clone(),
                    title: title.clone(),
                    task_kind: task_kind.clone(),
                    requirement_version: *requirement_version,
                    acceptance: acceptance.clone(),
                    dependencies: dependencies.clone(),
                    status: TaskStatus::Created,
                    paused_from: None,
                    rework_rounds: 0,
                    priority: Priority::default(),
                    tier: None,
                    cast: None,
                    casts: Vec::new(),
                    deliveries: Vec::new(),
                    checked: Vec::new(),
                    reviews: Vec::new(),
                    finding_reports: Vec::new(),
                    state_changes: Vec::new(),
                    created_seq: seq,
                    created_ts_ms: ts,
                    created_by: event.by.role.clone(),
                    last_ts_ms: ts,
                    closed_ts_ms: None,
                    closed_seq: None,
                    actor_started_ms: None,
                    supervised: false,
                    audit_for: None,
                    follow_up_for: follow_up_for.clone(),
                    pending_supervision: None,
                    latest_supervision: None,
                    supervision_events: Vec::new(),
                    disputed_audits: std::collections::BTreeSet::new(),
                    audit_verdicts: Vec::new(),
                    protect_paths: Vec::new(),
                    evidence_policy: EvidencePolicy::None,
                    preflight_check: None,
                    required_artifacts: Vec::new(),
                },
            );
            state
                .targets
                .insert(seq, SeqTarget::TaskCreated(task.clone()));
            state.held = false;
        }
        EventKind::TaskTier { task, tier } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.tier = Some(*tier);
                t.last_ts_ms = ts;
            }
        }
        EventKind::TaskCast {
            task,
            candidate,
            actor,
            reason,
            tier_override,
            priority,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.casts.push(CastRecord {
                    candidate: candidate.clone(),
                    actor: actor.clone(),
                    reason: reason.clone(),
                    tier_override: *tier_override,
                    priority: *priority,
                    by: event.by.role.clone(),
                    seq,
                    ts_ms: ts,
                });
                t.cast = t.casts.last().cloned();
                // A cast without a priority leaves the task's alone.
                if let Some(p) = priority {
                    t.priority = *p;
                }
                t.last_ts_ms = ts;
                state.targets.insert(
                    seq,
                    SeqTarget::TaskCast {
                        task: task.clone(),
                        idx: t.casts.len() - 1,
                    },
                );
                reduce_task(t, cap);
            }
        }
        EventKind::TaskPriority { task, priority } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.priority = *priority;
                t.last_ts_ms = ts;
            }
        }
        EventKind::TaskDelivered {
            task,
            delivery,
            actor,
            commits,
            report,
            requirement_version,
            checks,
            usage,
        } => {
            if let Some(u) = usage {
                state.usage.add(u);
            }
            if let Some(t) = state.tasks.get_mut(task) {
                t.deliveries.push(DeliveryRecord {
                    n: *delivery,
                    actor: actor.clone(),
                    commits: commits.clone(),
                    report: report.clone(),
                    requirement_version: *requirement_version,
                    checks: checks.clone(),
                    usage: usage.clone(),
                    by: event.by.role.clone(),
                    candidate: t.cast.as_ref().map(|c| c.candidate.clone()),
                    evidence_artifacts: Vec::new(),
                    evidence_paths: Vec::new(),
                    seq,
                    ts_ms: ts,
                });
                t.last_ts_ms = ts;
                state.targets.insert(
                    seq,
                    SeqTarget::TaskDelivered {
                        task: task.clone(),
                        idx: t.deliveries.len() - 1,
                    },
                );
                reduce_task(t, cap);
            }
        }
        EventKind::TaskChecked {
            task,
            delivery,
            name,
            exit_code,
            timed_out,
            expect_failed,
            output,
            duration_ms,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.checked.push(CheckedRecord {
                    delivery: *delivery,
                    name: name.clone(),
                    exit_code: *exit_code,
                    timed_out: *timed_out,
                    expect_failed: expect_failed.clone(),
                    output: output.clone(),
                    duration_ms: *duration_ms,
                    seq,
                    ts_ms: ts,
                });
                t.last_ts_ms = ts;
            }
        }
        EventKind::TaskReviewed {
            task,
            delivery,
            reviewer,
            verdict,
            conclusion,
            findings,
            upstream_changes,
            follow_ups,
            supervised,
        } => {
            let supervised = *supervised;
            if let Some(t) = state.tasks.get_mut(task) {
                let d_seq = t
                    .deliveries
                    .iter()
                    .find(|d| d.n == *delivery)
                    .map(|d| d.seq)
                    .unwrap_or(seq);
                t.reviews.push(ReviewRecord {
                    delivery: *delivery,
                    reviewer: reviewer.clone(),
                    verdict: *verdict,
                    conclusion: conclusion.clone(),
                    findings: findings.clone(),
                    upstream_changes: upstream_changes.clone(),
                    follow_ups: follow_ups.clone(),
                    supervised,
                    seq,
                    ts_ms: ts,
                });
                if supervised {
                    t.pending_supervision = Some(PendingSupervision {
                        delivery: *delivery,
                        delivery_seq: d_seq,
                        review_seq: seq,
                        verdict: *verdict,
                        conclusion: conclusion.clone(),
                        upstream_changes: upstream_changes.clone(),
                        audit_task: None,
                        audit_failures: 0,
                    });
                } else {
                    t.pending_supervision = None;
                }
                t.last_ts_ms = ts;
                state.targets.insert(
                    seq,
                    SeqTarget::TaskReviewed {
                        task: task.clone(),
                        idx: t.reviews.len() - 1,
                    },
                );
                reduce_task(t, cap);
            }
        }
        EventKind::TaskFinding {
            task,
            delivery,
            findings,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.finding_reports.push(FindingRecord {
                    delivery: *delivery,
                    by: event.by.role.clone(),
                    findings: findings.clone(),
                    seq,
                    ts_ms: ts,
                });
                t.last_ts_ms = ts;
            }
        }
        EventKind::TaskState {
            task,
            state: s,
            reason,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.state_changes.push(StateChangeRecord {
                    state: *s,
                    reason: reason.clone(),
                    by: event.by.role.clone(),
                    resumed_to: None,
                    seq,
                    ts_ms: ts,
                });
                if matches!(s, TaskStateChange::Abandoned | TaskStateChange::TakenOver) {
                    t.pending_supervision = None;
                }
                t.last_ts_ms = ts;
                state.targets.insert(
                    seq,
                    SeqTarget::TaskState {
                        task: task.clone(),
                        idx: t.state_changes.len() - 1,
                    },
                );
                reduce_task(t, cap);
            }
        }
        EventKind::MessageQueued {
            to,
            file,
            purpose,
            source_seq,
            for_role,
            prompt,
            ..
        } => {
            state.messages.push(Message {
                seq,
                from: event.by.role.clone(),
                to: to.clone(),
                file: file.clone(),
                purpose: purpose.clone(),
                source_seq: *source_seq,
                for_role: for_role.clone(),
                prompt: prompt.clone(),
                delivered: false,
                dropped: false,
                dropped_reason: None,
                ts_ms: ts,
                via: event.by.via.clone(),
                delivered_ms: None,
            });
            state
                .targets
                .insert(seq, SeqTarget::Message(state.messages.len() - 1));
        }
        EventKind::MessageDelivered { target } => match state.targets.get(target).cloned() {
            Some(SeqTarget::Message(idx)) => {
                let mut touched_role = None;
                if let Some(m) = state.messages.get_mut(idx) {
                    m.delivered = true;
                    m.delivered_ms = Some(ts);
                    touched_role = Some(m.to.clone());
                }
                if let Some(role) = touched_role {
                    bump_stage_touch(state, &role, seq);
                    bump_role_wake(state, &role, seq);
                }
            }
            Some(SeqTarget::Report(idx)) => {
                let mut touched_role = None;
                if let Some(r) = state.reports.get_mut(idx) {
                    r.delivered = true;
                    r.delivered_ms = Some(ts);
                    touched_role = Some(r.to.clone());
                }
                if let Some(role) = touched_role {
                    bump_stage_touch(state, &role, seq);
                    bump_role_wake(state, &role, seq);
                }
            }
            _ => {}
        },
        EventKind::MessageDropped { target, reason } => {
            if let Some(SeqTarget::Message(idx)) = state.targets.get(target)
                && let Some(m) = state.messages.get_mut(*idx)
            {
                m.dropped = true;
                m.dropped_reason = Some(reason.clone());
            }
        }
        EventKind::ReportSent { to, node, file } => {
            state.reports.push(ReportRecord {
                seq,
                from: event.by.role.clone(),
                to: to.clone(),
                node: node.clone(),
                file: file.clone(),
                delivered: false,
                ts_ms: ts,
                delivered_ms: None,
            });
            state
                .targets
                .insert(seq, SeqTarget::Report(state.reports.len() - 1));
        }
        EventKind::AttentionRaised {
            role,
            reason,
            detail,
            needs_user,
            account,
            reset_at_ms,
        } => {
            state.attention.push(Attention {
                seq,
                role: role.clone(),
                reason: reason.clone(),
                detail: detail.clone(),
                open: true,
                ts_ms: ts,
                needs_user: *needs_user,
                cleared_reason: None,
                account: account.clone(),
                reset_at_ms: *reset_at_ms,
            });
            state
                .targets
                .insert(seq, SeqTarget::Attention(state.attention.len() - 1));
        }
        EventKind::AttentionEscalated { target, detail } => {
            if let Some(SeqTarget::Attention(idx)) = state.targets.get(target)
                && let Some(a) = state.attention.get_mut(*idx)
            {
                a.needs_user = true;
                a.detail = detail.clone();
            }
        }
        EventKind::AttentionCleared { target, reason } => {
            if let Some(SeqTarget::Attention(idx)) = state.targets.get(target)
                && let Some(a) = state.attention.get(*idx)
            {
                let role = a.role.clone();
                close_prompt_advice(state, seq, ts, &role, Some(*target));
            }
            let mut touched_role = None;
            if let Some(SeqTarget::Attention(idx)) = state.targets.get(target)
                && let Some(a) = state.attention.get_mut(*idx)
            {
                a.open = false;
                a.cleared_reason = reason.clone();
                state.attention_cleared_ms.insert(*target, ts);
                if reason.as_deref().is_some_and(|r| r.starts_with("sent ")) {
                    touched_role = Some(a.role.clone());
                }
            }
            if let Some(role) = touched_role {
                bump_stage_touch(state, &role, seq);
            }
        }
        // A stage answer lands on a role the log already knows —
        // the stage only answers dialogs of roles it started — and
        // stamps the role's bookkeeping only: no attention record,
        // nothing to clear.
        EventKind::StageAnswered { role, .. } => {
            if let Some(entry) = state.roles.get_mut(role) {
                entry.stage_answer_ms = Some(ts);
            }
            bump_stage_touch(state, role, seq);
        }
        EventKind::AskAnswered { role, target } | EventKind::AskAcknowledged { role, target } => {
            state.ask_answers.push(AskAnswerRecord {
                seq,
                role: role.clone(),
                target: *target,
                ts_ms: ts,
            });
        }
        EventKind::RoleRefused {
            role,
            task,
            command,
            cwd,
            argv,
            rule,
            disposition,
            hosts,
        } => {
            state.role_refusals.push(RoleRefusalRecord {
                seq,
                ts_ms: ts,
                role: role.clone(),
                command: command.clone(),
                rule: rule.clone(),
                disposition: *disposition,
                is_probe: crate::metrics::is_209_probe(command, argv),
                hosts: hosts.clone(),
            });
            if *disposition == RefusalDisposition::Card {
                state.outward_requests.push(OutwardRequestRecord {
                    seq,
                    ts_ms: ts,
                    role: role.clone(),
                    task: task.clone(),
                    command: command.clone(),
                    cwd: cwd.clone(),
                    argv: argv.clone(),
                    why: None,
                    rule: rule.clone(),
                    hosts: hosts.clone(),
                    explicit: false,
                });
            }
        }
        EventKind::OutwardRequested {
            role,
            task,
            command,
            cwd,
            argv,
            why,
            hosts,
        } => state.outward_requests.push(OutwardRequestRecord {
            seq,
            ts_ms: ts,
            role: role.clone(),
            task: task.clone(),
            command: command.clone(),
            cwd: cwd.clone(),
            argv: argv.clone(),
            why: why.clone(),
            rule: None,
            hosts: hosts.clone(),
            explicit: true,
        }),
        EventKind::OutwardCompleted {
            card,
            source_seq,
            outcome,
            exit_code,
            output_tail,
            log_file,
        } => state.outward_completions.push(OutwardCompletedRecord {
            seq,
            ts_ms: ts,
            card: *card,
            source_seq: *source_seq,
            outcome: *outcome,
            exit_code: *exit_code,
            output_tail: output_tail.clone(),
            log_file: log_file.clone(),
        }),
        EventKind::RoleProgress {
            role,
            text,
            progress_kind,
            ..
        } => {
            let record = crate::progress::RoleProgress {
                text: text.clone(),
                kind: *progress_kind,
                ts_ms: ts,
            };
            state.progress.insert(role.clone(), record.clone());
            let trail = state.progress_recent.entry(role.clone()).or_default();
            trail.insert(0, record.clone());
            trail.truncate(crate::progress::MAX_RECENT_PROGRESS);
            if let Some(entry) = state.roles.get_mut(role) {
                entry.progress = Some(record);
            }
        }
        EventKind::PermitGranted {
            id,
            scope,
            role,
            permit_kind,
            rule,
            outward,
            from,
            runner,
        } => {
            state.permits.insert(
                id.clone(),
                PermitRecord {
                    id: id.clone(),
                    scope: *scope,
                    role: role.clone(),
                    kind: *permit_kind,
                    rule: rule.clone(),
                    outward: *outward,
                    from: *from,
                    runner: runner.clone(),
                    seq,
                    ts_ms: ts,
                    max_uses: None,
                    retry_after_fix: false,
                    evidence_run: false,
                    uses_consumed: 0,
                },
            );
        }
        EventKind::PermitConstraints {
            id,
            max_uses,
            retry_after_fix,
            evidence_run,
            initial_uses,
        } => {
            if let Some(p) = state.permits.get_mut(id) {
                p.max_uses = *max_uses;
                p.retry_after_fix = *retry_after_fix;
                p.evidence_run = *evidence_run;
                p.uses_consumed = *initial_uses;
            }
        }
        EventKind::PermitRevoked { id, .. } => {
            state.permits.remove(id);
        }
        EventKind::PermitUsed { grants, .. } => {
            for id in grants {
                if let Some(p) = state.permits.get_mut(id) {
                    p.uses_consumed = p.uses_consumed.saturating_add(1);
                }
            }
        }
        EventKind::RoleApproval { role, decision } => {
            close_prompt_advice(state, seq, ts, role, None);
            state.approvals.push(ApprovalRecord {
                seq,
                role: role.clone(),
                by: event.by.role.clone(),
                decision: *decision,
                ts_ms: ts,
            });
        }
        EventKind::StudioFinished { reason } => {
            state.held = false;
            close_park(state, seq, &event.by.role, ts, "studio.finished");
            state.finished = Some(FinishRecord {
                seq,
                reason: reason.clone(),
                ts_ms: ts,
            });
        }
        EventKind::StudioReopened { reason, card } => {
            state.finished = None;
            state.held = false;
            close_park(state, seq, &event.by.role, ts, "studio.reopened");
            state.reopened = Some(crate::state::ReopenRecord {
                seq,
                reason: reason.clone(),
                ts_ms: ts,
                card: card.clone(),
            });
        }
        EventKind::StudioDeleted { .. } => {
            for entry in state.roles.values_mut() {
                entry.live = false;
                entry.closed = true;
                entry.held = false;
                entry.since_ms = ts;
            }
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::DesignOpened { .. }
        | EventKind::DesignEntry { .. }
        | EventKind::DesignSigned { .. } => crate::design_reduce::apply_event(state, event),
        EventKind::Correction {
            target,
            reason,
            set,
        } => {
            correct::apply_correction(state, *target, set);
            state.corrections.push(CorrectionRecord {
                seq,
                target: *target,
                reason: reason.clone(),
                set: set.clone(),
            });
        }
        EventKind::StudioHalted { reason } => {
            state.halted = Some(HaltRecord {
                seq,
                by: event.by.role.clone(),
                reason: reason.clone(),
                since_ms: ts,
            });
            state.halts.push(HaltEpisode {
                halted_seq: seq,
                by: event.by.role.clone(),
                reason: reason.clone(),
                since_ms: ts,
                resumed_seq: None,
                resumed_by: None,
                resumed_ms: None,
                note: None,
                false_positive: false,
            });
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioResumed {
            note,
            false_positive,
        } => {
            state.halted = None;
            if let Some(ep) = state.halts.last_mut().filter(|h| h.resumed_seq.is_none()) {
                ep.resumed_seq = Some(seq);
                ep.resumed_by = Some(event.by.role.clone());
                ep.resumed_ms = Some(ts);
                ep.note = note.clone();
                ep.false_positive = *false_positive;
            }
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioCoach { muted, .. } => {
            state.coach_muted = *muted;
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::TaskSupervised { task } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.supervised = true;
                t.last_ts_ms = ts;
            }
        }
        EventKind::SupervisionStarted {
            task,
            delivery,
            review_seq,
            audit_task,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                if let Some(p) = &mut t.pending_supervision {
                    p.audit_task = Some(audit_task.clone());
                }
                t.last_ts_ms = ts;
            }
            if let Some(at) = state.tasks.get_mut(audit_task) {
                at.audit_for = Some(AuditTarget {
                    task: task.clone(),
                    delivery: *delivery,
                    review_seq: *review_seq,
                });
                at.last_ts_ms = ts;
            }
        }
        EventKind::SupervisionRetry { task, .. } => {
            if let Some(t) = state.tasks.get_mut(task) {
                if let Some(p) = &mut t.pending_supervision {
                    p.audit_failures += 1;
                }
                t.last_ts_ms = ts;
            }
        }
        EventKind::SupervisionVerdict {
            task,
            verdict,
            report,
            findings,
            follow_ups,
            usage,
        } => {
            if let Some(u) = usage {
                state.usage.add(u);
            }
            let target = if let Some(at) = state.tasks.get_mut(task) {
                at.audit_verdicts.push(AuditReportRecord {
                    verdict: *verdict,
                    report: report.clone(),
                    findings: findings.clone(),
                    follow_ups: follow_ups.clone(),
                    usage: usage.clone(),
                    seq,
                    ts_ms: ts,
                });
                at.last_ts_ms = ts;
                reduce_task(at, cap);
                at.audit_for.clone()
            } else {
                None
            };
            if let Some(AuditTarget {
                task: build_id,
                delivery,
                review_seq,
            }) = target
                && let Some(bt) = state.tasks.get_mut(&build_id)
            {
                let step = match verdict {
                    AuditVerdict::Pass => SupervisionStep::Passed,
                    AuditVerdict::ChangesRequested => SupervisionStep::ChangesRequested,
                };
                bt.supervision_events.push(SupervisionEventRecord {
                    step,
                    seq,
                    ts_ms: ts,
                });
                bt.latest_supervision = Some(SupervisionOutcome {
                    audit_task: task.clone(),
                    delivery,
                    review_seq,
                    verdict: *verdict,
                    verdict_seq: seq,
                    report: report.clone(),
                    findings: findings.clone(),
                    disputed: false,
                    dispute_seq: None,
                    dispute_reason: None,
                    dispute_decision: None,
                });
                bt.pending_supervision = None;
                bt.last_ts_ms = ts;
                reduce_task(bt, cap);
            }
        }
        EventKind::SupervisionSkipped { task, .. } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.supervision_events.push(SupervisionEventRecord {
                    step: SupervisionStep::Skipped,
                    seq,
                    ts_ms: ts,
                });
                t.pending_supervision = None;
                t.last_ts_ms = ts;
                reduce_task(t, cap);
            }
        }
        EventKind::TaskDisputed {
            task,
            audit_task,
            reason,
            ..
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.disputed_audits.insert(audit_task.clone());
                if let Some(o) = &mut t.latest_supervision {
                    o.disputed = true;
                    o.dispute_seq = Some(seq);
                    o.dispute_reason = Some(reason.clone());
                }
                t.supervision_events.push(SupervisionEventRecord {
                    step: SupervisionStep::Disputed,
                    seq,
                    ts_ms: ts,
                });
                t.last_ts_ms = ts;
                reduce_task(t, cap);
            }
        }
        EventKind::DisputeDecided { task, decision, .. } => {
            if let Some(t) = state.tasks.get_mut(task) {
                if let Some(o) = &mut t.latest_supervision {
                    o.dispute_decision = Some(*decision);
                }
                let step = match decision {
                    DisputeDecision::Uphold => SupervisionStep::DisputeUphold,
                    DisputeDecision::Overrule => SupervisionStep::DisputeOverrule,
                };
                t.supervision_events.push(SupervisionEventRecord {
                    step,
                    seq,
                    ts_ms: ts,
                });
                t.pending_supervision = None;
                t.last_ts_ms = ts;
                reduce_task(t, cap);
            }
        }
        EventKind::StudioHeld { .. } => {
            state.held = true;
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioUnheld { .. } => {
            state.held = false;
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioParked {
            quiet_since_ms,
            reason,
        } => {
            let record = crate::park::ParkedRecord {
                seq,
                by: event.by.role.clone(),
                since_ms: ts,
                quiet_since_ms: *quiet_since_ms,
                reason: reason.clone(),
            };
            if state.parked.is_none() {
                state.parks.push(crate::park::ParkEpisode {
                    parked_seq: seq,
                    by: event.by.role.clone(),
                    since_ms: ts,
                    quiet_since_ms: *quiet_since_ms,
                    reason: reason.clone(),
                    unparked_seq: None,
                    unparked_by: None,
                    unparked_ms: None,
                    unparked_cause: None,
                });
            }
            state.parked = Some(record);
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioUnparked { cause, .. } => {
            close_park(state, seq, &event.by.role, ts, cause);
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::ArtifactFrozen {
            id,
            sha256,
            file,
            kind,
            name,
            source_task,
            size_bytes,
            note,
        } => {
            state.artifacts.insert(
                id.clone(),
                ArtifactRecord {
                    id: id.clone(),
                    sha256: sha256.clone(),
                    file: file.clone(),
                    kind: *kind,
                    name: name.clone(),
                    source_task: source_task.clone(),
                    size_bytes: *size_bytes,
                    note: note.clone(),
                    by: event.by.role.clone(),
                    seq,
                    ts_ms: ts,
                },
            );
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::StudioPolicy {
            protected_paths,
            evidence_budget_per_req,
        } => {
            if let Some(cfg) = state.studio.as_mut() {
                cfg.protected_paths = protected_paths.clone();
                cfg.evidence_budget_per_req = *evidence_budget_per_req;
            }
            state.targets.insert(seq, SeqTarget::Studio);
        }
        EventKind::TaskPolicy {
            task,
            protect_paths,
            evidence_policy,
            preflight_check,
            required_artifacts,
        } => {
            if let Some(t) = state.tasks.get_mut(task) {
                t.protect_paths = protect_paths.clone();
                t.evidence_policy = *evidence_policy;
                t.preflight_check = preflight_check.clone();
                t.required_artifacts = required_artifacts.clone();
                t.last_ts_ms = ts;
            }
        }
        EventKind::DeliveryEvidence {
            task,
            delivery,
            evidence_artifacts,
            evidence_paths,
        } => {
            if let Some(t) = state.tasks.get_mut(task)
                && let Some(d) = t.deliveries.iter_mut().find(|d| d.n == *delivery)
            {
                d.evidence_artifacts = evidence_artifacts.clone();
                d.evidence_paths = evidence_paths.clone();
                t.last_ts_ms = ts;
            }
        }
        EventKind::EvidencePreflightPassed {
            task,
            check_name,
            head_commit,
            log_path,
        } => {
            state.evidence_preflights.push(EvidencePreflightRecord {
                task: task.clone(),
                check_name: check_name.clone(),
                head_commit: head_commit.clone(),
                log_path: log_path.clone(),
                by: event.by.role.clone(),
                seq,
                ts_ms: ts,
            });
            if let Some(t) = state.tasks.get_mut(task) {
                t.last_ts_ms = ts;
            }
        }
        EventKind::EvidenceRunRecorded {
            task,
            requirement_version,
            run_id,
            permit_id,
            attempt,
            head_commit,
            outcome,
            artifact_id,
            exit_code,
            note,
        } => {
            state.evidence_runs.push(EvidenceRunRecord {
                task: task.clone(),
                requirement_version: *requirement_version,
                run_id: run_id.clone(),
                permit_id: permit_id.clone(),
                attempt: *attempt,
                head_commit: head_commit.clone(),
                outcome: *outcome,
                artifact_id: artifact_id.clone(),
                exit_code: *exit_code,
                note: note.clone(),
                by: event.by.role.clone(),
                seq,
                ts_ms: ts,
            });
            if let Some(t) = state.tasks.get_mut(task) {
                t.last_ts_ms = ts;
            }
        }
        EventKind::Unknown { .. } => {}
    }
}

/// Fold a whole log. `replay(&log[..n])` equals applying the first `n`
/// events one at a time, for every prefix `n`.
pub fn replay(events: &[Event]) -> StudioState {
    let mut state = StudioState::default();
    for event in events {
        apply(&mut state, event);
    }
    state
}
