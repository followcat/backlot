//! Supervisor Phase 2 (审片): stage pass starting audits on accepted
//! supervised deliveries and dispatching retries/skips.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use backlot_model::EventBy;
use backlot_model::design::{DesignGate, DesignPhase};
use backlot_model::event::{ActorIdentity, EventKind, NewEvent};
use backlot_model::state::{PendingSupervision, StudioState, Task, TaskStatus};

use crate::cli::Fail;
use crate::store::{self, Pending, PendingFile};
pub(crate) use crate::supervisor_dispute::propose_disputes_for_studio;
use crate::supervisor_review_outcome::{
    handle_audit_failure, skip_abandoned_audit, skip_removed_supervisor,
};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

struct TempAcceptanceFile {
    path: PathBuf,
}

impl TempAcceptanceFile {
    fn write(body: &str) -> Result<Self, Fail> {
        let pid = std::process::id();
        let dir = std::env::temp_dir();
        for _ in 0..64 {
            let n = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("backlot-audit-acc-{pid}-{n}.md"));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    f.write_all(body.as_bytes()).map_err(|e| {
                        let _ = fs::remove_file(&path);
                        Fail::refused(format!("write audit acceptance: {e}"))
                    })?;
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Fail::refused(format!("create audit acceptance: {e}"))),
            }
        }
        Err(Fail::refused(
            "could not allocate temporary acceptance file",
        ))
    }
}

impl Drop for TempAcceptanceFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The identity an audit task is cast with: the supervisor's current
/// one — its newest `role.recast`, else the studio cast — always
/// readonly. Reading `studio.roles.supervisor` alone would keep casting
/// the identity the studio was created with after the person recast
/// the supervisor.
pub(crate) fn audit_actor(state: &StudioState, cast: &ActorIdentity) -> ActorIdentity {
    let mut actor = state.fixed_identity("supervisor").unwrap_or(cast).clone();
    actor.permission_profile = "readonly".into();
    actor
}

pub(crate) fn format_audit_acceptance(
    dir: &Path,
    state: &StudioState,
    target: &Task,
    pending: &PendingSupervision,
    audit_id: &str,
) -> String {
    let (members, no_git) = state
        .studio
        .as_ref()
        .map_or((&[][..], false), |s| (s.members.as_slice(), s.no_git));
    let delivery = target.deliveries.iter().find(|d| d.n == pending.delivery);
    let commits = delivery
        .map(|d| d.commits.as_str())
        .filter(|c| !c.is_empty())
        .unwrap_or("(none — readonly)");
    let report_rel = delivery.map(|d| d.report.as_str()).unwrap_or("");
    let acc_body = fs::read_to_string(dir.join(&target.acceptance)).unwrap_or_default();
    let rep_body = if report_rel.is_empty() {
        String::new()
    } else {
        fs::read_to_string(dir.join(report_rel)).unwrap_or_default()
    };

    let worktree_line = if no_git {
        None
    } else {
        let base =
            crate::workareas::delivery_audit_base(delivery.map(|d| d.commits.as_str()), members);
        if !base.unresolvable.is_empty() {
            Some(format!(
                "Worktree checkout: fell back to integration ({})\n",
                base.unresolvable.join("; ")
            ))
        } else if members.is_empty() {
            Some(
                "Worktree checkout: delivery end commit (touched files and tests in cwd are the delivered code)\n"
                    .to_string(),
            )
        } else {
            Some(
                "Worktree checkout: each delivered member at its delivery end commit; untouched members at integration\n"
                    .to_string(),
            )
        }
    };

    // The director's verdict and conclusion stay out of the brief, and the
    // builder's report comes last, labelled as claims: an independent
    // audit judges the criteria against the code, not the narrative that
    // already persuaded the director (the director's own manual audits
    // never carry the builder's report either).
    let mut out = format!(
        "# Supervision audit {audit_id}: {} delivery {}\n\n\
         Target task: `{}` — {}\n\
         Delivery: {}\n\
         Commit range: `{}`\n",
        target.id, pending.delivery, target.id, target.title, pending.delivery, commits,
    );
    if let Some(line) = worktree_line {
        out.push_str(&line);
    }
    if !acc_body.trim().is_empty() {
        out.push_str("\n## Target acceptance criteria\n\n");
        out.push_str(acc_body.trim_end());
        out.push('\n');
    }
    let ev = crate::review_delta::format_stage_evidence(dir, state, target, pending);
    let delta =
        crate::review_delta::format_rework_delta(state, dir, target, pending.delivery, true);
    for sec in [
        Some(ev.as_str()),
        delta.as_ref().map(|d| d.markdown.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        if !sec.trim().is_empty() {
            out.push('\n');
            out.push_str(sec.trim_end());
            out.push('\n');
        }
    }
    if !rep_body.trim().is_empty() || !report_rel.is_empty() {
        out.push_str(
            "\n## Builder's own claims (verify, don't trust)\n\n\
             The builder wrote this report. Treat every statement and number in it as a claim to check \
             against the code, the checks and your own runs; it is not evidence.\n",
        );
        if !report_rel.is_empty() {
            out.push_str(&format!("\nReport file: `{report_rel}`\n"));
        }
        if !rep_body.trim().is_empty() {
            let body = crate::check_output::truncate_report_body(&rep_body, report_rel);
            out.push_str(&format!("\n{body}\n"));
        }
    }
    out.push_str(
        "\n## Verdict command and evidence rule\n\n\
         Record your verdict ONLY with `backlot verdict` (never `backlot deliver`):\n\
         - Pass: `backlot verdict --verdict pass --report <file|->`\n\
         - Changes requested: `backlot verdict --verdict changes-requested --report <file|-> [--findings <findings.json>]`\n\
         A `--report -` body may carry one fenced `findings-json` block instead of `--findings` (at most one; the two sources are exclusive; a block in a file-backed report is ordinary text).\n\n\
         Every blocking `changes-requested` verdict requires at least one finding in `--findings` or that block carrying concrete `evidence` (`{command, output}`, `{check, output}`, `{reproduction}`, or `{acceptance, code}`). Advisory observations belong in `--report`.\n",
    );
    out
}

/// Update an audit task's acceptance brief on disk if branch setup had to fall
/// back to integration (for example, an unresolvable commit SHA in git).
pub(crate) fn record_audit_fallback(dir: &Path, acceptance_rel: &str, fallbacks: &[String]) {
    if fallbacks.is_empty() || acceptance_rel.is_empty() {
        return;
    }
    let path = dir.join(acceptance_rel);
    let Ok(existing) = fs::read_to_string(&path) else {
        return;
    };
    let missing: Vec<&str> = fallbacks
        .iter()
        .map(String::as_str)
        .filter(|msg| !existing.contains(*msg))
        .collect();
    if missing.is_empty() {
        return;
    }
    let note = format!(
        "Worktree checkout: fell back to integration ({})",
        missing.join("; ")
    );
    let updated = if let Some(line) = existing
        .lines()
        .find(|l| l.starts_with("Worktree checkout:"))
        .map(str::to_string)
    {
        if line.contains("fell back to integration") {
            let trimmed = line.strip_suffix(')').unwrap_or(&line);
            let merged = if trimmed.len() < line.len() {
                format!("{trimmed}; {})", missing.join("; "))
            } else {
                format!("{line}; {}", missing.join("; "))
            };
            existing.replacen(&line, &merged, 1)
        } else {
            existing.replacen(&line, &note, 1)
        }
    } else if existing.ends_with('\n') {
        format!("{existing}\n{note}\n")
    } else {
        format!("{existing}\n\n{note}\n")
    };
    let _ = fs::write(&path, updated);
}

fn next_audit_id(state: &StudioState) -> String {
    let mut n = state.tasks.len() + 1;
    loop {
        let candidate = format!("t{n}");
        if !state.tasks.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn start_audit(dir: &Path, target_id: &str) -> Result<bool, Fail> {
    let target_owned = target_id.to_string();
    let mut keep: Option<TempAcceptanceFile> = None;
    let events = store::append_many(dir, |live, first_seq| {
        let Some(sup) = live
            .studio
            .as_ref()
            .and_then(|s| s.roles.supervisor.as_ref())
        else {
            return Ok(Vec::new());
        };
        let Some(bt) = live.tasks.get(&target_owned) else {
            return Ok(Vec::new());
        };
        let Some(live_pending) = bt.pending_supervision.as_ref() else {
            return Ok(Vec::new());
        };
        if bt.status != TaskStatus::PendingSupervision || live_pending.audit_task.is_some() {
            return Ok(Vec::new());
        }
        let audit_id = next_audit_id(live);
        let body = format_audit_acceptance(dir, live, bt, live_pending, &audit_id);
        let temp = TempAcceptanceFile::write(&body)?;
        let dest = format!("plan/{first_seq}-{audit_id}-acceptance.md");
        let pf = PendingFile {
            src: temp.path.clone(),
            dest: dest.clone(),
            append: None,
        };
        keep = Some(temp);
        let sup_actor = audit_actor(live, sup.actor());

        Ok(vec![
            Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::TaskCreated {
                        task: audit_id.clone(),
                        title: format!("Supervise {} d{}", bt.id, live_pending.delivery),
                        task_kind: "audit".into(),
                        requirement_version: bt.requirement_version,
                        acceptance: dest,
                        dependencies: Vec::new(),
                        follow_up_for: None,
                    },
                ),
                files: vec![pf],
            },
            Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::TaskCast {
                        task: audit_id.clone(),
                        candidate: "supervisor".into(),
                        actor: sup_actor,
                        reason: format!("supervise {} delivery {}", bt.id, live_pending.delivery),
                        tier_override: false,
                        priority: Some(bt.priority),
                    },
                ),
                files: Vec::new(),
            },
            Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::SupervisionStarted {
                        task: bt.id.clone(),
                        delivery: live_pending.delivery,
                        review_seq: live_pending.review_seq,
                        audit_task: audit_id,
                    },
                ),
                files: Vec::new(),
            },
        ])
    })
    .map_err(Fail::from)?;

    Ok(!events.is_empty())
}

/// Advance supervision audits for one studio: start audits for newly accepted
/// deliveries, retry once on audit failure with a fresh cast, and complete with
/// `supervision skipped` on abandon, removal, or second failure.
#[cfg(test)]
pub(crate) fn pass(dir: &Path, now_ms: u64) -> Result<bool, Fail> {
    let state = match store::load_state(dir) {
        Ok(s) => s,
        Err(_) => return Ok(false),
    };
    pass_with_state(dir, &state, now_ms)
}

/// `pass` with the caller's already-current tick state, so the stage's
/// once-per-tick reduced state is shared instead of replayed here.
pub(crate) fn pass_with_state(dir: &Path, state: &StudioState, _now_ms: u64) -> Result<bool, Fail> {
    if state.studio.is_none() || state.finished.is_some() {
        return Ok(false);
    }
    let has_supervisor = state
        .studio
        .as_ref()
        .and_then(|s| s.roles.supervisor.as_ref())
        .is_some();
    let pending_tasks: Vec<(String, PendingSupervision)> = state
        .tasks
        .iter()
        .filter(|(_, t)| t.status == TaskStatus::PendingSupervision)
        .filter_map(|(id, t)| {
            t.pending_supervision
                .as_ref()
                .map(|p| (id.clone(), p.clone()))
        })
        .collect();

    // A design gate still waiting on the person's sign-off refuses every
    // `task.created`/`task.cast` (`require_signed` in validate). Spawning or
    // retrying an audit then can only fail, and the refusal would abort the
    // studio's whole pass — deliveries, scans, launches included — so
    // supervision waits for the signature instead: nothing is lost, the
    // spawn happens on the first pass after it.
    // A halt refuses every `task.cast` (`require_not_halted`) the same way,
    // so the audit waits for the halt to lift too.
    let cast_blocked = state.halted.is_some()
        || (state
            .studio
            .as_ref()
            .is_some_and(|s| s.design_gate == DesignGate::Required)
            && state.design_phase() != DesignPhase::Signed);
    let mut changed = false;
    // Handle per-task refusals without aborting the entire studio pass so
    // one refused supervision step cannot freeze reconcile/deliver for the
    // whole studio.
    let apply_step = |step: &str, target_id: &str, res: Result<bool, Fail>, changed: &mut bool| {
        match res {
            Ok(did_change) => {
                if did_change {
                    *changed = true;
                }
                Ok(())
            }
            Err(err @ (Fail::Core(_) | Fail::Unavailable(_))) => Err(err),
            Err(err) => {
                crate::stagelog::stage_log!(
                    "supervisor review {step} for task {target_id} refused: {}",
                    err.message()
                );
                Ok(())
            }
        }
    };
    for (target_id, pending) in pending_tasks {
        if !has_supervisor {
            apply_step(
                "skip_removed_supervisor",
                &target_id,
                skip_removed_supervisor(dir, &target_id),
                &mut changed,
            )?;
            continue;
        }
        match &pending.audit_task {
            None => {
                if cast_blocked {
                    continue;
                }
                apply_step(
                    "start_audit",
                    &target_id,
                    start_audit(dir, &target_id),
                    &mut changed,
                )?;
            }
            Some(audit_id) => {
                if let Some(at) = state.tasks.get(audit_id) {
                    if matches!(at.status, TaskStatus::Abandoned | TaskStatus::TakenOver) {
                        apply_step(
                            "skip_abandoned_audit",
                            &target_id,
                            skip_abandoned_audit(dir, &target_id, audit_id),
                            &mut changed,
                        )?;
                    } else if !cast_blocked {
                        apply_step(
                            "handle_audit_failure",
                            &target_id,
                            handle_audit_failure(dir, &target_id, audit_id),
                            &mut changed,
                        )?;
                    }
                }
            }
        }
    }
    Ok(changed)
}
