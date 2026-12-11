//! The summary's derivation half: `Task`, `RoleSummary` and the
//! attention/role projections `summary()` assembles into the
//! `backlot` document. Pure functions over ledger state — no
//! credentials, prompt text or session IDs pass through.

use std::collections::BTreeMap;

use crate::design::{DesignGate, DesignPhase, DesignQuestion};
use crate::event::Priority;
use crate::progress::{RoleProgress, RoleRunning, cap_progress, cap_running};
use crate::state::{RoleLifecycle, StudioState, Task, actor_task};
use crate::summary::{DesignSummary, PermitSummary, RoleSummary, TaskSummary, Work, cap, steady};

/// A studio is finished when its ledger carries `studio.finished`,
/// or — for ledgers that predate the marker — when every task it
/// knows is terminal and no recorded role is still live. A parked
/// studio closed its fixed seats on purpose and is never finished by
/// that fallback.
pub(crate) fn finished(state: &StudioState) -> bool {
    state.finished.is_some()
        || (state.parked.is_none()
            && !state.tasks.is_empty()
            && state.tasks.values().all(|t| t.status.is_terminal())
            && state
                .roles
                .values()
                .all(|r| r.lifecycle() != RoleLifecycle::Live))
}

/// One task's dock projection (S2): the row state, the dependency
/// waits, the current cast's key and candidate name, the latest
/// delivery's number and actor-reported checks, the latest verdict.
/// One task's dock projection (S2): the row state, the dependency
/// waits, the current cast's key and candidate name, the latest
/// delivery's number and actor-reported checks, the latest verdict.
pub(crate) fn task_summary(state: &StudioState, task: &Task) -> TaskSummary {
    let latest = task.deliveries.last();
    let checks = latest.and_then(|d| {
        (!d.checks.is_empty()).then(|| {
            cap(&d
                .checks
                .iter()
                .map(|c| format!("{}:{}", c.name, if c.passed { "pass" } else { "fail" }))
                .collect::<Vec<_>>()
                .join(" "))
        })
    });
    let (actor_role, actor_name) = match &task.cast {
        Some(cast) => (
            Some(cap(&format!("actor-{}-c{}", task.id, task.casts.len()))),
            Some(cap(&cast.candidate)),
        ),
        None => (None, None),
    };
    TaskSummary {
        id: cap(&task.id),
        title: cap(&task.title),
        status: task.status,
        priority: task.priority,
        requirement_version: task.requirement_version,
        behind: task.is_behind(state.requirement_version),
        rework_rounds: task.rework_rounds,
        rework_cap: state.rework_cap(),
        actor_role,
        actor_name,
        waits_for: task
            .dependencies
            .iter()
            .filter(|d| state.tasks.get(*d).is_some_and(|t| !t.status.is_terminal()))
            .map(|d| cap(d))
            .collect(),
        latest_delivery: latest.map(|d| d.n),
        latest_checks: checks,
        latest_verdict: task.reviews.last().map(|r| r.verdict),
    }
}

/// Role keys in panel order: the fixed roles first, then the actors —
/// open people (live or lost) before closed, each group sorted by
/// the task's priority high-first and then by role key. Every
/// recorded role is listed — a closed person stays while the studio
/// is live (R19), so there is no count cap.
/// Role keys in panel order: the fixed roles first, then the actors —
/// open people (live or lost) before closed, each group sorted by
/// the task's priority high-first and then by role key. Every
/// recorded role is listed — a closed person stays while the studio
/// is live (R19), so there is no count cap.
pub(crate) fn role_keys(state: &StudioState) -> Vec<&str> {
    const FIXED: &[&str] = crate::roles::FIXED_ROLES;
    let mut actors: Vec<&str> = state
        .roles
        .keys()
        .map(String::as_str)
        .filter(|k| !FIXED.contains(k))
        .collect();
    actors.sort_by(|a, b| {
        let closed = |k: &str| state.roles[k].lifecycle() == RoleLifecycle::Closed;
        closed(a)
            .cmp(&closed(b))
            .then(role_priority(state, b).cmp(&role_priority(state, a)))
            .then(a.cmp(b))
    });
    FIXED
        .iter()
        .copied()
        .filter(|k| state.roles.contains_key(*k) || state.fixed_identity(k).is_some())
        .chain(actors)
        .collect()
}

/// Calm standby row for a cast fixed role that has not started yet.
fn standby_role_summary(state: &StudioState, role: &str) -> Option<RoleSummary> {
    let actor = state.fixed_identity(role)?;
    Some(RoleSummary {
        role: role.into(),
        name: role_name(state, role),
        terminal: None,
        runner: Some(cap(&actor.runner)),
        model: Some(cap(&actor.model)),
        effort: actor.effort.as_deref().map(cap),
        state: "standby".into(),
        doing: None,
        progress: None,
        recent_progress: Vec::new(),
        running: None,
        work: None,
        failed: None,
        workdir: None,
        task: None,
        priority: None,
        resumable: false,
        since_ms: 0,
        attention: None,
        attention_class: None,
        asks: None,
        prompt_advice: None,
        attention_user: false,
        attention_seq: None,
        attention_detail: None,
        attention_target: None,
        permits: Vec::new(),
        stage_answer_ms: None,
        can_answer_prompt: crate::caps::can_answer_prompt(&actor.runner),
        restarted_ms: None,
        idle_since_ms: None,
        queue: None,
        account: None,
    })
}

/// An actor's task priority for ordering — `normal` when the key
/// names no task.
/// An actor's task priority for ordering — `normal` when the key
/// names no task.
pub(crate) fn role_priority(state: &StudioState, role: &str) -> Priority {
    actor_task(role)
        .and_then(|t| state.tasks.get(t))
        .map(|t| t.priority)
        .unwrap_or_default()
}

/// The candidate name for `actor-<task>-c<n>` keys, else the key.
/// Public: the stage names a role terminal's `herdr.tab` by it.
/// The candidate name for `actor-<task>-c<n>` keys, else the key.
/// Public: the stage names a role terminal's `herdr.tab` by it.
pub fn role_name(state: &StudioState, role: &str) -> String {
    let base = || cap(role);
    let Some(rest) = role.strip_prefix("actor-") else {
        return base();
    };
    let Some((task, n)) = rest.rsplit_once("-c") else {
        return base();
    };
    let Ok(n) = n.parse::<usize>() else {
        return base();
    };
    state
        .tasks
        .get(task)
        .and_then(|t| t.casts.get(n.saturating_sub(1)))
        .map(|c| cap(&c.candidate))
        .unwrap_or_else(base)
}

/// The open attention a role's row should carry: the first that is not
/// `info`, else the first `info` one. A role can hold both — an
/// `outward action` refusal (now `info`) beside a permission prompt —
/// and the row must show the one that waits on the person, never let
/// the informational refusal mask it.
pub(crate) fn role_open_attention<'a>(
    state: &'a StudioState,
    role: &str,
) -> Option<&'a crate::state::Attention> {
    state
        .open_attention()
        .filter(|a| a.role == role)
        .min_by_key(|a| {
            if a.reason == crate::event::PERMISSION_PROMPT && prompt_is_users(state, a) {
                0u8
            } else {
                match crate::attention::AttentionClass::of(&a.reason, a.needs_user) {
                    crate::attention::AttentionClass::NeedsYou => 1,
                    crate::attention::AttentionClass::Stuck => 2,
                    crate::attention::AttentionClass::Info => 3,
                }
            }
        })
}

/// The open attention on this role, if any. A `permission
/// prompt` the director may not answer — a flagged `BACKLOT_*`
/// screen, or any prompt on a role that is not an actor — is marked
/// as the user's (S9b).
pub(crate) fn role_attention(state: &StudioState, role: &str) -> Option<String> {
    role_open_attention(state, role).map(|a| {
        if a.reason == crate::event::PERMISSION_PROMPT && prompt_is_users(state, a) {
            cap(&format!("{} — needs the user", a.reason))
        } else {
            cap(&a.reason)
        }
    })
}

/// The open attention's display detail (S1): the
/// `"; [needs the user; ]screen saved to attention/<seq>.txt"` tail
/// trimmed, then the usual cap. A raise that carried no tool line at
/// all — a prompt nothing bound to — reads `unbound prompt — peek
/// screen`.
/// The open attention's display detail (S1): the
/// `"; [needs the user; ]screen saved to attention/<seq>.txt"` tail
/// trimmed, then the usual cap. A raise that carried no tool line at
/// all — a prompt nothing bound to — reads `unbound prompt — peek
/// screen`.
pub(crate) fn attention_detail(a: &crate::state::Attention) -> String {
    let tail = format!("screen saved to attention/{}.txt", a.seq);
    let body = a
        .detail
        .rsplit_once(tail.as_str())
        .map(|(head, _)| head)
        .unwrap_or(a.detail.as_str());
    let body = trim_tail(body);
    let body = body.strip_suffix("needs the user").map_or(body, trim_tail);
    if body.is_empty() {
        "unbound prompt — peek screen".to_string()
    } else {
        cap(body)
    }
}

/// `"; "`, `" — "` and whitespace off a detail's right edge.
pub(crate) fn trim_tail(s: &str) -> &str {
    s.trim_end_matches(|c: char| c == ';' || c.is_whitespace() || c == '—')
}

/// The role's open attention is the user's to answer — the same rule
/// the `needs the user` marker follows, as a flag clients can count
/// without re-reading the text (the lot pill's urgent count).
/// The role's open attention is the user's to answer — the same rule
/// the `needs the user` marker follows, as a flag clients can count
/// without re-reading the text (the lot pill's urgent count).
pub(crate) fn role_attention_user(state: &StudioState, role: &str) -> bool {
    state.open_attention().any(|a| {
        a.role == role && a.reason == crate::event::PERMISSION_PROMPT && prompt_is_users(state, a)
    })
}

/// A permission prompt is the person's when it was raised as theirs, sits
/// on a role that is not an actor, or carries open advice: an actor prompt
/// starts as the director's, and the director's advice is what puts it in
/// front of the person, who alone approves it.
pub(crate) fn prompt_is_users(state: &StudioState, a: &crate::state::Attention) -> bool {
    a.needs_user || crate::state::actor_task(&a.role).is_none() || prompt_advised(state, a)
}

/// The prompt attention `a` carries advice nobody has closed yet.
pub(crate) fn prompt_advised(state: &StudioState, a: &crate::state::Attention) -> bool {
    a.reason == crate::event::PERMISSION_PROMPT
        && state.messages.iter().any(|m| {
            !m.dropped
                && m.prompt
                    .as_ref()
                    .is_some_and(|p| p.role == a.role && p.attention == a.seq)
                && !state.ask_answers.iter().any(|x| x.target == m.seq)
        })
}

/// The first ledger action `role` recorded after `seq`, as
/// `(seq, ts_ms)`. The person often answers in the role's terminal,
/// and every real role-written event that follows (a revised
/// requirement, a report, a delivery, a new tell, a cast, a review,
/// …) answers the earlier question just as a user `tell` would.
/// Stage-written events never count: they describe the stage, not the
/// role. A bare `role.progress` is not an action here — including the
/// progress-only write a nudge can force while the role is still
/// waiting on the person.
fn role_action_after(state: &StudioState, role: &str, seq: u64) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;
    let mut hit = |seq: u64, ts_ms: u64| {
        if best.is_none_or(|(s, _)| seq < s) {
            best = Some((seq, ts_ms));
        }
    };
    for m in state
        .messages
        .iter()
        .filter(|m| m.from == role && m.seq > seq)
    {
        hit(m.seq, m.ts_ms);
    }
    for r in state
        .reports
        .iter()
        .filter(|r| r.from == role && r.seq > seq)
    {
        hit(r.seq, r.ts_ms);
    }
    for a in state
        .approvals
        .iter()
        .filter(|a| a.by == role && a.seq > seq)
    {
        hit(a.seq, a.ts_ms);
    }
    match role {
        "producer" => {
            for r in state.requirements.iter().filter(|r| r.seq > seq) {
                hit(r.seq, r.ts_ms);
            }
        }
        "writer" => {
            for p in state.plans.iter().filter(|p| p.seq > seq) {
                hit(p.seq, p.ts_ms);
            }
        }
        _ => {}
    }
    for e in state
        .design
        .iter()
        .chain(state.design_history.values())
        .flat_map(|d| d.rounds.iter())
        .flat_map(|r| r.entries.iter())
        .filter(|e| e.by == role && e.seq > seq)
    {
        hit(e.seq, e.ts_ms);
    }
    let task_id = crate::state::actor_task(role);
    for task in state.tasks.values() {
        if task.created_by == role && task.created_seq > seq {
            hit(task.created_seq, task.created_ts_ms);
        }
        for c in task.casts.iter().filter(|c| c.by == role && c.seq > seq) {
            hit(c.seq, c.ts_ms);
        }
        for r in task
            .reviews
            .iter()
            .filter(|r| r.reviewer == role && r.seq > seq)
        {
            hit(r.seq, r.ts_ms);
        }
        for f in task
            .finding_reports
            .iter()
            .filter(|f| f.by == role && f.seq > seq)
        {
            hit(f.seq, f.ts_ms);
        }
        for c in task
            .state_changes
            .iter()
            .filter(|c| c.by == role && c.seq > seq)
        {
            hit(c.seq, c.ts_ms);
        }
        if task_id == Some(task.id.as_str()) {
            for d in task.deliveries.iter().filter(|d| d.seq > seq) {
                hit(d.seq, d.ts_ms);
            }
        }
    }
    best
}

/// The role's newest `tell user --ask` message.
pub(crate) fn latest_ask<'a>(
    state: &'a StudioState,
    role: &str,
) -> Option<&'a crate::state::Message> {
    state
        .messages
        .iter()
        .filter(|m| {
            m.from == role
                && m.to == "user"
                && !m.dropped
                && m.purpose.as_deref() == Some("ask")
                && m.source_seq.is_none()
                && m.prompt.is_none()
        })
        .max_by_key(|m| m.seq)
}

/// The first event that answered `role`'s `tell user` at `ask_seq`,
/// as `(seq, ts_ms)`: a user `tell` back, a durable `ask.answered` or
/// `ask.acknowledged`, a real later ledger action by `role`, or
/// `studio.finished`/`studio.reopened`. A bare `role.progress` never
/// answers it. A reopen does not un-answer an earlier finish: both are
/// answer events in their own right.
pub(crate) fn ask_answered_at(state: &StudioState, role: &str, ask_seq: u64) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;
    let mut hit = |seq: u64, ts_ms: u64| {
        if best.is_none_or(|(s, _)| seq < s) {
            best = Some((seq, ts_ms));
        }
    };
    for m in state
        .messages
        .iter()
        .filter(|m| m.from == "user" && m.to == role && m.seq > ask_seq)
    {
        hit(m.seq, m.ts_ms);
    }
    if let Some(f) = state.finished.as_ref().filter(|f| f.seq > ask_seq) {
        hit(f.seq, f.ts_ms);
    }
    if let Some(r) = state.reopened.as_ref().filter(|r| r.seq > ask_seq) {
        hit(r.seq, r.ts_ms);
    }
    for a in state
        .ask_answers
        .iter()
        .filter(|a| a.target == ask_seq || (a.target == 0 && a.role == role && a.seq > ask_seq))
    {
        hit(a.seq, a.ts_ms);
    }
    if let Some((seq, ts_ms)) = role_action_after(state, role, ask_seq) {
        hit(seq, ts_ms);
    }
    best
}

/// Whether `role`'s `tell user` at `ask_seq` has been answered.
pub fn is_ask_answered(state: &StudioState, role: &str, ask_seq: u64) -> bool {
    ask_answered_at(state, role, ask_seq).is_some()
}

/// The role's currently open `tell user`, if any.
pub fn open_ask<'a>(state: &'a StudioState, role: &str) -> Option<&'a crate::state::Message> {
    latest_ask(state, role).filter(|m| !is_ask_answered(state, role, m.seq))
}

/// The role's newest `tell user` the user has not answered with a
/// `tell` back to that role, directly in the terminal (`ask.answered`),
/// or via a later role ledger action — and `studio.finished` answers
/// it: a finish is the answering event for every open question, so a
/// finished studio shows none (L6). `snippets` carries the message
/// bodies the stage read for the exchange projection; a body it could
/// not read falls back to a neutral line so the question is never
/// hidden.
pub(crate) fn role_asks(
    studio: &str,
    state: &StudioState,
    role: &str,
    snippets: &BTreeMap<(String, u64), String>,
) -> Option<String> {
    let ask = open_ask(state, role)?;
    Some(cap(snippets
        .get(&(studio.to_string(), ask.seq))
        .map(String::as_str)
        .unwrap_or("question — see the studio dock")))
}

fn prompt_advice_summary(
    state: &StudioState,
    role: &str,
) -> Option<crate::summary::PromptAdviceSummary> {
    let attn = role_open_attention(state, role)?;
    if attn.reason != crate::event::PERMISSION_PROMPT {
        return None;
    }
    state
        .messages
        .iter()
        .filter(|m| {
            m.to == "user"
                && !m.dropped
                && m.purpose.as_deref() == Some("ask")
                && !state.ask_answers.iter().any(|a| a.target == m.seq)
                && m.prompt
                    .as_ref()
                    .is_some_and(|p| p.role == role && p.attention == attn.seq)
        })
        .max_by_key(|m| m.seq)
        .and_then(|m| {
            m.prompt
                .as_ref()
                .map(|p| crate::summary::PromptAdviceSummary {
                    advisor: m.from.clone(),
                    advise: p.advise,
                    why: p.why.clone(),
                    seq: m.seq,
                })
        })
}

/// One role's summary. `live` maps a terminal address to what the
/// program there reports doing; `work` the watch pass's per-role
/// screen classification, `failed` a role's StopFailure error,
/// `running_map` the live deepest descendant command per `(studio, role)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn role_summary(
    studio: &str,
    state: &StudioState,
    role: &str,
    live: &BTreeMap<String, String>,
    work: &BTreeMap<(String, String), Work>,
    failed: &BTreeMap<(String, String), String>,
    snippets: &BTreeMap<(String, u64), String>,
    running_map: &BTreeMap<(String, String), RoleRunning>,
) -> Option<RoleSummary> {
    let Some(r) = state.roles.get(role) else {
        return standby_role_summary(state, role);
    };
    let lifecycle = r.lifecycle();
    let terminal = r.terminal.clone();
    // `doing`: what a live terminal reports; actors fall back to their
    // task. Lost and closed roles have none.
    let doing = match lifecycle {
        RoleLifecycle::Live => terminal
            .as_ref()
            .and_then(|t| live.get(t))
            .map(|d| steady(d))
            .filter(|d| !d.is_empty())
            .map(|d| cap(&d))
            .or_else(|| {
                actor_task(role).map(|t| {
                    if state
                        .tasks
                        .get(t)
                        .is_some_and(|task| task.is_behind(state.requirement_version))
                    {
                        format!("task {} · behind v{}", cap(t), state.requirement_version)
                    } else {
                        format!("task {}", cap(t))
                    }
                })
            }),
        _ => None,
    };
    // Work is a live screen's read — a stale sample for a role that
    // stopped being live is dropped here, never shown.
    let work = (lifecycle == RoleLifecycle::Live)
        .then(|| work.get(&(studio.to_string(), role.to_string())))
        .flatten()
        .copied();
    // D5 `running`: deepest descendant command line + since_ms, only while Working.
    let running = (lifecycle == RoleLifecycle::Live && work == Some(Work::Working))
        .then(|| running_map.get(&(studio.to_string(), role.to_string())))
        .flatten()
        .map(|d| RoleRunning {
            cmd: cap_running(&d.cmd),
            since_ms: d.since_ms,
        });
    let progress = state.progress.get(role).map(|p| RoleProgress {
        text: cap_progress(&p.text),
        kind: p.kind,
        ts_ms: p.ts_ms,
    });
    let is_closed = lifecycle == RoleLifecycle::Closed
        && r.close_reason.as_deref() != Some(crate::park::PARKED);
    let recent_progress = if is_closed {
        Vec::new()
    } else {
        state
            .progress_recent
            .get(role)
            .map(|trail| {
                trail
                    .iter()
                    .map(|p| RoleProgress {
                        text: cap_progress(&p.text),
                        kind: p.kind,
                        ts_ms: p.ts_ms,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // Like `work`: a live read only, dropped for a lost or closed role.
    let failed = (lifecycle == RoleLifecycle::Live)
        .then(|| failed.get(&(studio.to_string(), role.to_string())))
        .flatten()
        .map(|e| cap(e));
    let task = actor_task(role).map(String::from);
    let priority = task
        .as_deref()
        .and_then(|t| state.tasks.get(t))
        .map(|t| t.priority);
    let actor = r.actor.as_ref();
    let open = role_open_attention(state, role);
    Some(RoleSummary {
        role: cap(role),
        name: role_name(state, role),
        terminal: terminal.map(|t| cap(&t)),
        runner: actor.map(|a| cap(&a.runner)),
        model: actor.map(|a| cap(&a.model)),
        effort: actor.and_then(|a| a.effort.clone().filter(|e| !e.is_empty()).map(|e| cap(&e))),
        state: match lifecycle {
            RoleLifecycle::Live => "live",
            RoleLifecycle::Lost => "lost",
            RoleLifecycle::Closed if r.close_reason.as_deref() == Some(crate::park::PARKED) => {
                "parked"
            }
            RoleLifecycle::Closed => "closed",
        }
        .into(),
        doing,
        progress,
        recent_progress,
        running,
        work,
        failed,
        workdir: None,
        task: task.map(|t| cap(&t)),
        priority,
        resumable: lifecycle == RoleLifecycle::Closed && r.session_id.is_some() && !r.held,
        since_ms: r.since_ms,
        attention: role_attention(state, role),
        attention_class: open
            .map(|a| crate::attention::AttentionClass::of(&a.reason, a.needs_user)),
        asks: role_asks(studio, state, role, snippets),
        prompt_advice: prompt_advice_summary(state, role),
        attention_user: role_attention_user(state, role),
        attention_seq: open.map(|a| a.seq),
        attention_detail: open.map(attention_detail),
        permits: state
            .permits
            .values()
            .filter(|p| p.reaches(role))
            .map(|p| PermitSummary {
                id: p.id.clone(),
                rule: p.rule.clone(),
                permit_kind: p.kind,
                scope: p.scope,
                outward: p.outward,
                runner: p.runner.clone(),
                seq: p.seq,
                ts_ms: p.ts_ms,
            })
            .collect(),
        attention_target: open
            .map(|a| {
                let tail = format!("screen saved to attention/{}.txt", a.seq);
                let body = a
                    .detail
                    .rsplit_once(tail.as_str())
                    .map(|(head, _)| head)
                    .unwrap_or(a.detail.as_str());
                let body = trim_tail(body);
                body.strip_suffix("needs the user")
                    .map_or(body, trim_tail)
                    .to_string()
            })
            .filter(|s| !s.is_empty()),
        stage_answer_ms: r.stage_answer_ms,
        can_answer_prompt: actor.is_none_or(|a| crate::caps::can_answer_prompt(&a.runner)),
        restarted_ms: r.restarted_ms,
        // The stage overlays the live idle stretch on the dock view; a
        // pure summary leaves it out.
        idle_since_ms: None,
        queue: None,
        account: None,
    })
}

const MAX_DESIGN_QUESTIONS: usize = 3;

fn cap_question(q: &DesignQuestion) -> DesignQuestion {
    DesignQuestion {
        id: cap(&q.id),
        prompt: cap(&q.prompt),
        recommendation: cap(&q.recommendation),
        section_ref: q.section_ref.as_deref().map(cap),
    }
}

fn tasks_dispatched(state: &StudioState, version: u32) -> bool {
    let mut tasks = state
        .tasks
        .values()
        .filter(|t| t.requirement_version == version)
        .peekable();
    tasks.peek().is_some() && tasks.all(|t| t.cast.is_some())
}

/// Active or finalized opening design projection for `StudioSummary.design` (§4.1).
pub(crate) fn design_summary(
    state: &StudioState,
    studio_snippets: &BTreeMap<u64, String>,
) -> Option<DesignSummary> {
    let cfg = state.studio.as_ref()?;
    if cfg.design_gate != DesignGate::Required {
        return None;
    }
    let d = state.design.as_ref()?;
    if d.version != state.requirement_version || d.phase == DesignPhase::Idle {
        return None;
    }
    let slim = d.phase == DesignPhase::Signed && tasks_dispatched(state, d.version);
    let summary = if slim
        || matches!(
            d.phase,
            DesignPhase::SuggestSkip
                | DesignPhase::WaitingProposal
                | DesignPhase::WaitingBuildability
                | DesignPhase::WaitingSummary
        ) {
        None
    } else {
        d.latest_summary_seq()
            .and_then(|seq| studio_snippets.get(&seq))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(cap)
    };
    let questions = if d.phase == DesignPhase::WaitingUser {
        d.open_questions()
            .iter()
            .take(MAX_DESIGN_QUESTIONS)
            .map(cap_question)
            .collect()
    } else {
        Vec::new()
    };
    let proposed_checks = if slim {
        Vec::new()
    } else {
        d.proposed_checks.clone()
    };
    Some(DesignSummary {
        version: d.version,
        round: d.round,
        phase: d.phase,
        waiting_user: d.phase.is_waiting_user(),
        suggest_skip: d.suggest_skip,
        skip_reason: d.skip_reason.as_deref().map(cap),
        doc_file: cap(&d.doc_file),
        summary,
        questions,
        proposed_checks,
        waiting_since_ms: d
            .phase
            .is_waiting_user()
            .then_some(d.waiting_since_ms)
            .flatten(),
    })
}
