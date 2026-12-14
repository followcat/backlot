//! Stage-generated notices (S5): certain ledger events owe a role a
//! queued message with a generated body under `messages/`. Each
//! notice carries its source event's `seq` in `source_seq`, and is
//! owed only while no message has that seq — so a stage restart
//! repeats nothing. A review can owe both `rework` and `verdict`,
//! so review notices dedup on `(source_seq, label)` instead.
//!
//! Owed today: a delivery to the task's reviewer — `producer` when
//! the producer cast it, the director otherwise — a
//! `changes_requested` review to the task's actor — except the
//! one that takes the task to `at_cap`, which is the producer's
//! call to make with the user — every other review by someone
//! other than the producer to the producer as a factual `verdict`,
//! a blocked task
//! to its reviewer, a resume that returns the task to `running`
//! to its actor, a requirement revision above v1 to the
//! director naming the tasks now behind, an actor's
//! `permission prompt` attention to the director — a non-actor's
//! episode is the user's, and gets no notice — a `stalled`
//! attention to the role's reviewer — a `cannot resume`
//! attention routed like a stall — a `recovered` resume to
//! the role itself — an `over budget` attention to the
//! director and the producer both — and a `deny`
//! approval to the denied role, which the esc interruption left
//! waiting.

use std::collections::BTreeSet;
use std::path::Path;

use backlot_model::event::{ApprovalDecision, TaskStateChange, Verdict};
use backlot_model::state::{Message, ReviewRecord, StudioState, SupervisionStep, Task, TaskStatus};
use backlot_model::supervise::AuditVerdict;

/// A notice the ledger owes: a generated body file and the queued
/// message that names it.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The source event's seq — the seq half of the dedup key (`source_seq`).
    pub source_seq: u64,
    /// The role the notice goes to.
    pub to: String,
    /// The body file's leaf label: `messages/<seq>-<label>.md`.
    pub label: &'static str,
    /// The generated markdown body.
    pub body: String,
}

/// Who a task's notices go to: `producer` when the producer cast
/// it — the light path has no director to tell — and the director
/// in every other case. `user` and the empty name have no
/// terminal, so they fall to the director too.
pub fn reviewer_for(task: &backlot_model::state::Task) -> String {
    task.reviewer().into()
}

/// The role key the task's current cast runs under — the same key
/// `desired` builds.
fn actor_key(task: &backlot_model::state::Task) -> String {
    format!("actor-{}-c{}", task.id, task.casts.len())
}

/// The label a stage-written message's file carries: the body lands
/// at `messages/<source_seq>-<label>.md`, so the leaf between the seq
/// and `.md` is the label `owed` chose. `None` when the file does not
/// match — which a generated notice never does.
pub(crate) fn label(m: &Message) -> Option<&str> {
    let seq = m.source_seq?;
    let rest = m.file.as_deref()?.strip_prefix("messages/")?;
    rest.strip_prefix(&format!("{seq}-"))?.strip_suffix(".md")
}

/// The `lost` notice body for a `cannot resume` attention: the
/// role, why it cannot come back, and for an actor the ways on —
/// the reviewer abandons the task or recasts it. A producer is the
/// one role no command in the studio can bring back: only the user
/// (or Hollywood) can, and a live director is told exactly that.
fn cannot_resume_body(a: &backlot_model::state::Attention) -> String {
    if a.role == "producer" {
        return format!(
            "# producer cannot resume\n\n`producer`'s terminal was lost and the stage could not resume it — {}.\n\nThe director cannot restart the producer: only the user (or Hollywood) can intervene. The studio waits meanwhile; no command here revives it.\n",
            a.detail,
        );
    }
    let ways = match backlot_model::state::actor_task(&a.role) {
        Some(id) => format!(
            "\nWays on:\n\n- `backlot task abandon --task {id} --reason <reason>` and a new task\n- recast it with `backlot cast --task {id} --actor <name> --reason <reason>`\n"
        ),
        None => String::new(),
    };
    format!(
        "# {} cannot resume\n\n`{}`'s terminal was lost and the stage could not resume it — {}.\n{ways}",
        a.role, a.role, a.detail,
    )
}

/// The changes-requested round `r` was for the task's latest cast —
/// the producer's cap budget counts from the latest cast, so a
/// count past `cap` marks the review that took the task `at_cap`.
fn cap_round(t: &Task, r: &ReviewRecord) -> u32 {
    cap_round_at(t, r.seq)
}

fn cap_round_at(t: &Task, seq: u64) -> u32 {
    let last_cast = t
        .casts
        .iter()
        .filter(|c| c.seq < seq)
        .map(|c| c.seq)
        .max()
        .unwrap_or(0);
    let review_cr = t
        .reviews
        .iter()
        .filter(|o| o.verdict == Verdict::ChangesRequested && o.seq > last_cast && o.seq <= seq)
        .count() as u32;
    let sup_cr = t
        .supervision_events
        .iter()
        .filter(|o| {
            o.step == SupervisionStep::ChangesRequested && o.seq > last_cast && o.seq <= seq
        })
        .count() as u32;
    let overruled = t
        .supervision_events
        .iter()
        .filter(|o| o.step == SupervisionStep::DisputeOverrule && o.seq > last_cast && o.seq <= seq)
        .count() as u32;
    (review_cr + sup_cr).saturating_sub(overruled)
}

fn review_ready_for_verdict_notice(t: &Task, r: &ReviewRecord) -> bool {
    if !r.supervised {
        return true;
    }
    t.supervision_events.iter().any(|s| {
        s.seq > r.seq
            && matches!(
                s.step,
                SupervisionStep::Passed
                    | SupervisionStep::Skipped
                    | SupervisionStep::DisputeOverrule
            )
            && !t.deliveries.iter().any(|d| d.seq > r.seq && d.seq < s.seq)
            && !t.reviews.iter().any(|o| o.seq > r.seq && o.seq < s.seq)
    })
}

fn format_findings_with_evidence(findings: &[backlot_model::event::Finding]) -> String {
    if findings.is_empty() {
        return "none".to_string();
    }
    findings
        .iter()
        .map(|f| {
            let ev = f
                .evidence
                .as_ref()
                .map(|e| format!(" [evidence: {}]", e.display_line()))
                .unwrap_or_default();
            format!("- [{:?}] {}: {}{ev}", f.severity, f.id, f.summary)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const SUP_PASSED_HORIZON_FILE: &str = "supervision-passed-horizon";

/// Upgrade boundary before which historic `SupervisionStep::Passed`
/// events do not emit `supervision-passed` notices, mirroring
/// `verdict_horizon::horizon`.
fn supervision_passed_horizon(state: &StudioState, dir: &Path) -> u64 {
    let path = dir.join(SUP_PASSED_HORIZON_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => return text.trim().parse().unwrap_or(state.last_seq),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return state.last_seq,
        _ => {}
    }
    if !dir.join("events.jsonl").is_file() {
        return 0;
    }
    let has_passed = state.tasks.values().any(|t| {
        t.supervision_events
            .iter()
            .any(|s| s.step == SupervisionStep::Passed)
    });
    let initial = if has_passed { state.last_seq } else { 0 };
    let tmp = path.with_file_name(format!(
        ".{SUP_PASSED_HORIZON_FILE}.tmp-{}",
        std::process::id()
    ));
    if std::fs::write(&tmp, format!("{initial}\n")).is_ok() && std::fs::rename(&tmp, &path).is_err()
    {
        let _ = std::fs::remove_file(&tmp);
    }
    initial
}

/// Emit one strictly deduped `supervision-passed` notice to the
/// task's reviewer when a `Passed` supervision step is still current.
fn push_supervision_passed_notice(
    state: &StudioState,
    dir: &Path,
    t: &Task,
    seq: u64,
    review_sent: &BTreeSet<(u64, &str)>,
    out: &mut Vec<Notice>,
) {
    if review_sent.contains(&(seq, "supervision-passed")) {
        return;
    }
    let superseded = t.deliveries.iter().any(|d| d.seq > seq)
        || t.reviews.iter().any(|r| r.seq > seq)
        || t.supervision_events.iter().any(|o| o.seq > seq)
        || t.state_changes.iter().any(|ch| ch.seq > seq);
    if superseded {
        return;
    }
    let pass_record = state
        .tasks
        .values()
        .filter(|at| at.audit_for.as_ref().is_some_and(|af| af.task == t.id) || at.id == t.id)
        .flat_map(|at| at.audit_verdicts.iter().map(move |v| (at, v)))
        .filter(|(_, v)| v.seq <= seq && v.verdict == AuditVerdict::Pass)
        .max_by_key(|(_, v)| v.seq);
    let latest_pass = t
        .latest_supervision
        .as_ref()
        .filter(|o| o.verdict_seq == seq);
    let delivery_n = latest_pass
        .map(|o| o.delivery)
        .or_else(|| {
            t.reviews
                .iter()
                .filter(|r| r.seq < seq)
                .max_by_key(|r| r.seq)
                .map(|r| r.delivery)
        })
        .or_else(|| {
            t.deliveries
                .iter()
                .filter(|d| d.seq < seq)
                .max_by_key(|d| d.seq)
                .map(|d| d.n)
        })
        .unwrap_or(1);
    let audit_note = pass_record
        .filter(|(at, _)| at.id != t.id)
        .map(|(at, _)| at.id.as_str())
        .or_else(|| latest_pass.map(|o| o.audit_task.as_str()))
        .map(|id| format!(" by `{id}`"))
        .unwrap_or_default();
    let report_line = pass_record
        .map(|(_, v)| v.report.as_str())
        .or_else(|| latest_pass.map(|o| o.report.as_str()))
        .filter(|r| !r.is_empty())
        .map(|r| format!("\n\nAudit report: {}", dir.join(r).display()))
        .unwrap_or_default();

    out.push(Notice {
        source_seq: seq,
        to: reviewer_for(t),
        label: "supervision-passed",
        body: format!(
            "# supervision passed: {} delivery {}\n\nTask `{}` ({}) passed supervision audit{} and is now `{}`.{report_line}\n\nIntegration (`merge`, `rebase`, `cherry-pick`) and dependent casts for `{}` are unblocked.\n",
            t.id,
            delivery_n,
            t.id,
            t.title,
            audit_note,
            backlot_model::hollywood::status_str(t.status),
            t.id,
        ),
    });
}

/// How one `task.checked` reads in the delivery notice.
fn outcome(r: &backlot_model::state::CheckedRecord) -> String {
    if r.passed() {
        "pass".into()
    } else if r.timed_out {
        "timed out".into()
    } else if let Some(msg) = &r.expect_failed {
        format!("fail ({msg})")
    } else {
        match r.exit_code {
            Some(code) => format!("fail (exit {code})"),
            // A signal or a run that never started — the log says
            // which.
            None => "fail (no exit)".into(),
        }
    }
}

/// Every notice the state owes — one per source event, deduped on
/// `source_seq` so the list is stable until the events land. Review
/// notices dedup on `(source_seq, label)`, since one review can owe
/// both `rework` and `verdict`. A
/// purpose-bearing message — a `nudge`, a `plan`/`dispatch` call —
/// never counts: a nudge shares its `source_seq` with the step it
/// names, and neither suppresses nor is suppressed by the ordinary
/// notice on that seq.
pub fn owed(state: &StudioState, dir: &Path) -> Vec<Notice> {
    let sent: BTreeSet<u64> = state
        .messages
        .iter()
        .filter(|m| m.purpose.is_none())
        .filter(|m| label(m) != Some("member"))
        .filter_map(|m| m.source_seq)
        .collect();
    let member_sent: BTreeSet<(u64, &str)> = state
        .messages
        .iter()
        .filter(|m| label(m) == Some("member"))
        .filter_map(|m| m.source_seq.map(|seq| (seq, m.to.as_str())))
        .collect();
    // Review notices share one source seq (`rework`/`verdict`, or
    // `at-cap` at the cap), so each label dedups independently. The
    // file leaf is the label — the same shape `deliver` writes.
    let review_sent: BTreeSet<(u64, &str)> = state
        .messages
        .iter()
        .filter(|m| m.purpose.is_none())
        .filter_map(|m| m.source_seq.and_then(|seq| label(m).map(|l| (seq, l))))
        .filter(|(_, l)| {
            matches!(
                *l,
                "rework" | "at-cap" | "verdict" | "supervision" | "supervision-passed"
            )
        })
        .collect();
    let horizon = crate::verdict_horizon::horizon(state, dir);
    let sup_pass_horizon = supervision_passed_horizon(state, dir);
    let cap = state.rework_cap();
    let declared = state
        .studio
        .as_ref()
        .map(|s| s.checks.as_slice())
        .unwrap_or(&[]);
    let mut out = Vec::new();
    // An actor's consult (or a stage consult for an actor) is copied to
    // the director. The notice is source-linked and purpose-free, so it
    // informs the director but never keeps that seat wanted on its own.
    for m in &state.messages {
        if m.to != "supervisor" || m.purpose.as_deref() != Some("consult") || sent.contains(&m.seq)
        {
            continue;
        }
        let target = backlot_model::wanted::consult_target(m);
        let Some(task) = backlot_model::state::actor_task(target) else {
            continue;
        };
        // Skip copying consults that are already answered or belong to a
        // terminal task — they carry no actionable context for the director.
        let answered = backlot_model::wanted::consult_answered(state, m.seq);
        let terminal = state
            .tasks
            .get(task)
            .is_some_and(|t| t.status.is_terminal());
        if answered || terminal {
            continue;
        }
        let file = m
            .file
            .as_deref()
            .map(|f| dir.join(f).display().to_string())
            .unwrap_or_else(|| format!("consult #{}", m.seq));
        let body = if m.from == "stage" {
            format!(
                "# consult copy: {task}\n\nStage consulted the supervisor for `{target}` on task `{task}` (consult #{}).\n\nRead the consult: `{file}`\n",
                m.seq,
            )
        } else {
            format!(
                "# consult copy: {task}\n\n`{}` consulted the supervisor for task `{task}` (consult #{}).\n\nRead the consult: `{file}`\n",
                m.from, m.seq,
            )
        };
        out.push(Notice {
            source_seq: m.seq,
            to: "director".into(),
            label: "consult-copy",
            body,
        });
    }
    for t in state.tasks.values() {
        for d in &t.deliveries {
            if sent.contains(&d.seq) {
                continue;
            }
            // The reviewer's notice waits for the stage's records:
            // while the task is still delivered on this delivery
            // every declared check must have one. A task that moved
            // on gets the notice with whatever landed — a check
            // that never ran is named as having no record.
            // The stage runs checks only on a delivery with commits
            // that is not a read-only audit (`checks::owed`); waiting
            // for records on any other delivery would never end.
            let checks_run = !t.is_readonly_or_audit() && !d.commits.is_empty();
            let still_delivered = t.status == TaskStatus::Delivered
                && t.deliveries.last().is_some_and(|last| last.n == d.n);
            if still_delivered
                && checks_run
                && !declared.is_empty()
                && !t.checks_missing(d.n, declared).is_empty()
            {
                continue;
            }
            let stage_ran = if declared.is_empty() {
                "No checks were declared — the actor's reported results are all there is."
                    .to_string()
            } else if !checks_run {
                "Stage checks do not run on a read-only audit or a delivery with no commits — the actor's reported results are all there is."
                    .to_string()
            } else {
                declared
                    .iter()
                    .map(|c| match t.checked_of(d.n).find(|r| r.name == c.name) {
                        Some(r) => format!(
                            "- {}: {} — {}",
                            c.name,
                            outcome(r),
                            dir.join(&r.output).display()
                        ),
                        None => format!("- {}: no record", c.name),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let reported = if d.checks.is_empty() {
                "none".to_string()
            } else {
                d.checks
                    .iter()
                    .map(|c| format!("{}={}", c.name, if c.passed { "pass" } else { "fail" }))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let caster = t
                .cast
                .as_ref()
                .map(|c| c.candidate.as_str())
                .unwrap_or("the actor");
            let commits_label = if d.commits.is_empty() {
                "(none — readonly)"
            } else {
                d.commits.as_str()
            };
            let delta = (d.n >= 2)
                .then(|| crate::review_delta::format_rework_delta(state, dir, t, d.n, false))
                .flatten();
            let delta_section = delta
                .as_ref()
                .map(|r| format!("\n\n{}", r.markdown.trim_end()))
                .unwrap_or_default();
            let review_cue = if delta.as_ref().is_some_and(|r| r.director_already_accepted) {
                "Verify the rework delta and open findings above against the task's acceptance list, then record a verdict with `backlot review`."
            } else {
                "Review it against the task's acceptance list and record a verdict with `backlot review`."
            };
            out.push(Notice {
                source_seq: d.seq,
                to: reviewer_for(t),
                label: "delivered",
                body: format!(
                    "# {} delivery {}\n\nTask `{}` was delivered by {} as delivery {}.\n\n- commits: `{}`\n- report: `{}`\n- dispatched under requirement v{}\n\nStage ran:\n{}\n\nThe actor reported: {}{}\n\n{}\n",
                    t.id,
                    d.n,
                    t.id,
                    caster,
                    d.n,
                    commits_label,
                    dir.join(&d.report).display(),
                    d.requirement_version,
                    stage_ran,
                    reported,
                    delta_section,
                    review_cue,
                ),
            });
        }
        for r in &t.reviews {
            let cap_crossed = r.verdict == Verdict::ChangesRequested && cap_round(t, r) > cap;
            let verdict_notice = |out: &mut Vec<Notice>| {
                // The producer already knows the verdict it recorded
                // itself. The cap-crossing review's one producer notice
                // stays `at-cap`; historic reviews at or before the
                // upgrade horizon stay quiet. Every other director
                // review gets the factual `verdict` sheet.
                if r.reviewer != "producer"
                    && !cap_crossed
                    && review_ready_for_verdict_notice(t, r)
                    && r.seq > horizon
                    && !review_sent.contains(&(r.seq, "verdict"))
                {
                    out.push(Notice {
                        source_seq: r.seq,
                        to: "producer".into(),
                        label: "verdict",
                        body: crate::verdict_notice::body(state, t, r, dir),
                    });
                }
            };
            if r.verdict != Verdict::ChangesRequested {
                verdict_notice(&mut out);
                continue;
            }
            if cap_crossed {
                if review_sent.contains(&(r.seq, "at-cap")) {
                    continue;
                }
                // The review that took the task past the cap owes
                // the actor nothing — `deliver` needs `running` —
                // and the producer the call that is theirs to make
                // with the user.
                out.push(Notice {
                    source_seq: r.seq,
                    to: "producer".into(),
                    label: "at-cap",
                    body: format!(
                        "# {} at the rework cap\n\nThe review of delivery {} asked for changes — round {} past the rework cap of {}, so the task is `at_cap`. The producer decides this with the user.\n\nConclusion: {}\n\nWays on:\n\n- accept it with the gaps documented: `backlot review --task {} --delivery {} --verdict partially-accepted --conclusion <text>`\n- rescope it: `backlot task abandon --task {} --reason <reason>` and a new task\n- recast it: `backlot cast --task {} --actor <name> --reason <reason>`\n",
                        t.id,
                        r.delivery,
                        cap + 1,
                        cap,
                        r.conclusion,
                        t.id,
                        r.delivery,
                        t.id,
                        t.id,
                    ),
                });
                continue;
            }
            let findings = if r.findings.is_empty() {
                "none".to_string()
            } else {
                r.findings
                    .iter()
                    .map(|f| format!("- [{:?}] {}: {}", f.severity, f.id, f.summary))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            if review_sent.contains(&(r.seq, "rework")) {
                verdict_notice(&mut out);
                continue;
            }
            out.push(Notice {
                source_seq: r.seq,
                to: actor_key(t),
                label: "rework",
                body: format!(
                    "# rework for {} delivery {}\n\nThe review of delivery {} asked for changes (verdict: changes-requested).\n\nConclusion: {}\n\nFindings:\n{}\n\nFix what it names and deliver again with `backlot deliver`.\n",
                    t.id, r.delivery, r.delivery, r.conclusion, findings,
                ),
            });
            verdict_notice(&mut out);
        }
        for s in &t.supervision_events {
            if s.step == SupervisionStep::Passed {
                if s.seq > sup_pass_horizon {
                    push_supervision_passed_notice(state, dir, t, s.seq, &review_sent, &mut out);
                }
                continue;
            }
            if !matches!(
                s.step,
                SupervisionStep::ChangesRequested | SupervisionStep::DisputeUphold
            ) {
                continue;
            }
            if t.deliveries.iter().any(|d| d.seq > s.seq)
                || t.reviews.iter().any(|r| r.seq > s.seq)
                || t.supervision_events.iter().any(|o| {
                    o.seq > s.seq
                        && matches!(
                            o.step,
                            SupervisionStep::Disputed
                                | SupervisionStep::DisputeUphold
                                | SupervisionStep::DisputeOverrule
                                | SupervisionStep::Passed
                                | SupervisionStep::Skipped
                        )
                })
            {
                continue;
            }
            let Some(report) = state
                .tasks
                .values()
                .filter(|at| {
                    at.audit_for.as_ref().is_some_and(|af| af.task == t.id) || at.id == t.id
                })
                .flat_map(|at| at.audit_verdicts.iter())
                .filter(|v| v.seq <= s.seq && v.verdict == AuditVerdict::ChangesRequested)
                .max_by_key(|v| v.seq)
            else {
                continue;
            };
            let delivery_n = t
                .latest_supervision
                .as_ref()
                .map(|o| o.delivery)
                .or_else(|| t.deliveries.last().map(|d| d.n))
                .unwrap_or(1);
            let findings = format_findings_with_evidence(&report.findings);
            let report_abs = dir.join(&report.report);
            let cap_crossed = cap_round_at(t, s.seq) > cap;

            if cap_crossed {
                if !review_sent.contains(&(s.seq, "at-cap")) {
                    out.push(Notice {
                        source_seq: s.seq,
                        to: "producer".into(),
                        label: "at-cap",
                        body: format!(
                            "# {} at the rework cap (supervision)\n\nSupervision audit of delivery {} asked for changes — round {} past the rework cap of {}, so the task is `at_cap`. The producer decides this with the user.\n\nAudit report: {}\n\nFindings:\n{}\n\nWays on:\n\n- accept it with the gaps documented: `backlot review --task {} --delivery {} --verdict partially-accepted --conclusion <text>`\n- dispute once (if audit was mistaken): `backlot dispute --task {} --reason <reason>`\n- rescope it: `backlot task abandon --task {} --reason <reason>` and a new task\n- recast it: `backlot cast --task {} --actor <name> --reason <reason>`\n",
                            t.id,
                            delivery_n,
                            cap + 1,
                            cap,
                            report_abs.display(),
                            findings,
                            t.id,
                            delivery_n,
                            t.id,
                            t.id,
                            t.id,
                        ),
                    });
                }
            } else if !review_sent.contains(&(s.seq, "rework")) && t.cast.is_some() {
                out.push(Notice {
                    source_seq: s.seq,
                    to: actor_key(t),
                    label: "rework",
                    body: format!(
                        "# rework for {} delivery {} (supervision)\n\nSupervision audit of delivery {} requested changes.\n\nAudit report: {}\n\nFindings:\n{}\n\nFix what it names and deliver again with `backlot deliver`.\n",
                        t.id,
                        delivery_n,
                        delivery_n,
                        report_abs.display(),
                        findings,
                    ),
                });
            }

            if s.step == SupervisionStep::ChangesRequested
                && !review_sent.contains(&(s.seq, "supervision"))
            {
                out.push(Notice {
                    source_seq: s.seq,
                    to: reviewer_for(t),
                    label: "supervision",
                    body: format!(
                        "# supervision changes-requested: {} delivery {}\n\nTask `{}` ({}) returned to `{}` after supervisor audit.\n\nAudit report: {}\n\nFindings:\n{}\n\nIf you disagree with this blocking finding once, run: `backlot dispute --task {} --reason <reason>`\n",
                        t.id,
                        delivery_n,
                        t.id,
                        t.title,
                        backlot_model::hollywood::status_str(t.status),
                        report_abs.display(),
                        findings,
                        t.id,
                    ),
                });
            }
        }
        for ch in &t.state_changes {
            if sent.contains(&ch.seq) {
                continue;
            }
            match ch.state {
                TaskStateChange::Blocked => {
                    out.push(Notice {
                        source_seq: ch.seq,
                        to: reviewer_for(t),
                        label: "blocked",
                        body: format!(
                            "# {} blocked\n\nTask `{}` is blocked{}\n",
                            t.id,
                            t.id,
                            if ch.reason.is_empty() {
                                ".".to_string()
                            } else {
                                format!(": {}", ch.reason)
                            },
                        ),
                    });
                }
                // A resume that returns the task to `running` — a
                // straight unblock, or a pause of running work —
                // owes the actor the word to carry on. Any other
                // restore is bookkeeping nobody acts on.
                TaskStateChange::Resumed
                    if ch.resumed_to == Some(TaskStatus::Running) && t.cast.is_some() =>
                {
                    out.push(Notice {
                        source_seq: ch.seq,
                        to: actor_key(t),
                        label: "resumed",
                        body: format!(
                            "# {} resumed\n\n`{}` resumed task `{}`{} — carry on from where it stopped.\n",
                            t.id,
                            ch.by,
                            t.id,
                            if ch.reason.is_empty() {
                                ".".to_string()
                            } else {
                                format!(": {}", ch.reason)
                            },
                        ),
                    });
                }
                _ => {}
            }
        }
    }
    for a in &state.attention {
        if sent.contains(&a.seq) {
            continue;
        }
        let file = dir
            .join(format!("attention/{}.txt", a.seq))
            .display()
            .to_string();
        match a.reason.as_str() {
            backlot_model::event::PERMISSION_PROMPT => {
                if let Some(body) = crate::permit::director_notice(a, &file) {
                    out.push(Notice {
                        source_seq: a.seq,
                        to: "director".into(),
                        label: "attention",
                        body,
                    });
                }
            }
            backlot_model::event::QUESTION => {
                if let Some(to) = crate::question::notice_to(state, a) {
                    out.push(Notice {
                        source_seq: a.seq,
                        to,
                        label: "question",
                        body: crate::question::notice_body(a, &file),
                    });
                }
            }
            backlot_model::event::STALLED => {
                if let Some(to) = crate::stall::notice_to(state, a) {
                    out.push(Notice {
                        source_seq: a.seq,
                        to,
                        label: "stalled",
                        body: crate::stall::notice_body(a, &file),
                    });
                }
            }
            backlot_model::event::LOOPING => {
                if let Some(to) = crate::stall::notice_to(state, a) {
                    out.push(Notice {
                        source_seq: a.seq,
                        to,
                        label: "looping",
                        body: crate::liveness_progress::looping_notice_body(a),
                    });
                }
            }
            backlot_model::event::NO_PROGRESS => {
                let to = if state.roles.contains_key("director") {
                    Some("director".into())
                } else {
                    crate::stall::notice_to(state, a)
                };
                if let Some(to) = to {
                    out.push(Notice {
                        source_seq: a.seq,
                        to,
                        label: "no progress",
                        body: crate::liveness_progress::no_progress_notice_body(a),
                    });
                }
            }
            // A lost role that cannot come back gets one `lost`
            // notice, routed like a stall — an actor's to its task
            // reviewer, the writer's and director's to the producer,
            // the producer's to nobody.
            backlot_model::event::CANNOT_RESUME => {
                if let Some(to) = crate::stall::notice_to(state, a) {
                    out.push(Notice {
                        source_seq: a.seq,
                        to,
                        label: "lost",
                        body: cannot_resume_body(a),
                    });
                }
            }
            // An `owed` escalation that is not the producer's own
            // step owes the producer one notice (S9a): the step's
            // owner is the user's problem now, but the producer
            // should hear its role is idle.
            crate::reasons::OWED if a.role != "producer" => {
                out.push(Notice {
                    source_seq: a.seq,
                    to: "producer".into(),
                    label: "owed",
                    body: format!(
                        "# {} owes a step\n\n`{}` was nudged and stayed idle — an `owed` attention is now open for the user: {}.\n",
                        a.role, a.role, a.detail,
                    ),
                });
            }
            // An over-budget task tells the director and the producer
            // both (S9e): nothing was stopped or paused — the call to
            // pause, recast or let it run is theirs. Both notices ride
            // the one `source_seq`, queued the same pass.
            crate::reasons::OVER_BUDGET => {
                let task = backlot_model::state::actor_task(&a.role).unwrap_or("?");
                for to in ["director", "producer"] {
                    out.push(Notice {
                        source_seq: a.seq,
                        to: to.into(),
                        label: "over budget",
                        body: format!(
                            "# {task} over budget\n\n`{}` raised `over budget` on task `{task}`: {}.\n\nNothing was stopped or paused. Let it run, pause it with `backlot task pause --task {task} --reason <reason>`, or recast it — the attention clears `done` when the task is terminal.\n",
                            a.role, a.detail,
                        ),
                    });
                }
            }
            _ => {}
        }
    }
    // A `role.resumed` with reason `recovered` owes the role itself
    // one notice: its terminal was lost and the stage resumed its
    // session — anything running then has stopped, and a command
    // stopped at a permission prompt must be run again.
    for (key, r) in &state.roles {
        let Some(seq) = r.recovered_seq else {
            continue;
        };
        if sent.contains(&seq) {
            continue;
        }
        out.push(Notice {
            source_seq: seq,
            to: key.clone(),
            label: "recovered",
            body: format!(
                "# recovered\n\n`{key}`'s terminal was lost and the stage resumed its session. Anything that was running then has stopped: check `backlot status` and carry on. A command stopped at a permission prompt must be run again.\n"
            ),
        });
    }
    // A deny sends esc and the role lands on an interrupted screen
    // that waits for input — it is owed a notice, for any role.
    // `backlot block` is an actor's command: a fixed role can only
    // work around the denial or report back what could not be done.
    for a in &state.approvals {
        if sent.contains(&a.seq) || a.decision != ApprovalDecision::Deny {
            continue;
        }
        let way = if crate::permit::is_actor(&a.role) {
            "stop waiting on it with `backlot block --reason <reason>`"
        } else {
            "tell whoever asked what could not be done"
        };
        out.push(Notice {
            source_seq: a.seq,
            to: a.role.clone(),
            label: "denied",
            body: format!(
                "# permission denied\n\n`{}` denied your permission prompt — the command did not run.\n\nTry another way that needs no permission, or {way}.\n",
                a.by,
            ),
        });
    }
    for c in &state.outward_completions {
        if sent.contains(&c.seq) {
            continue;
        }
        let Some(req) = state
            .outward_requests
            .iter()
            .find(|r| r.seq == c.source_seq)
        else {
            continue;
        };
        if !req.hosts.is_empty() {
            let list = req.hosts.join(", ");
            let body = match c.outcome {
                backlot_model::event::OutwardOutcome::Succeeded => {
                    let role_key = backlot_model::permit::role_key(state, &req.role);
                    format!(
                        "# remote access approved\n\nconnections to {list} are approved for {role_key}; run your command again\n"
                    )
                }
                backlot_model::event::OutwardOutcome::Denied => format!(
                    "# remote access declined\n\nthe person declined connections to {list}; don't retry; tell the producer why it is needed\n"
                ),
                _ => continue,
            };
            out.push(Notice {
                source_seq: c.seq,
                to: req.role.clone(),
                label: "outward",
                body,
            });
            continue;
        }
        let status = match c.outcome {
            backlot_model::event::OutwardOutcome::Succeeded => "succeeded".to_string(),
            backlot_model::event::OutwardOutcome::Failed => match c.exit_code {
                Some(code) => format!("failed (exit {code})"),
                None => "failed".to_string(),
            },
            backlot_model::event::OutwardOutcome::TimedOut => "timed out".to_string(),
            backlot_model::event::OutwardOutcome::Denied => "denied".to_string(),
            backlot_model::event::OutwardOutcome::Stale => {
                "stale (HEAD or remote moved before execution)".to_string()
            }
        };
        let mut body = format!("# outward command {status}\n\nCommand: `{}`\n", req.command);
        let (spawn, target) =
            crate::hcard_outward_cwd::spawn_and_target(Path::new(&req.cwd), &req.argv);
        body.push_str(&format!(
            "Directory: `{}`\nTarget: `{}`\n",
            spawn.display(),
            target.display()
        ));
        if c.card != 0 {
            body.push_str(&format!("Card: c{}\n", c.card));
        }
        if let Some(log) = &c.log_file {
            body.push_str(&format!("Log: `{}`\n", dir.join(log).display()));
        }
        if !c.output_tail.is_empty() {
            body.push_str(&format!("\n```\n{}\n```\n", c.output_tail));
        }
        out.push(Notice {
            source_seq: c.seq,
            to: req.role.clone(),
            label: "outward",
            body,
        });
    }
    let gate_on = state
        .studio
        .as_ref()
        .is_some_and(|s| s.design_gate == backlot_model::design::DesignGate::Required);
    if gate_on {
        crate::design_notices::append(state, dir, &sent, &mut out);
    } else {
        for req in &state.requirements {
            if sent.contains(&req.seq) || req.version <= 1 {
                continue;
            }
            let behind: Vec<&str> = state
                .tasks
                .values()
                .filter(|t| t.is_behind(state.requirement_version))
                .map(|t| t.id.as_str())
                .collect();
            out.push(Notice {
                source_seq: req.seq,
                to: "director".into(),
                label: "req",
                body: format!(
                    "# requirement v{}\n\nThe requirement was revised to v{}: `{}` — {}\n\n{}\n",
                    req.version,
                    req.version,
                    dir.join(&req.file).display(),
                    req.summary,
                    if behind.is_empty() {
                        "No task is behind.".to_string()
                    } else {
                        format!(
                            "Tasks now behind: {} (dispatched under an older version).",
                            behind.join(", ")
                        )
                    },
                ),
            });
        }
    }
    if state.finished.is_none() {
        for added in &state.member_additions {
            // A member added while the studio was finished stays quiet when
            // that same studio is reopened: its seq predates the reopen, so
            // it is not a new post-reopen fact.
            if state.reopened.as_ref().is_some_and(|r| added.seq < r.seq) {
                continue;
            }
            let body = format!(
                "# repository added\n\n`{}` joined this studio at `{}`. Work in `work/<task>/{}` alongside the existing members; commit, check and deliver every member you changed. Reason: {}\n",
                added.name, added.path, added.name, added.reason
            );
            let mut roles = vec!["producer".to_string(), "director".to_string()];
            if backlot_model::wanted::writer_wanted(state)
                || state.roles.get("writer").is_some_and(|r| r.live)
            {
                roles.push("writer".into());
            }
            for (role, rs) in &state.roles {
                let live_task_actor = role
                    .strip_prefix("actor-")
                    .and_then(|rest| rest.split_once("-c").map(|(task, _)| task))
                    .and_then(|task| state.tasks.get(task))
                    .is_some_and(|task| !task.status.is_terminal());
                if rs.live && live_task_actor {
                    roles.push(role.clone());
                }
            }
            for role in roles {
                if member_sent.contains(&(added.seq, role.as_str())) {
                    continue;
                }
                out.push(Notice {
                    source_seq: added.seq,
                    to: role,
                    label: "member",
                    body: body.clone(),
                });
            }
        }
    }
    out
}
