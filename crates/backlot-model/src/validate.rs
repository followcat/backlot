//! Append-time validation. `validate` runs before an event is written;
//! a `Refusal` is the one-line reason the CLI prints with exit code 1.

use crate::correct::{SeqTarget, correction_keys, correction_value_ok, parse_verdict};
use crate::event::*;
use crate::state::{RoleLifecycle, StudioState, TaskStatus, actor_task};

pub use crate::refusal::Refusal;

fn require_studio(state: &StudioState) -> Result<&crate::state::StudioConfig, Refusal> {
    state.studio.as_ref().ok_or(Refusal::NoStudio)
}

/// The strict calm required before a finished studio may grow: every
/// task terminal, and no role live, held for reopen, or owed a restart.
fn finished_growth_calm(state: &StudioState) -> bool {
    state.tasks.values().all(|t| t.status.is_terminal())
        && state
            .roles
            .values()
            .all(|r| !r.live && !r.held && r.restart.is_none())
}

fn valid_member_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn check_prompt_advice(
    state: &StudioState,
    by_role: &str,
    link: &PromptAdvice,
) -> Result<(), Refusal> {
    if by_role == link.role {
        return Err(Refusal::InvalidOutward(format!(
            "role '{}' cannot advise its own permission prompt",
            link.role
        )));
    }
    if link.why.trim().is_empty() {
        return Err(Refusal::InvalidOutward(
            "prompt advice requires a non-empty why".into(),
        ));
    }
    let attn = state
        .attention
        .iter()
        .find(|a| a.seq == link.attention)
        .filter(|a| a.open && a.role == link.role && a.reason == PERMISSION_PROMPT);
    if attn.is_none() {
        return Err(Refusal::NoPermissionPrompt(link.role.clone()));
    }
    Ok(())
}

fn state_name(state: &StudioState) -> &str {
    // StudioState does not carry the directory name; the CLI names it in
    // its own refusal. Validation still keeps the actionable workspace hint.
    state
        .studio
        .as_ref()
        .map(|_| "this studio")
        .unwrap_or("studio")
}

fn require_task<'a>(state: &'a StudioState, id: &str) -> Result<&'a crate::state::Task, Refusal> {
    state
        .tasks
        .get(id)
        .ok_or_else(|| Refusal::NoTask(id.into()))
}

/// Reader-first folds an unrecognized cause into [`Cause::Unknown`] so an
/// old build replays a newer ledger, but no write may emit it: a review,
/// finding or verdict carrying it is refused (AD-5, symmetric with an
/// unknown design slot).
fn check_causes(findings: &[Finding]) -> Result<(), Refusal> {
    match findings.iter().find(|f| f.cause == Cause::Unknown) {
        Some(f) => Err(Refusal::UnknownCause {
            finding: f.id.clone(),
        }),
        None => Ok(()),
    }
}

/// Minimum words in a passing supervision report. Real audit prose names
/// several diff hunks, checks and behaviors and clears this comfortably;
/// a token or one-line reply does not.
pub const AUDIT_PASS_MIN_WORDS: usize = 16;

/// Minimum bytes in a passing supervision report: a long run of punctuation
/// can pass the word count without saying anything.
pub const AUDIT_PASS_MIN_BYTES: usize = 96;

/// Bodies a supervision actor has historically submitted in place of an
/// audit. Matching is exact after trimming and lowercasing, so ordinary
/// prose containing one of these words is not refused.
const AUDIT_PLACEHOLDER_BODIES: &[&str] = &[
    "probe",
    "placeholder",
    "todo",
    "tbd",
    "n/a",
    "na",
    "none",
    "ok",
    "okay",
    "done",
    "pass",
    "lgtm",
    "looks good",
];

const AUDIT_PASS_REPORT_GUIDANCE: &str =
    "name the diffs you read, the tests/checks you inspected, and the behavior you verified";

/// Refuse a `pass` audit body that cannot carry an audit: empty, a known
/// placeholder, or below the word/byte floor. Pure so append-time validation
/// and the `backlot verdict` subcommand share one predicate.
pub fn audit_pass_report_refusal(body: &str) -> Option<Refusal> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Some(Refusal::SupervisionRefused(format!(
            "audit pass report is empty; {AUDIT_PASS_REPORT_GUIDANCE}"
        )));
    }
    let lower = trimmed.to_lowercase();
    if AUDIT_PLACEHOLDER_BODIES.contains(&lower.as_str()) {
        return Some(Refusal::SupervisionRefused(format!(
            "audit pass report is only the placeholder '{trimmed}'; {AUDIT_PASS_REPORT_GUIDANCE}"
        )));
    }
    let words = trimmed.split_whitespace().count();
    let bytes = trimmed.len();
    if words < AUDIT_PASS_MIN_WORDS || bytes < AUDIT_PASS_MIN_BYTES {
        return Some(Refusal::SupervisionRefused(format!(
            "audit pass report is too short ({words} words, {bytes} bytes; minimum is \
             {AUDIT_PASS_MIN_WORDS} words and {AUDIT_PASS_MIN_BYTES} bytes); \
             {AUDIT_PASS_REPORT_GUIDANCE}"
        )));
    }
    None
}

/// `supervision.verdict` records the archived path under `reports/`, not the
/// prose itself: `backlot verdict` copies the body there and stores the
/// reference. The body is guarded before it is appended; an inline report
/// (a hand-built event or a test) is still checked here.
fn audit_report_is_archive_reference(report: &str) -> bool {
    let path = report.trim();
    path.starts_with("reports/") && path.ends_with(".md") && !path.chars().any(char::is_whitespace)
}

/// Two role keys resolve to one terminal name when both are actors on
/// the same task — a recast reuses `bl-<studio>-<task>`. Any other
/// pairing produces different names.
fn shared_terminal(a: &str, b: &str) -> bool {
    actor_task(a).is_some() && actor_task(a) == actor_task(b)
}

/// Reject events on tasks that can no longer take them.
fn check_task_open(task: &crate::state::Task, allow_paused: bool) -> Result<(), Refusal> {
    if task.status.is_terminal() {
        return Err(Refusal::Terminal {
            task: task.id.clone(),
            status: task.status,
        });
    }
    if !allow_paused && task.status == TaskStatus::Paused {
        return Err(Refusal::Paused(task.id.clone()));
    }
    Ok(())
}

/// Validate a not-yet-written event against the reduced state.
/// Corrections past the rework cap are not refused: the review is
/// recorded and the task moves to `at_cap` for the producer.
///
/// The role gate (`roles::check`) runs first — who may record what
/// is keyed on `by.role` and answers "cannot do this" ahead of any
/// state check. It never runs on replay: an old log loads whatever
/// it holds.
pub fn validate(state: &StudioState, new: &NewEvent) -> Result<(), Refusal> {
    if !state.unknown_kinds.is_empty() {
        return Err(Refusal::NewerRecords(
            state.unknown_kinds.iter().cloned().collect(),
        ));
    }
    if let EventKind::Unknown { raw_kind } = &new.kind {
        return Err(Refusal::NewerRecords(vec![raw_kind.clone()]));
    }
    crate::roles::check(state, new)?;
    match &new.kind {
        EventKind::StudioCreated {
            compaction,
            park_after_s,
            check_timeout_s,
            readonly_roots,
            ..
        } => {
            if state.studio.is_some() {
                return Err(Refusal::StudioExists);
            }
            if !crate::cast::validate_check_timeout_s(*check_timeout_s) {
                return Err(Refusal::CastBadCheckTimeout {
                    seconds: check_timeout_s.unwrap_or(0),
                });
            }
            crate::cast::validate_readonly_roots(readonly_roots)?;
            crate::compaction::validate_map(compaction)?;
            if !crate::park::validate_park_after_s(*park_after_s) {
                return Err(Refusal::CastBadParkAfter {
                    seconds: *park_after_s,
                });
            }
            Ok(())
        }
        // A cast change after creation: the studio exists and is not
        // finished, and the cast file's runnable rules hold — the
        // effort, cline-model and profile rules and caps that still
        // seat the fixed roles. "Nothing changes" is the command's and
        // a card's proposal's to say (the settings event lands after
        // the recasts it carries, so the effective cast already holds
        // the moved identities by then).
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
            ..
        } => {
            if !crate::park::validate_park_after_s(*park_after_s) {
                return Err(Refusal::CastBadParkAfter {
                    seconds: *park_after_s,
                });
            }
            crate::cast::check_runnable(
                state,
                &crate::cast::CastSettings {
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
                    protected_paths: state
                        .studio
                        .as_ref()
                        .map(|s| s.protected_paths.clone())
                        .unwrap_or_default(),
                    evidence_budget_per_req: state
                        .studio
                        .as_ref()
                        .and_then(|s| s.evidence_budget_per_req),
                },
            )
        }
        EventKind::StudioConverted {
            workspace,
            name,
            path,
            source,
            base_sha,
            reason,
            card: _,
        } => {
            let cfg = require_studio(state)?;
            if state.finished.is_none() {
                return Err(Refusal::InvalidOutward(
                    "studio conversion requires a finished studio".into(),
                ));
            }
            if !finished_growth_calm(state) {
                return Err(Refusal::InvalidOutward(
                    "studio conversion requires every task terminal and no role live, held or restarting"
                        .into(),
                ));
            }
            if cfg.no_git {
                return Err(Refusal::InvalidOutward(
                    "studio conversion requires a git studio".into(),
                ));
            }
            if cfg.machine.is_some() {
                return Err(Refusal::InvalidOutward(
                    "studio conversion is not available on --machine studios".into(),
                ));
            }
            if !cfg.members.is_empty() {
                return Err(Refusal::InvalidOutward(
                    "only a single-repository studio can be converted".into(),
                ));
            }
            if !cfg.checks.is_empty() {
                return Err(Refusal::InvalidOutward(
                    "[[checks]] need a single git repository — remove them before converting"
                        .into(),
                ));
            }
            if !valid_member_name(name) {
                return Err(Refusal::InvalidOutward(format!("bad member name '{name}'")));
            }
            if workspace.trim().is_empty()
                || source.trim().is_empty()
                || base_sha.trim().is_empty()
                || reason.trim().is_empty()
            {
                return Err(Refusal::InvalidOutward(
                    "studio.converted requires workspace, source, base_sha and reason".into(),
                ));
            }
            let want = format!("{}/{}", workspace.trim_end_matches('/'), name);
            if path != &want {
                return Err(Refusal::InvalidOutward(
                    "studio.converted path must be the named member directly inside workspace"
                        .into(),
                ));
            }
            Ok(())
        }
        EventKind::StudioMemberAdded {
            name,
            path,
            source,
            git_ref: _,
            base_sha,
            new_repo,
            push_remotes,
            reason,
            card: _,
        } => {
            let cfg = require_studio(state)?;
            if state.finished.is_some() && !finished_growth_calm(state) {
                return Err(Refusal::AlreadyFinished);
            }
            if cfg.no_git {
                return Err(Refusal::InvalidOutward(
                    "studio member add requires a git workspace; a no-git studio has no member repositories".into(),
                ));
            }
            if cfg.machine.is_some() {
                return Err(Refusal::InvalidOutward(
                    "studio member add is not available on --machine studios".into(),
                ));
            }
            if cfg.members.is_empty() {
                return Err(Refusal::InvalidOutward(format!(
                    "studio '{}' is bound to a single repository; to grow repositories over time, create it with `backlot studio new --member <path>`",
                    state_name(state)
                )));
            }
            if !cfg.checks.is_empty() {
                return Err(Refusal::InvalidOutward(
                    "[[checks]] need a single git repository — a workspace or no-git studio cannot run them".into(),
                ));
            }
            if !valid_member_name(name) {
                return Err(Refusal::InvalidOutward(format!("bad member name '{name}'")));
            }
            if path.trim().is_empty() || base_sha.trim().is_empty() || reason.trim().is_empty() {
                return Err(Refusal::InvalidOutward(
                    "studio.member_added requires path, base_sha and reason".into(),
                ));
            }
            if (*new_repo && source.is_some()) || (!*new_repo && source.is_none()) {
                return Err(Refusal::InvalidOutward(
                    "studio.member_added source must be present exactly for --member".into(),
                ));
            }
            let duplicate = cfg.members.iter().any(|m| {
                m == path
                    || std::path::Path::new(m)
                        .file_name()
                        .is_some_and(|leaf| leaf == std::ffi::OsStr::new(name))
            });
            if duplicate {
                return Err(Refusal::InvalidOutward(format!(
                    "duplicate studio member '{name}'"
                )));
            }
            if push_remotes
                .iter()
                .any(|r| r.repo.as_deref() != Some(path.as_str()))
            {
                return Err(Refusal::InvalidOutward(
                    "studio.member_added push remotes must be scoped to the added member path"
                        .into(),
                ));
            }
            Ok(())
        }
        EventKind::RoleStarted { .. }
        | EventKind::RoleLost { .. }
        | EventKind::RoleResumed { .. }
        | EventKind::RoleClosed { .. }
        | EventKind::ReportSent { .. }
        | EventKind::AttentionRaised { .. }
        | EventKind::OutwardCompleted { .. } => {
            require_studio(state)?;
            Ok(())
        }
        EventKind::RoleRefused { hosts, .. } => {
            require_studio(state)?;
            if hosts.iter().any(|h| !valid_normalized_host(h)) {
                return Err(Refusal::InvalidOutward(
                    "role.refused requires valid normalized remote hosts".into(),
                ));
            }
            Ok(())
        }
        EventKind::MessageQueued {
            to,
            purpose,
            for_role,
            ..
        } if for_role.is_some()
            || (new.by.role == "stage" && purpose.as_deref() == Some("consult")) =>
        {
            require_studio(state)?;
            let Some(target) = for_role.as_deref() else {
                return Err(Refusal::InvalidOutward(
                    "a stage consult requires `for` naming the role".into(),
                ));
            };
            if new.by.role != "stage"
                || to != "supervisor"
                || purpose.as_deref() != Some("consult")
                || target.trim().is_empty()
                || matches!(target, "stage" | "supervisor" | "user" | "hollywood")
            {
                return Err(Refusal::InvalidOutward(
                    "`for` may only name a studio role on a stage consult to supervisor".into(),
                ));
            }
            Ok(())
        }
        // A plain `tell` wakes a closed fixed role (the wanted set
        // reads it), but an actor whose task is already terminal is
        // never woken: the message would sit undelivered forever.
        EventKind::MessageQueued {
            to,
            purpose: None,
            source_seq: None,
            ..
        } => {
            require_studio(state)?;
            if let Some(task_id) = actor_task(to)
                && let Some(t) = state.tasks.get(task_id)
                && t.status.is_terminal()
            {
                return Err(Refusal::TellToClosedActor {
                    role: to.clone(),
                    task: task_id.to_string(),
                    status: t.status,
                });
            }
            Ok(())
        }
        EventKind::MessageQueued {
            to,
            purpose: Some(purpose),
            source_seq,
            prompt,
            ..
        } if purpose == "ask" => {
            require_studio(state)?;
            if to != "user" || source_seq.is_some() {
                return Err(Refusal::InvalidOutward(
                    "an ask-purpose message is an explicit question to the user".into(),
                ));
            }
            if let Some(link) = prompt {
                check_prompt_advice(state, &new.by.role, link)?;
            }
            Ok(())
        }
        EventKind::MessageQueued {
            prompt: Some(_), ..
        } => {
            require_studio(state)?;
            Err(Refusal::InvalidOutward(
                "prompt advice rides on an ask-purpose message to the user".into(),
            ))
        }
        EventKind::MessageQueued {
            purpose: Some(purpose),
            ..
        } if purpose == "dispatch" => {
            let studio = require_studio(state)?;
            require_not_halted(state)?;
            crate::design_validate::require_signed(studio, state)?;
            Ok(())
        }
        EventKind::MessageQueued {
            to,
            file,
            purpose: Some(purpose),
            ..
        } if purpose == "decision" => {
            require_studio(state)?;
            if file.as_deref().is_none_or(|f| f.trim().is_empty()) {
                return Err(Refusal::InvalidDecision(
                    "a decision message requires a file".into(),
                ));
            }
            if let Some(task_id) = actor_task(to)
                && let Some(t) = state.tasks.get(task_id)
                && t.status.is_terminal()
            {
                return Err(Refusal::TellToClosedActor {
                    role: to.clone(),
                    task: task_id.to_string(),
                    status: t.status,
                });
            }
            Ok(())
        }
        EventKind::MessageQueued {
            to,
            file,
            purpose: Some(purpose),
            source_seq,
            ..
        } if purpose == "repo_note" => {
            require_studio(state)?;
            if to != "producer"
                || source_seq.is_some()
                || file.as_deref().is_none_or(|f| f.trim().is_empty())
            {
                return Err(Refusal::InvalidOutward(
                    "a repo_note message targets producer with a payload file".into(),
                ));
            }
            Ok(())
        }
        EventKind::MessageQueued {
            to,
            purpose: Some(purpose),
            source_seq,
            ..
        } if purpose == "coach" => crate::coach::validate_coach(state, to, *source_seq),
        EventKind::MessageQueued {
            to,
            file,
            purpose: Some(purpose),
            source_seq,
            ..
        } if purpose == "house_rules" => {
            require_studio(state)?;
            if to == "user"
                || source_seq.is_some()
                || file.as_deref().is_none_or(|f| f.trim().is_empty())
            {
                return Err(Refusal::InvalidOutward(
                    "a house_rules message targets a studio role with a payload file and no source_seq".into(),
                ));
            }
            Ok(())
        }
        EventKind::MessageQueued { .. } => {
            require_studio(state)?;
            Ok(())
        }
        EventKind::OutwardRequested { argv, hosts, .. } => {
            require_studio(state)?;
            if hosts.is_empty() && argv.is_empty() {
                return Err(Refusal::InvalidOutward(
                    "outward.requested requires a non-empty command".into(),
                ));
            }
            if hosts.iter().any(|h| !valid_normalized_host(h)) {
                return Err(Refusal::InvalidOutward(
                    "outward.requested requires valid normalized remote hosts".into(),
                ));
            }
            Ok(())
        }
        EventKind::RoleProgress { task, text, .. } => {
            require_studio(state)?;
            if let Err(msg) = crate::progress::valid_progress_text(text) {
                return Err(Refusal::BadProgress(msg.into()));
            }
            if let Some(t) = task {
                require_task(state, t)?;
            }
            Ok(())
        }
        // `role.session` lands on a role the log already knows —
        // the stage only looks up live roles it started.
        EventKind::RoleSession { role, .. } => {
            require_studio(state)?;
            if state.roles.contains_key(role) {
                Ok(())
            } else {
                Err(Refusal::NoRole(role.clone()))
            }
        }
        // `stage.answered` is the same: the stage only answers the
        // dialogs of roles it started, so the role must exist.
        EventKind::StageAnswered { role, .. } => {
            require_studio(state)?;
            if state.roles.contains_key(role) {
                Ok(())
            } else {
                Err(Refusal::NoRole(role.clone()))
            }
        }
        // `ask.answered`/`ask.acknowledged` close one open explicit
        // `tell user --ask` from `role`.
        EventKind::AskAnswered { role, target } | EventKind::AskAcknowledged { role, target } => {
            require_studio(state)?;
            match state.targets.get(target) {
                Some(SeqTarget::Message(idx)) => {
                    let m = &state.messages[*idx];
                    if m.from != *role
                        || m.to != "user"
                        || m.dropped
                        || m.purpose.as_deref() != Some("ask")
                        || m.source_seq.is_some()
                    {
                        return Err(Refusal::NoAsk {
                            role: role.clone(),
                            target: *target,
                        });
                    }
                    if crate::summary_build::is_ask_answered(state, role, m.seq) {
                        return Err(Refusal::AskAnswered(*target));
                    }
                    Ok(())
                }
                _ => Err(Refusal::NoAsk {
                    role: role.clone(),
                    target: *target,
                }),
            }
        }
        // Reopening takes a closed person with a session to resume —
        // and a free terminal name: a recast reuses `bl-<studio>-<task>`,
        // so a live sibling actor on the same task blocks it.
        EventKind::RoleReopen { role } => {
            require_studio(state)?;
            let r = state
                .roles
                .get(role)
                .ok_or_else(|| Refusal::NoRole(role.clone()))?;
            if r.lifecycle() != RoleLifecycle::Closed {
                let state = if r.live { "live" } else { "lost" };
                return Err(Refusal::RoleNotClosed {
                    role: role.clone(),
                    state,
                });
            }
            if r.session_id.is_none() {
                return Err(Refusal::RoleNoSession(role.clone()));
            }
            if r.held {
                return Err(Refusal::RoleHeld(role.clone()));
            }
            let taken = state
                .roles
                .iter()
                .find(|(k, v)| k.as_str() != role && v.live && shared_terminal(role, k));
            match taken {
                Some((other, _)) => Err(Refusal::RoleTerminalTaken {
                    role: role.clone(),
                    other: other.clone(),
                }),
                None => Ok(()),
            }
        }
        EventKind::RoleRelease { role } => {
            require_studio(state)?;
            let r = state
                .roles
                .get(role)
                .ok_or_else(|| Refusal::NoRole(role.clone()))?;
            // `close` on a held person is the release that stops
            // wanting it — for any role, fixed seat included.
            if r.held {
                return Ok(());
            }
            // The three fixed seats stay live for the studio's whole
            // run: the stage wants them again the tick after a close,
            // so a close cannot stick. Restart one, or finish the
            // studio (L1).
            if crate::roles::is_fixed(role.as_str()) {
                return Err(Refusal::FixedSeat(role.clone()));
            }
            // An actor that is not held has nothing to release: it
            // closes when its task does. Never "held" jargon.
            Err(Refusal::RoleNotHeld(role.clone()))
        }
        // A restart is for a role the studio still runs or one whose
        // terminal got stuck: a live or lost person, never a finished
        // studio — and a closed person comes back with `reopen`.
        EventKind::RoleRestart { role, .. } => {
            require_studio(state)?;
            if state.finished.is_some() {
                return Err(Refusal::RestartFinished);
            }
            let r = state
                .roles
                .get(role)
                .ok_or_else(|| Refusal::NoRole(role.clone()))?;
            if r.lifecycle() == RoleLifecycle::Closed {
                return Err(Refusal::RestartClosed(role.clone()));
            }
            Ok(())
        }
        // Recasting a fixed role carries the cast file's identity rules
        // and the studio's seat check — the same rule the CLI and a
        // card's proposal run.
        EventKind::RoleRecast { role, actor, .. } => crate::recast::check(state, role, actor),
        // `message.delivered` marks a queued message — or a report
        // sent to a role — as handed to its terminal.
        EventKind::MessageDelivered { target } => {
            require_studio(state)?;
            let done = match state.targets.get(target) {
                Some(SeqTarget::Message(idx)) => Some(state.messages[*idx].delivered),
                Some(SeqTarget::Report(idx)) => Some(state.reports[*idx].delivered),
                _ => None,
            };
            match done {
                Some(true) => Err(Refusal::MessageDone(*target)),
                Some(false) => Ok(()),
                None => Err(Refusal::NoMessage(*target)),
            }
        }
        // `message.dropped` marks a still-queued message skipped at
        // send time — the target must be an open `message.queued`;
        // a report is never dropped.
        EventKind::MessageDropped { target, .. } => {
            require_studio(state)?;
            match state.targets.get(target) {
                Some(SeqTarget::Message(idx)) => {
                    let m = &state.messages[*idx];
                    if m.delivered {
                        Err(Refusal::MessageDone(*target))
                    } else if m.dropped {
                        Err(Refusal::MessageDropped(*target))
                    } else {
                        Ok(())
                    }
                }
                _ => Err(Refusal::NoMessage(*target)),
            }
        }
        EventKind::AttentionEscalated { target, .. } => {
            require_studio(state)?;
            match state.targets.get(target) {
                Some(SeqTarget::Attention(idx)) if state.attention[*idx].open => Ok(()),
                _ => Err(Refusal::NoAttention(*target)),
            }
        }
        EventKind::AttentionCleared { target, .. } => {
            require_studio(state)?;
            match state.targets.get(target) {
                Some(SeqTarget::Attention(idx)) => {
                    if state.attention[*idx].open {
                        Ok(())
                    } else {
                        Err(Refusal::AttentionDone(*target))
                    }
                }
                _ => Err(Refusal::NoAttention(*target)),
            }
        }
        EventKind::PermitGranted {
            id,
            scope,
            role,
            permit_kind,
            rule,
            outward,
            ..
        } => {
            require_studio(state)?;
            if id.trim().is_empty() || rule.trim().is_empty() {
                return Err(Refusal::InvalidPermit(
                    "a permit needs a non-empty id and rule".into(),
                ));
            }
            if state.permits.contains_key(id) {
                return Err(Refusal::InvalidPermit(format!(
                    "permit '{id}' already exists"
                )));
            }
            if *permit_kind == crate::event::PermitKind::Remote {
                if *scope == crate::event::PermitScope::Studio {
                    return Err(Refusal::InvalidPermit(
                        "a remote permit can be remembered only for its role".into(),
                    ));
                }
                if !*outward {
                    return Err(Refusal::InvalidPermit(
                        "a remote permit must be outward".into(),
                    ));
                }
                if !valid_normalized_host(rule) {
                    return Err(Refusal::InvalidPermit(
                        "a remote permit requires a valid normalized host".into(),
                    ));
                }
            }
            if *permit_kind == crate::event::PermitKind::Path {
                let path = std::path::Path::new(rule);
                if *scope == crate::event::PermitScope::Studio {
                    return Err(Refusal::InvalidPermit(
                        "a path permit can be remembered only for its role".into(),
                    ));
                }
                if *outward
                    || !path.is_absolute()
                    || path == std::path::Path::new("/")
                    || path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(Refusal::InvalidPermit(
                        "a path permit needs one absolute path below the root".into(),
                    ));
                }
            }
            match (scope, role) {
                (crate::event::PermitScope::Role, Some(r)) if !r.is_empty() => {}
                (crate::event::PermitScope::Studio, None) if !outward => {}
                (crate::event::PermitScope::Studio, None) => {
                    return Err(Refusal::InvalidPermit(
                        "an outward permit can be remembered only for its role".into(),
                    ));
                }
                _ => {
                    return Err(Refusal::InvalidPermit(
                        "role scope needs a role key; studio scope takes none".into(),
                    ));
                }
            }
            Ok(())
        }
        EventKind::PermitConstraints {
            id,
            max_uses,
            retry_after_fix,
            evidence_run,
            initial_uses,
        } => {
            require_studio(state)?;
            let Some(p) = state.permits.get(id) else {
                return Err(Refusal::InvalidPermit(format!("no active permit '{id}'")));
            };
            if *max_uses == Some(0) {
                return Err(Refusal::InvalidPermit(
                    "permit max_uses must be at least 1".into(),
                ));
            }
            if let Some(m) = *max_uses
                && *initial_uses > m
            {
                return Err(Refusal::InvalidPermit(
                    "permit initial_uses cannot exceed max_uses".into(),
                ));
            }
            if *retry_after_fix {
                if *max_uses != Some(2) {
                    return Err(Refusal::InvalidPermit(
                        "retry_after_fix requires max_uses == 2".into(),
                    ));
                }
                if p.kind != crate::event::PermitKind::Shell {
                    return Err(Refusal::InvalidPermit(
                        "retry_after_fix applies only to shell permits".into(),
                    ));
                }
                if p.scope != crate::event::PermitScope::Role {
                    return Err(Refusal::InvalidPermit(
                        "retry_after_fix requires role scope".into(),
                    ));
                }
            }
            if *evidence_run && p.kind != crate::event::PermitKind::Shell {
                return Err(Refusal::InvalidPermit(
                    "evidence_run applies only to shell permits".into(),
                ));
            }
            Ok(())
        }
        EventKind::PermitRevoked { id, .. } => {
            require_studio(state)?;
            if state.permits.contains_key(id) {
                Ok(())
            } else {
                Err(Refusal::InvalidPermit(format!("no active permit '{id}'")))
            }
        }
        EventKind::PermitUsed { grants, role } => {
            require_studio(state)?;
            if new.by.role != "stage" {
                return Err(Refusal::RoleBound {
                    role: new.by.role.clone(),
                    who: "stage",
                });
            }
            if !state.roles.contains_key(role) {
                return Err(Refusal::InvalidPermit("a permit use names no role".into()));
            }
            for id in grants {
                let Some(p) = state.permits.get(id) else {
                    return Err(Refusal::InvalidPermit(
                        "a permit use names a missing grant".into(),
                    ));
                };
                if p.is_exhausted() {
                    return Err(Refusal::InvalidPermit(format!(
                        "permit '{id}' has no uses remaining"
                    )));
                }
            }
            Ok(())
        }
        // An approval answers an open `permission prompt` attention —
        // refusing without one keeps the stage from answering a prompt
        // nobody recorded a decision for. A flagged prompt (`BACKLOT_*`
        // or environment-clearing flags on the saved screen), or a
        // prompt on a role that is not an actor, is the user's (D9):
        // the director may not record its answer.
        EventKind::RoleApproval { role, .. } => {
            require_studio(state)?;
            let Some(attn) = state
                .open_attention()
                .find(|a| a.role == *role && a.reason == PERMISSION_PROMPT)
            else {
                return Err(Refusal::NoPermissionPrompt(role.clone()));
            };
            if new.by.role == "director" && user_owned(attn) {
                return Err(Refusal::PromptForUser {
                    role: role.clone(),
                    why: user_owned_why(attn),
                });
            }
            Ok(())
        }
        EventKind::StudioParked { .. } => {
            require_studio(state)?;
            if state.finished.is_some() {
                return Err(Refusal::AlreadyFinished);
            }
            if state.parked.is_some() {
                return Err(Refusal::AlreadyParked);
            }
            if let Some(blocker) = crate::park::ledger_blockers(state).first() {
                return Err(Refusal::ParkBlocked(blocker.detail.clone()));
            }
            Ok(())
        }
        EventKind::StudioUnparked { .. } => {
            require_studio(state)?;
            if state.parked.is_none() {
                return Err(Refusal::NotParked);
            }
            Ok(())
        }
        EventKind::ArtifactFrozen {
            id,
            sha256,
            file,
            source_task,
            ..
        } => {
            require_studio(state)?;
            if id.trim().is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(Refusal::InvalidArtifact(format!(
                    "artifact id '{id}' must be non-empty ASCII slug"
                )));
            }
            if state.artifacts.contains_key(id) {
                return Err(Refusal::InvalidArtifact(format!(
                    "artifact '{id}' is already frozen"
                )));
            }
            if sha256.len() != 64
                || !sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Refusal::InvalidArtifact(format!(
                    "artifact '{id}' sha256 must be 64 lowercase hex characters"
                )));
            }
            if !file.starts_with("artifacts/")
                || file.contains("..")
                || file.contains('\\')
                || file.len() <= "artifacts/".len()
            {
                return Err(Refusal::InvalidArtifact(format!(
                    "artifact '{id}' file '{file}' must live under artifacts/"
                )));
            }
            if let Some(t) = source_task
                && !state.tasks.contains_key(t)
            {
                return Err(Refusal::NoTask(t.clone()));
            }
            Ok(())
        }
        EventKind::StudioPolicy {
            protected_paths,
            evidence_budget_per_req,
        } => {
            require_studio(state)?;
            crate::protected_paths::validate_protected_paths(protected_paths)?;
            if *evidence_budget_per_req == Some(0) {
                return Err(Refusal::InvalidOutward(
                    "evidence_budget_per_req must be >= 1 when set".into(),
                ));
            }
            Ok(())
        }
        EventKind::TaskPolicy {
            task,
            protect_paths,
            preflight_check,
            required_artifacts,
            ..
        } => {
            let cfg = require_studio(state)?;
            require_task(state, task)?;
            crate::protected_paths::validate_protected_paths(protect_paths)?;
            if let Some(check_name) = preflight_check {
                if check_name.trim().is_empty() || !cfg.checks.iter().any(|c| c.name == *check_name)
                {
                    return Err(Refusal::UnknownCheck {
                        name: check_name.clone(),
                    });
                }
            }
            for art in required_artifacts {
                let exists = state.artifacts.contains_key(art)
                    || state
                        .artifacts
                        .values()
                        .any(|a| a.name.as_deref() == Some(art.as_str()));
                if !exists {
                    return Err(Refusal::InvalidArtifact(format!(
                        "required artifact '{art}' is not frozen in this studio"
                    )));
                }
            }
            Ok(())
        }
        EventKind::DeliveryEvidence {
            task,
            delivery,
            evidence_artifacts,
            ..
        } => {
            require_studio(state)?;
            let t = require_task(state, task)?;
            if !t.deliveries.iter().any(|d| d.n == *delivery) {
                return Err(Refusal::NoDelivery {
                    task: task.clone(),
                    delivery: *delivery,
                });
            }
            for id in evidence_artifacts {
                if !state.artifacts.contains_key(id) {
                    return Err(Refusal::InvalidArtifact(format!(
                        "delivery evidence artifact '{id}' is not frozen in this studio"
                    )));
                }
            }
            Ok(())
        }
        EventKind::EvidencePreflightPassed {
            task,
            check_name,
            head_commit,
            ..
        } => {
            let cfg = require_studio(state)?;
            require_task(state, task)?;
            if check_name.trim().is_empty() || !cfg.checks.iter().any(|c| c.name == *check_name) {
                return Err(Refusal::UnknownCheck {
                    name: check_name.clone(),
                });
            }
            if head_commit.len() < 7 || !head_commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Refusal::EvidencePreflightRequired(format!(
                    "invalid preflight head_commit '{head_commit}'"
                )));
            }
            Ok(())
        }
        EventKind::EvidenceRunRecorded {
            task,
            requirement_version,
            run_id,
            attempt,
            head_commit,
            artifact_id,
            ..
        } => {
            let cfg = require_studio(state)?;
            let t = require_task(state, task)?;
            if run_id.trim().is_empty() {
                return Err(Refusal::InvalidOutward(
                    "evidence run_id must not be empty".into(),
                ));
            }
            if *attempt == 0 {
                return Err(Refusal::InvalidOutward(
                    "evidence run attempt must be >= 1".into(),
                ));
            }
            if head_commit.len() < 7 || !head_commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Refusal::InvalidOutward(format!(
                    "invalid evidence head_commit '{head_commit}'"
                )));
            }
            if let Some(art_id) = artifact_id
                && !state.artifacts.contains_key(art_id)
            {
                return Err(Refusal::InvalidArtifact(format!(
                    "evidence run artifact '{art_id}' is not frozen in this studio"
                )));
            }
            if let Some(budget) = cfg.evidence_budget_per_req {
                let used = state.evidence_runs_used(*requirement_version);
                if used >= budget {
                    return Err(Refusal::EvidenceBudgetExhausted {
                        requirement_version: *requirement_version,
                        used,
                        budget,
                    });
                }
            }
            if let Some(check_name) = t.preflight_check.as_deref()
                && !state.has_preflight_for_head(task, check_name, head_commit)
            {
                return Err(Refusal::EvidencePreflightRequired(format!(
                    "task '{task}' requires clean HEAD-pinned preflight '{check_name}' at commit {head_commit} before recording an evidence run"
                )));
            }
            Ok(())
        }
        EventKind::StudioFinished { .. } => {
            require_studio(state)?;
            if state.finished.is_some() {
                return Err(Refusal::AlreadyFinished);
            }
            // `--force` on the command line records a finish over an
            // empty studio; the guard is the CLI's, and an accidental
            // finish of a just-made studio is what it is for (L5).
            let mut open: Vec<String> = state
                .tasks
                .values()
                .filter(|t| !t.status.is_terminal())
                .map(|t| t.id.clone())
                .collect();
            open.sort();
            if open.is_empty() {
                Ok(())
            } else {
                Err(Refusal::UnfinishedTasks(open))
            }
        }
        EventKind::StudioReopened { .. } => {
            require_studio(state)?;
            if state.finished.is_none() {
                return Err(Refusal::NotFinished);
            }
            Ok(())
        }
        EventKind::StudioDeleted { .. } => {
            require_studio(state)?;
            if state.finished.is_none() {
                return Err(Refusal::NotFinished);
            }
            Ok(())
        }
        EventKind::DesignOpened { .. }
        | EventKind::DesignEntry { .. }
        | EventKind::DesignSigned { .. } => {
            require_studio(state)?;
            crate::design_validate::validate_design(state, new)
        }
        EventKind::ReqVersion { version, .. } => {
            require_studio(state)?;
            let expected = state.requirement_version + 1;
            if *version != expected {
                return Err(Refusal::BadReqVersion {
                    expected,
                    got: *version,
                });
            }
            Ok(())
        }
        EventKind::PlanPublished {
            requirement_version,
            ..
        } => {
            let studio = require_studio(state)?;
            crate::design_validate::require_signed(studio, state)?;
            if *requirement_version == 0 || *requirement_version > state.requirement_version {
                return Err(Refusal::UnknownReqVersion(*requirement_version));
            }
            Ok(())
        }
        EventKind::TaskCreated {
            task,
            requirement_version,
            dependencies,
            follow_up_for,
            ..
        } => {
            let studio = require_studio(state)?;
            // Stage-spawned auto follow-ups pin to their accepted parent task's
            // requirement version (already signed when the parent ran) and must
            // not deadlock when a newer requirement version is unsigned.
            let version_signed = state.design.as_ref().is_some_and(|d| {
                d.version == *requirement_version && d.phase == crate::design::DesignPhase::Signed
            }) || state
                .design_history
                .get(requirement_version)
                .is_some_and(|d| d.phase == crate::design::DesignPhase::Signed);
            let parent_matches = follow_up_for.as_deref().is_some_and(|parent_id| {
                state
                    .tasks
                    .get(parent_id)
                    .is_some_and(|parent| parent.requirement_version == *requirement_version)
            });
            let exempt_auto_followup = new.by.role == "stage"
                && follow_up_for.is_some()
                && (version_signed || parent_matches);
            if !exempt_auto_followup {
                crate::design_validate::require_signed(studio, state)?;
            }
            if state.tasks.contains_key(task) {
                return Err(Refusal::TaskExists(task.clone()));
            }
            // R14: an experimental studio may dispatch a task straight
            // at the exploration — `requirement_version` 0 pins it to
            // no formal spec. A standard studio keeps requiring one.
            let no_spec_ok =
                *requirement_version == 0 && studio.mode == crate::event::StudioMode::Experimental;
            if (*requirement_version == 0 && !no_spec_ok)
                || *requirement_version > state.requirement_version
            {
                return Err(Refusal::UnknownReqVersion(*requirement_version));
            }
            for dep in dependencies {
                let Some(dep_task) = state.tasks.get(dep) else {
                    return Err(Refusal::UnknownDependency {
                        task: task.clone(),
                        dep: dep.clone(),
                    });
                };
                if dep_task.is_readonly_or_audit() {
                    return Err(Refusal::AuditIntegrationRefused {
                        task: dep.clone(),
                        why: "audit/readonly tasks have no code to integrate as dependencies",
                    });
                }
            }
            Ok(())
        }
        EventKind::TaskTier { task, .. } => {
            require_studio(state)?;
            let t = require_task(state, task)?;
            if t.status.is_terminal() {
                return Err(Refusal::Terminal {
                    task: task.clone(),
                    status: t.status,
                });
            }
            if !t.casts.is_empty() {
                return Err(Refusal::TierLocked { task: task.clone() });
            }
            Ok(())
        }
        EventKind::TaskCast {
            task,
            candidate,
            actor,
            reason,
            tier_override,
            ..
        } => {
            let studio = require_studio(state)?;
            require_not_halted(state)?;
            crate::design_validate::require_signed(studio, state)?;
            let t = require_task(state, task)?;
            check_task_open(t, false)?;
            // Dependencies hold the cast (S9e): the actor's work area
            // is cut from the integration tip, so a task may not
            // start while work it depends on is still open.
            let open = t.open_dependencies(state);
            if !open.is_empty() {
                return Err(Refusal::DependencyOpen {
                    task: task.clone(),
                    deps: open.iter().map(|d| d.to_string()).collect(),
                });
            }
            if *tier_override && reason.trim().is_empty() {
                return Err(Refusal::TierOverrideReasonEmpty { task: task.clone() });
            }
            if candidate == "supervisor" {
                let Some(sup) = &studio.roles.supervisor else {
                    return Err(Refusal::UnknownCandidate(candidate.clone()));
                };
                if t.task_kind != "audit" || actor.permission_profile != "readonly" {
                    return Err(Refusal::SupervisionRefused(
                        "candidate 'supervisor' requires an audit task with --readonly".into(),
                    ));
                }
                let current = state.fixed_identity("supervisor").unwrap_or(sup.actor());
                if !crate::supervise::matches_supervisor_readonly(current, actor) {
                    return Err(Refusal::CandidateMismatch {
                        candidate: candidate.clone(),
                    });
                }
                Ok(())
            } else {
                let found = studio.candidates.iter().find(|c| c.name == *candidate);
                match found {
                    None => Err(Refusal::UnknownCandidate(candidate.clone())),
                    Some(c) if !matches_cast(c, actor) => Err(Refusal::CandidateMismatch {
                        candidate: candidate.clone(),
                    }),
                    Some(c) => {
                        if t.task_kind == "audit" && actor.permission_profile != "readonly" {
                            return Err(Refusal::AuditRequiresReadonly { task: task.clone() });
                        }
                        if c.tier == Some(Tier::Support)
                            && t.tier == Some(Tier::Lead)
                            && !tier_override
                        {
                            return Err(Refusal::TierMismatch {
                                task: task.clone(),
                                candidate: candidate.clone(),
                            });
                        }
                        Ok(())
                    }
                }
            }
        }
        // Priority only orders people in the panel: any recorded
        // task takes it, open or closed.
        EventKind::TaskPriority { task, .. } => {
            require_studio(state)?;
            require_task(state, task)?;
            Ok(())
        }
        EventKind::TaskDelivered {
            task,
            delivery,
            commits,
            requirement_version,
            ..
        } => {
            require_studio(state)?;
            let t = require_task(state, task)?;
            if t.audit_for.is_some() {
                return Err(Refusal::SupervisionRefused(format!(
                    "supervision audit '{task}' closes via `backlot verdict`, not `deliver`"
                )));
            }
            if t.status != TaskStatus::Running {
                return Err(Refusal::NotRunning {
                    task: task.clone(),
                    status: t.status,
                });
            }
            if t.is_readonly_or_audit() && !commits.is_empty() {
                return Err(Refusal::ReadonlyDeliveryHasCommits { task: task.clone() });
            }
            let expected = t.deliveries.len() as u32 + 1;
            if *delivery != expected {
                return Err(Refusal::BadDeliveryNumber {
                    task: task.clone(),
                    expected,
                    got: *delivery,
                });
            }
            if *requirement_version != t.requirement_version {
                return Err(Refusal::ReqPinMismatch {
                    task: task.clone(),
                    pinned: t.requirement_version,
                    got: *requirement_version,
                });
            }
            Ok(())
        }
        // `task.checked` answers for a delivery that exists, on a
        // check the cast declared, once — and may land after the
        // task moved on: a check already running finishes and is
        // recorded whatever the task's status now is.
        EventKind::TaskChecked {
            task,
            delivery,
            name,
            ..
        } => {
            let studio = require_studio(state)?;
            let t = require_task(state, task)?;
            if !t.deliveries.iter().any(|d| d.n == *delivery) {
                return Err(Refusal::NoDelivery {
                    task: task.clone(),
                    delivery: *delivery,
                });
            }
            if !studio.checks.iter().any(|c| c.name == *name) {
                return Err(Refusal::UnknownCheck { name: name.clone() });
            }
            if t.checked
                .iter()
                .any(|c| c.delivery == *delivery && c.name == *name)
            {
                return Err(Refusal::CheckDone {
                    task: task.clone(),
                    delivery: *delivery,
                    name: name.clone(),
                });
            }
            Ok(())
        }
        // An accepting verdict answers to the stage's checks: while
        // a declared check has no record only the user may accept
        // ahead of it, and over a recorded failure the conclusion
        // must name every failing check. Other verdicts are free.
        EventKind::TaskReviewed {
            task,
            delivery,
            verdict,
            conclusion,
            findings,
            upstream_changes,
            follow_ups,
            supervised,
            ..
        } => {
            check_causes(findings)?;
            let studio = require_studio(state)?;
            let t = require_task(state, task)?;
            if t.is_readonly_or_audit() && !upstream_changes.is_empty() {
                return Err(Refusal::AuditIntegrationRefused {
                    task: task.clone(),
                    why: "audit/readonly tasks take no upstream integration changes",
                });
            }
            match t.status {
                TaskStatus::Delivered => {}
                // At the cap the producer resolves the task: accept
                // it (possibly with documented gaps) or partially
                // accept. More rework at the cap is refused.
                TaskStatus::AtCap => {
                    if !matches!(verdict, Verdict::Accepted | Verdict::PartiallyAccepted) {
                        return Err(Refusal::AtCapVerdict { task: task.clone() });
                    }
                }
                _ => {
                    return Err(Refusal::NotDelivered {
                        task: task.clone(),
                        status: t.status,
                    });
                }
            }
            let latest = t.deliveries.last().map(|d| d.n).unwrap_or(0);
            if *delivery != latest {
                return Err(Refusal::NotLatestDelivery {
                    task: task.clone(),
                    latest,
                    got: *delivery,
                });
            }
            check_acceptance(studio, t, *delivery, *verdict, conclusion, &new.by.role)?;
            let expected =
                crate::supervise::review_should_supervise(state, task, *delivery, *verdict);
            if *supervised != expected {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' review must record supervised={expected}, got {supervised}"
                )));
            }
            if !follow_ups.is_empty() {
                if *verdict != Verdict::Accepted {
                    return Err(Refusal::InvalidFollowUps(format!(
                        "follow-ups are only valid on an accepted verdict; record {:?} findings with --verdict changes-requested instead",
                        verdict
                    )));
                }
                crate::follow_up::validate(studio, t, *delivery, follow_ups)?;
            }
            Ok(())
        }
        // A finding may be recorded on any task that has that
        // delivery, including closed tasks; it never changes status.
        EventKind::TaskFinding {
            task,
            delivery,
            findings,
        } => {
            check_causes(findings)?;
            require_studio(state)?;
            let t = require_task(state, task)?;
            if !t.deliveries.iter().any(|d| d.n == *delivery) {
                return Err(Refusal::NoDelivery {
                    task: task.clone(),
                    delivery: *delivery,
                });
            }
            Ok(())
        }
        EventKind::TaskState {
            task,
            state: change,
            ..
        } => {
            require_studio(state)?;
            let t = require_task(state, task)?;
            match change {
                TaskStateChange::Abandoned => {
                    if t.status == TaskStatus::Abandoned {
                        Err(Refusal::Terminal {
                            task: task.clone(),
                            status: t.status,
                        })
                    } else {
                        Ok(())
                    }
                }
                TaskStateChange::Paused => {
                    check_task_open(t, true)?;
                    if t.status == TaskStatus::Paused {
                        Err(Refusal::BadPauseResume {
                            task: task.clone(),
                            state: "paused",
                            status: t.status,
                        })
                    } else {
                        Ok(())
                    }
                }
                TaskStateChange::Resumed => {
                    // A paused task returns to what it was doing; a
                    // blocked one goes back to running with the same
                    // actor — nothing is relaunched.
                    if matches!(t.status, TaskStatus::Paused | TaskStatus::Blocked) {
                        Ok(())
                    } else {
                        Err(Refusal::BadPauseResume {
                            task: task.clone(),
                            state: "resumed",
                            status: t.status,
                        })
                    }
                }
                TaskStateChange::TakenOver | TaskStateChange::Blocked => check_task_open(t, true),
            }
        }
        // A correction that leaves a review accepting over
        // unrecorded or unnamed failing checks is refused the same
        // way the review itself would be.
        EventKind::Correction { target, set, .. } => {
            let studio = require_studio(state)?;
            let Some(target_ref) = state.targets.get(target) else {
                return Err(Refusal::NoCorrectionTarget(*target));
            };
            for (key, value) in set {
                if !correction_keys(target_ref).contains(&key.as_str()) {
                    return Err(Refusal::BadCorrectionKey {
                        target: *target,
                        key: key.clone(),
                    });
                }
                if matches!(target_ref, SeqTarget::Studio)
                    && key == "repo"
                    && !studio.members.is_empty()
                {
                    return Err(Refusal::InvalidOutward(
                        "cannot correct repo on a workspace studio; correct the member path instead"
                            .into(),
                    ));
                }
                if !correction_value_ok(key, value) {
                    return Err(Refusal::BadCorrectionValue {
                        target: *target,
                        key: key.clone(),
                        value: value.clone(),
                    });
                }
            }
            if let SeqTarget::TaskReviewed { task, idx } = target_ref
                && let Some(t) = state.tasks.get(task)
                && let Some(r) = t.reviews.get(*idx)
            {
                let mut verdict = r.verdict;
                let mut conclusion = r.conclusion.clone();
                for (key, value) in set {
                    match key.as_str() {
                        "verdict" => verdict = parse_verdict(value).unwrap_or(verdict),
                        "conclusion" => conclusion = value.clone(),
                        _ => {}
                    }
                }
                return check_acceptance(studio, t, r.delivery, verdict, &conclusion, &new.by.role);
            }
            Ok(())
        }
        EventKind::StudioKindSet { reason, .. } => {
            require_studio(state)?;
            if reason.trim().is_empty() {
                return Err(Refusal::EmptyKindReason);
            }
            Ok(())
        }
        // The stage records the machine base once, on the first
        // `ensure`; only a machine studio has one, and the path is
        // absolute on that machine.
        EventKind::StudioWorker { path } => {
            let cfg = require_studio(state)?;
            if cfg.machine.is_none() {
                return Err(Refusal::WorkerOnHubStudio);
            }
            if !path.starts_with('/') {
                return Err(Refusal::WorkerPathNotAbsolute);
            }
            Ok(())
        }
        EventKind::StudioHalted { reason } => {
            require_studio(state)?;
            if state.finished.is_some() {
                return Err(Refusal::AlreadyFinished);
            }
            if state.halted.is_some() {
                return Err(Refusal::AlreadyHalted);
            }
            if reason.trim().is_empty() {
                return Err(Refusal::EmptyHaltReason);
            }
            Ok(())
        }
        EventKind::StudioResumed { .. } => {
            require_studio(state)?;
            if state.halted.is_none() {
                return Err(Refusal::NotHalted);
            }
            Ok(())
        }
        EventKind::StudioCoach { .. } => {
            require_studio(state)?;
            Ok(())
        }
        EventKind::TaskSupervised { task } => {
            require_studio(state)?;
            let t = require_task(state, task)?;
            if t.is_readonly_or_audit() {
                return Err(Refusal::SupervisionRefused(format!(
                    "audit/readonly task '{task}' cannot be supervised"
                )));
            }
            if t.status.is_terminal() || t.status == TaskStatus::PendingSupervision {
                return Err(Refusal::Terminal {
                    task: task.clone(),
                    status: t.status,
                });
            }
            Ok(())
        }
        EventKind::SupervisionStarted {
            task, audit_task, ..
        } => {
            require_studio(state)?;
            let bt = require_task(state, task)?;
            if bt.status != TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' is not pending supervision"
                )));
            }
            if bt
                .pending_supervision
                .as_ref()
                .and_then(|p| p.audit_task.as_ref())
                .is_some()
            {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' already has an active audit task"
                )));
            }
            let at = require_task(state, audit_task)?;
            if at.task_kind != "audit" {
                return Err(Refusal::SupervisionRefused(format!(
                    "supervision task '{audit_task}' must have kind 'audit'"
                )));
            }
            Ok(())
        }
        EventKind::SupervisionRetry {
            task, audit_task, ..
        } => {
            require_studio(state)?;
            let bt = require_task(state, task)?;
            if bt.status != TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' is not pending supervision"
                )));
            }
            if bt
                .pending_supervision
                .as_ref()
                .and_then(|p| p.audit_task.as_deref())
                != Some(audit_task.as_str())
            {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' is not currently audited by '{audit_task}'"
                )));
            }
            Ok(())
        }
        EventKind::SupervisionVerdict {
            task,
            verdict,
            report,
            findings,
            follow_ups,
            ..
        } => {
            check_causes(findings)?;
            let studio = require_studio(state)?;
            let at = require_task(state, task)?;
            let Some(target) = at.audit_for.as_ref() else {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' is not a supervision audit"
                )));
            };
            if at.status != TaskStatus::Running {
                return Err(Refusal::NotRunning {
                    task: task.clone(),
                    status: at.status,
                });
            }
            let bt = require_task(state, &target.task)?;
            if bt.status != TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{}' is not pending supervision (status: {})",
                    target.task,
                    crate::hollywood::status_str(bt.status)
                )));
            }
            if bt
                .pending_supervision
                .as_ref()
                .and_then(|p| p.audit_task.as_deref())
                != Some(task.as_str())
            {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{}' is not currently audited by '{task}'",
                    target.task
                )));
            }
            if report.trim().is_empty() {
                return Err(Refusal::SupervisionRefused(format!(
                    "audit verdict report is empty; {AUDIT_PASS_REPORT_GUIDANCE}"
                )));
            }
            if *verdict == crate::event::AuditVerdict::Pass
                && !audit_report_is_archive_reference(report)
                && let Some(refusal) = audit_pass_report_refusal(report)
            {
                return Err(refusal);
            }
            if *verdict == crate::event::AuditVerdict::ChangesRequested
                && !findings.iter().any(|f| f.has_valid_evidence())
            {
                return Err(Refusal::AuditVerdictNeedsEvidence { task: task.clone() });
            }
            if !follow_ups.is_empty() {
                if *verdict != crate::event::AuditVerdict::Pass {
                    return Err(Refusal::InvalidFollowUps(format!(
                        "follow-ups are only valid on a passing (pass) audit verdict; got {verdict}"
                    )));
                }
                crate::follow_up::validate(studio, bt, target.delivery, follow_ups)?;
            }
            Ok(())
        }
        EventKind::SupervisionSkipped { task, .. } => {
            require_studio(state)?;
            let bt = require_task(state, task)?;
            if bt.status != TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' is not pending supervision"
                )));
            }
            Ok(())
        }
        EventKind::TaskDisputed {
            task,
            delivery,
            audit_task,
            reason,
        } => {
            require_studio(state)?;
            let bt = require_task(state, task)?;
            if reason.trim().is_empty() {
                return Err(Refusal::SupervisionRefused(
                    "dispute requires a non-empty --reason".into(),
                ));
            }
            if bt.disputed_audits.contains(audit_task) {
                return Err(Refusal::SupervisionRefused(format!(
                    "audit '{audit_task}' for task '{task}' has already been disputed (once per audit)"
                )));
            }
            if bt.status.is_terminal() || bt.status == TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' cannot be disputed while {}",
                    crate::hollywood::status_str(bt.status)
                )));
            }
            let Some(out) = &bt.latest_supervision else {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' has no supervisor audit to dispute"
                )));
            };
            if out.audit_task != *audit_task
                || out.delivery != *delivery
                || out.verdict != crate::event::AuditVerdict::ChangesRequested
                || bt.deliveries.last().map(|d| d.n) != Some(*delivery)
            {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' latest delivery does not match a changes-requested audit"
                )));
            }
            Ok(())
        }
        EventKind::DisputeDecided {
            task,
            delivery,
            audit_task,
            ..
        } => {
            require_studio(state)?;
            let bt = require_task(state, task)?;
            if bt.status != TaskStatus::PendingSupervision {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' has no pending dispute"
                )));
            }
            let valid = bt.latest_supervision.as_ref().is_some_and(|o| {
                o.disputed
                    && o.dispute_decision.is_none()
                    && o.audit_task == *audit_task
                    && o.delivery == *delivery
            });
            if !valid {
                return Err(Refusal::SupervisionRefused(format!(
                    "task '{task}' has no open dispute for audit '{audit_task}'"
                )));
            }
            Ok(())
        }
        EventKind::StudioHeld { .. } | EventKind::StudioUnheld { .. } => {
            require_studio(state)?;
            if state.finished.is_some() {
                return Err(Refusal::AlreadyFinished);
            }
            Ok(())
        }
        EventKind::Unknown { raw_kind } => Err(Refusal::NewerRecords(vec![raw_kind.clone()])),
    }
}

fn require_not_halted(state: &StudioState) -> Result<(), Refusal> {
    if let Some(h) = &state.halted {
        return Err(Refusal::StudioHalted {
            by: h.by.clone(),
            reason: h.reason.clone(),
        });
    }
    Ok(())
}

fn matches_cast(cand: &crate::event::Candidate, actor: &crate::event::ActorIdentity) -> bool {
    let base = cand.actor();
    base == *actor
        || (actor.permission_profile == "readonly"
            && base.runner == actor.runner
            && base.runner_version == actor.runner_version
            && base.model == actor.model
            && base.effort == actor.effort)
}

/// The accepting-verdict rule `task.reviewed` and a review-targeting
/// `correct` share: while a declared check has no `task.checked`
/// record only `user` may accept ahead of it; over a recorded
/// failure or timeout the conclusion must name every failing check.
fn check_acceptance(
    studio: &crate::state::StudioConfig,
    t: &crate::state::Task,
    delivery: u32,
    verdict: Verdict,
    conclusion: &str,
    by: &str,
) -> Result<(), Refusal> {
    if !matches!(verdict, Verdict::Accepted | Verdict::PartiallyAccepted)
        || studio.checks.is_empty()
        || t.is_readonly_or_audit()
    {
        return Ok(());
    }
    let missing = t.checks_missing(delivery, &studio.checks);
    if !missing.is_empty() && by != "user" {
        return Err(Refusal::ChecksPending {
            task: t.id.clone(),
            checks: missing,
        });
    }
    let unnamed: Vec<String> = t
        .checks_failed(delivery, &studio.checks)
        .into_iter()
        .filter(|n| !names_check(conclusion, n))
        .collect();
    if !unnamed.is_empty() {
        return Err(Refusal::ChecksFailing {
            task: t.id.clone(),
            checks: unnamed,
        });
    }
    Ok(())
}

/// Whether `conclusion` names the check as a whole word — `unit`
/// bounded on both sides by a non-`[a-z0-9_-]` character, so
/// "community tests failed" does not name `unit`.
fn names_check(conclusion: &str, name: &str) -> bool {
    let name_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
    conclusion.match_indices(name).any(|(i, _)| {
        let before = conclusion[..i].chars().next_back();
        let after = conclusion[i + name.len()..].chars().next();
        before.is_none_or(|c| !name_char(c)) && after.is_none_or(|c| !name_char(c))
    })
}

/// Whether an open `permission prompt` is the user's to answer:
/// the stage flagged the saved screen (`needs_user`), or the prompt
/// sits on a role that is not an actor — D9 delegates only an
/// actor's prompt to the director.
fn user_owned(attn: &crate::state::Attention) -> bool {
    attn.needs_user || actor_task(&attn.role).is_none()
}

/// The reason a `PromptForUser` refusal reports, naming what the
/// saved screen reached for.
fn user_owned_why(attn: &crate::state::Attention) -> String {
    if attn.needs_user {
        "its screen reached for BACKLOT_* or an environment-clearing env flag, or asked for a target the stage could not verify inside the work area".to_string()
    } else {
        format!(
            "'{}' is not an actor; only an actor's prompt is the director's",
            attn.role
        )
    }
}

/// Whether `host` is already normalized: non-empty, lowercase, no whitespace,
/// brackets, slashes, or `@`.
pub(crate) fn valid_normalized_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && !host.chars().any(|c| {
            c.is_whitespace() || matches!(c, '/' | '@' | '[' | ']') || c.is_ascii_uppercase()
        })
}
