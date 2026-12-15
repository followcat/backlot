//! B4 slice 5: executing one role request on the hub through the same code
//! path the local verb uses.
//!
//! A request carries content (a body read on the machine), never a client
//! path: the hub stages the body in a temp file and runs the verb's own
//! builder under `Caller { role, via: "doc" }`. The identity is always the
//! rid record's role, never anything in the request; the event's `by` shows
//! that role plus `via: "doc"`. The hub ledger lock, validation and range
//! gates are the same the local CLI drives — the deliver/cast gate runs with
//! the studio's `RemoteGit`, so a machine studio's range is resolved on the
//! machine (a failure comes back as the request's error line).

use std::path::{Path, PathBuf};

use backlot_model::Usage;
use backlot_model::event::{Check, Priority};
use backlot_model::role_wire::{RoleAction, RoleBody};

use crate::args::{Cmd, Common, TextSource};
use crate::args_design::{DesignCmd, QuestionInput};
use crate::cli::{Caller, Env, Fail};
use crate::commands;
use crate::daemon::Stage;
use crate::store;

/// Stage a carried body so the verb's own builder reads it as a file. The
/// [`NamedBody`](crate::doc_dispatch_studio::NamedBody) is returned alongside
/// its path so the caller binds it and the file outlives the builder call
/// (dropping it removes the whole temp directory). The body is written under
/// the leaf the machine sent — the source file's basename — so `copy_to`
/// records the same name the local verb would; a body with no name (a
/// `--text`/`--stdin` request) is staged under the local name.
fn staged(
    kind: &str,
    body: &RoleBody,
) -> Result<(crate::doc_dispatch_studio::NamedBody, PathBuf), Fail> {
    let file = crate::doc_dispatch_studio::stage_named(kind, body.text(), body.name())?;
    let path = file.path().to_path_buf();
    Ok((file, path))
}

/// The task one request acts on. An actor key's task is always its own —
/// `actor-task-c<n>` names the task, so the request cannot move it, and the
/// model's role gate would refuse it anyway (B4 slice 5). A fixed role
/// (director, writer, producer) or the person uses the request's task, else
/// its `BACKLOT_TASK`.
fn request_task(role: &str, request: Option<String>, env: &Env) -> Option<String> {
    if let Some(own) = backlot_model::state::actor_task(role) {
        return Some(own.to_string());
    }
    request.or_else(|| {
        env.get("BACKLOT_TASK")
            .filter(|s| !s.is_empty())
            .map(String::from)
    })
}

/// One role request run on the hub, returning the text the local verb prints.
pub async fn execute_action(
    stage: &Stage,
    env: &Env,
    dir: &Path,
    studio: &str,
    role: &str,
    action: RoleAction,
    _now_ms: u64,
) -> Result<String, Fail> {
    let mut caller = crate::role_consume::caller(studio, role);
    match action {
        RoleAction::Deliver {
            task,
            commits,
            report,
            checks,
            usage,
        } => {
            caller.task = request_task(role, task, env);
            let (_keep, report) = staged("report", &report)?;
            deliver(
                stage, env, dir, studio, caller, commits, report, checks, usage,
            )
            .await
        }
        RoleAction::Progress {
            text,
            progress_kind,
        } => {
            caller.task = request_task(role, None, env);
            let (_keep, path) = staged("progress", &RoleBody::unnamed(text))?;
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::Progress {
                    source: TextSource::File(path),
                    kind: progress_kind,
                },
            )
        }
        RoleAction::Tell {
            role: to,
            text,
            ask,
            note,
            answer,
        } => {
            caller.task = request_task(role, None, env);
            let (_keep, path) = staged("message", &text)?;
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::Tell {
                    role: to,
                    source: TextSource::File(path),
                    ask,
                    note,
                    answer,
                },
            )
        }
        RoleAction::Ask { text } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("message", &text)?;
            run_build(stage, env, dir, caller, Cmd::Ask { file })
        }
        RoleAction::AskPrompt {
            role: prompt_role,
            advise,
            why,
        } => {
            caller.task = request_task(role, None, env);
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::AskPrompt {
                    role: prompt_role,
                    advise,
                    why,
                },
            )
        }
        RoleAction::Block { task, reason } => {
            caller.task = request_task(role, task, env);
            run_build(stage, env, dir, caller, Cmd::Block { reason })
        }
        RoleAction::Review {
            task,
            delivery,
            verdict,
            conclusion,
            findings,
            upstream_changes,
            follow_ups,
        } => {
            caller.task = request_task(role, task, env);
            let mut keeps = Vec::new();
            let findings = match findings {
                Some(f) => {
                    let (k, p) = staged("findings", &f)?;
                    keeps.push(k);
                    Some(p)
                }
                None => None,
            };
            let upstream_changes = match upstream_changes {
                Some(f) => {
                    let (k, p) = staged("upstream", &f)?;
                    keeps.push(k);
                    Some(p)
                }
                None => None,
            };
            let follow_ups = match follow_ups {
                Some(f) => {
                    let (k, p) = staged("follow-ups", &f)?;
                    keeps.push(k);
                    Some(p)
                }
                None => None,
            };
            let events = commands::append_review(
                dir,
                &caller,
                delivery,
                verdict,
                conclusion,
                findings.as_deref(),
                upstream_changes.as_deref(),
                follow_ups.as_deref(),
            )?;
            let lines: Vec<String> = events.iter().map(crate::render::confirm).collect();
            Ok(lines.join("\n"))
        }
        RoleAction::Finding {
            task,
            delivery,
            findings,
        } => {
            caller.task = request_task(role, task, env);
            let (_keep, file) = staged("findings", &findings)?;
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::Finding {
                    delivery,
                    findings: file,
                },
            )
        }
        RoleAction::Verdict {
            task,
            verdict,
            report,
            findings,
            follow_ups,
            usage,
        } => {
            caller.task = request_task(role, task, env);
            let mut keeps = Vec::new();
            let (_keep_report, report_path) = staged("report", &report)?;
            keeps.push(_keep_report);
            let (_keep_findings, findings_path) = match &findings {
                Some(f) => {
                    let (k, p) = staged("findings", f)?;
                    (Some(k), Some(p))
                }
                None => (None, None),
            };
            if let Some(k) = _keep_findings {
                keeps.push(k);
            }
            let (_keep_follow_ups, follow_ups_path) = match &follow_ups {
                Some(f) => {
                    let (k, p) = staged("follow-ups", f)?;
                    (Some(k), Some(p))
                }
                None => (None, None),
            };
            if let Some(k) = _keep_follow_ups {
                keeps.push(k);
            }
            let events = commands::append_verdict(
                dir,
                &caller,
                verdict,
                &report_path,
                findings_path.as_deref(),
                follow_ups_path.as_deref(),
                usage,
            )?;
            let lines: Vec<String> = events.iter().map(crate::render::confirm).collect();
            Ok(lines.join("\n"))
        }
        RoleAction::Dispute { task, reason } => {
            caller.task = request_task(role, task, env);
            let out = run_build(stage, env, dir, caller, Cmd::Dispute { reason })?;
            let _ = crate::supervisor_review::propose_disputes_for_studio(&stage.base, studio);
            Ok(out)
        }
        RoleAction::TaskSupervise { task } => {
            caller.task = request_task(role, Some(task), env);
            run_build(stage, env, dir, caller, Cmd::TaskSupervise)
        }
        RoleAction::TaskNew {
            title,
            task_kind,
            acceptance,
            depends_on,
            supervised,
        } => {
            caller.task = None;
            let (_keep, acceptance_file) = staged("acceptance", &acceptance)?;
            let events = commands::append_task_new(
                dir,
                &caller,
                title,
                task_kind,
                acceptance_file,
                depends_on,
                supervised,
            )?;
            let lines: Vec<String> = events.iter().map(crate::render::confirm).collect();
            Ok(lines.join("\n"))
        }
        RoleAction::TaskState {
            task,
            change,
            reason,
        } => {
            caller.task = request_task(role, task, env);
            run_build(stage, env, dir, caller, Cmd::TaskState { change, reason })
        }
        RoleAction::Cast {
            task,
            actor,
            reason,
            priority,
            readonly,
        } => {
            caller.task = request_task(role, task, env);
            cast(stage, env, dir, caller, actor, reason, priority, readonly).await
        }
        RoleAction::Report { node, text } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("report", &text)?;
            run_build(stage, env, dir, caller, Cmd::Report { node, file })
        }
        RoleAction::Status { json, all, full } => {
            let common = common_for(&caller);
            crate::hwood_read::read(&common, &Cmd::Status { json, all, full }, env, &stage.base)
                .unwrap_or_else(|| Err(Fail::refused("status reads nothing")))
        }
        RoleAction::Records {
            json,
            all,
            record_kind,
        } => {
            let common = common_for(&caller);
            crate::hwood_read::read(
                &common,
                &Cmd::Records {
                    json,
                    all,
                    kind: record_kind,
                },
                env,
                &stage.base,
            )
            .unwrap_or_else(|| Err(Fail::refused("records reads nothing")))
        }
        RoleAction::MsgShow { seq, json } => {
            crate::msg_show::show(&common_for(&caller), env, &stage.base, seq, json)
        }
        RoleAction::CardShow { id } => {
            let res = crate::verbs_card_show::card_show(&stage.base, env, id)?;
            Ok(crate::verbs_hwood::format_card_show(&res))
        }
        RoleAction::DesignOpen {
            req,
            suggest_skip,
            reason,
        } => {
            caller.task = request_task(role, None, env);
            crate::verbs_design::run(
                &stage.base,
                env,
                &caller,
                DesignCmd::Open {
                    req,
                    suggest_skip,
                    reason,
                },
            )
        }
        RoleAction::DesignWrite {
            slot,
            refs,
            questions,
            body,
            files,
        } => {
            caller.task = request_task(role, None, env);
            let mut keeps = Vec::new();
            let (file_keep, file) = staged("design", &body)?;
            keeps.push(file_keep);
            let inline: Vec<QuestionInput> =
                questions.into_iter().map(QuestionInput::Inline).collect();
            let questions_file = match files.get("questions") {
                Some(text) => {
                    let (k, p) = staged("questions", text)?;
                    keeps.push(k);
                    Some(p)
                }
                None => None,
            };
            let checks_file = match files.get("checks") {
                Some(text) => {
                    let (k, p) = staged("checks", text)?;
                    keeps.push(k);
                    Some(p)
                }
                None => None,
            };
            crate::verbs_design::design_write(
                &stage.base,
                env,
                &caller,
                slot,
                file,
                refs,
                inline,
                questions_file,
                checks_file,
            )
        }
        RoleAction::DesignSupplement { body, refs } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("design", &body)?;
            crate::verbs_design::design_supplement(&stage.base, &caller, file, refs)
        }
        RoleAction::DesignNote { body } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("design", &body)?;
            crate::verbs_design::design_note(&stage.base, &caller, TextSource::File(file))
        }
        RoleAction::DesignNext => {
            caller.task = request_task(role, None, env);
            let res = crate::verbs_design::design_next(&stage.base, &caller)?;
            Ok(crate::verbs_design::format_design_open(&res))
        }
        RoleAction::DesignShow {
            version,
            round,
            json,
        } => crate::verbs_design::design_show(
            &common_for(&caller),
            env,
            &stage.base,
            version,
            round,
            json,
        ),
        RoleAction::Decide {
            id,
            body,
            supersedes,
            notify,
        } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("decision", &RoleBody::unnamed(body))?;
            crate::verbs_decide::decide(
                &stage.base,
                &caller,
                &id,
                &file,
                supersedes.as_deref(),
                notify.as_deref(),
            )
        }
        RoleAction::ReqRevise { body, summary } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("requirement", &RoleBody::unnamed(body))?;
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::ReqRevise {
                    source: TextSource::File(file),
                    summary,
                },
            )
        }
        RoleAction::PlanRequest => {
            caller.task = request_task(role, None, env);
            run_build(stage, env, dir, caller, Cmd::PlanRequest)
        }
        RoleAction::PlanPublish { plan_kind, body } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("plan", &body)?;
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::PlanPublish { plan_kind, file },
            )
        }
        RoleAction::Dispatch { body } => {
            caller.task = request_task(role, None, env);
            let (_keep, file) = staged("dispatch", &body)?;
            run_build(stage, env, dir, caller, Cmd::Dispatch { file })
        }
        RoleAction::Halt { reason } => {
            caller.task = request_task(role, None, env);
            run_build(stage, env, dir, caller, Cmd::Halt { reason })
        }
        RoleAction::Resume {
            note,
            false_positive,
        } => {
            caller.task = request_task(role, None, env);
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::Resume {
                    note,
                    false_positive,
                },
            )
        }
        RoleAction::RepoNotePropose {
            id,
            text,
            why,
            member,
            repo,
        } => {
            caller.task = request_task(role, None, env);
            crate::repo_note::propose_in_studio(
                &stage.base,
                &caller,
                &id,
                &text,
                &why,
                member.as_deref(),
                repo.as_deref(),
            )
        }
        RoleAction::Priority { task, level } => {
            caller.task = request_task(role, task, env);
            run_build(stage, env, dir, caller, Cmd::Priority { level })
        }
        RoleAction::Correct { event, reason, set } => {
            caller.task = request_task(role, None, env);
            run_build(stage, env, dir, caller, Cmd::Correct { event, reason, set })
        }
        RoleAction::Close { person } => {
            caller.task = request_task(role, None, env);
            run_build(stage, env, dir, caller, Cmd::Close { person })
        }
        RoleAction::Reopen { person } => {
            caller.task = request_task(role, None, env);
            run_build(stage, env, dir, caller, Cmd::Reopen { person })
        }
        RoleAction::AttentionClear { target } => {
            caller.task = request_task(role, None, env);
            let res = crate::verbs::attention_clear(&stage.base, &caller, target, true)?;
            Ok(crate::verbs::format_attention_clear(&res))
        }
        RoleAction::ReportShow { file } => {
            let mut out: Vec<u8> = Vec::new();
            crate::hwood_read::report_show(
                &common_for(&caller),
                env,
                &stage.base,
                Path::new(&file),
                &mut out,
            )?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        }
        RoleAction::GuardRefused {
            task,
            command,
            cwd,
            argv,
            rule,
            disposition,
            session,
            hosts,
        } => {
            let task = request_task(role, task, env);
            let stop_rule = crate::guard::record_verdict_to_dir_counted(
                dir,
                role.to_string(),
                task,
                session,
                Some("doc".into()),
                Path::new(&cwd),
                &command,
                &argv,
                rule.as_deref(),
                disposition,
                &hosts,
            )
            .map_err(Fail::refused)?;
            Ok(match stop_rule {
                Some(rule) => format!("stop:{rule}"),
                None => "recorded".into(),
            })
        }
        RoleAction::AskRun {
            argv,
            why,
            cwd,
            command: _,
            evidence,
        } => {
            caller.task = request_task(role, None, env);
            let state = crate::cli::load(dir)?;
            let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
            if evidence && machine.is_none() {
                let task_id = caller
                    .task
                    .clone()
                    .or_else(|| backlot_model::state::actor_task(&caller.role).map(str::to_string))
                    .ok_or_else(|| Fail::usage("--evidence requires --task (or an actor role)"))?;
                crate::evidence::check_ready_for_evidence(
                    dir,
                    &state,
                    &task_id,
                    &caller.role,
                    true,
                )?;
            }
            let (cmd_text, eff_cwd) = match machine {
                Some(m) => {
                    let dir_in = dir.to_path_buf();
                    let role_in = role.to_string();
                    let env_in = Env {
                        vars: env.vars.clone(),
                    };
                    let argv_in = argv.clone();
                    let cwd_in = cwd.clone();
                    let exec = stage.exec_bridge.clone();
                    tokio::task::spawn_blocking(move || {
                        let runner = crate::guard_git_env::machine_git_override(exec, m);
                        crate::guard_git_env::with_git_override(runner, || {
                            crate::hcard_outward::validate_ask_run_hub_machine(
                                &dir_in,
                                &state,
                                &role_in,
                                &env_in,
                                cwd_in.as_deref(),
                                &argv_in,
                            )
                        })
                    })
                    .await
                    .map_err(|e| Fail::refused(format!("ask --run check task: {e}")))??
                }
                None => commands::validate_ask_run(
                    dir,
                    &state,
                    &caller,
                    env,
                    cwd.as_deref().map(Path::new),
                    &argv,
                )?,
            };
            run_build(
                stage,
                env,
                dir,
                caller,
                Cmd::AskRun {
                    argv,
                    why,
                    cwd: Some(eff_cwd),
                    command: Some(cmd_text),
                    evidence,
                },
            )
        }
        RoleAction::AskRemote { hosts, why } => {
            caller.task = request_task(role, None, env);
            let state = crate::cli::load(dir)?;
            commands::validate_ask_remote(&state, &caller, &hosts)?;
            run_build(stage, env, dir, caller, Cmd::AskRemote { hosts, why })
        }
    }
}

/// Append one verb through the same builder the local CLI drives, then render
/// its confirmation. The range/cast gates run in `deliver`/`cast` above with
/// the studio's `RemoteGit`, so this is the plain append.
fn run_build(
    stage: &Stage,
    env: &Env,
    dir: &Path,
    caller: Caller,
    cmd: Cmd,
) -> Result<String, Fail> {
    let built = commands::build(&caller, cmd, env, &stage.base)?;
    let event = store::append(dir, built)?;
    Ok(crate::render::confirm(&event))
}

/// Run a git gate (a delivery's range or clean work area, a cast's
/// dependency merges) off the runtime thread. A machine studio's gate runs
/// git through the blocking `machine.exec` bridge, whose request is carried
/// by the stage client's pump on this runtime. Run inline on the server's
/// `current_thread` runtime, the call could not leave until the client's
/// 120 s timeout, came back as a failed probe (`task 't3' has no work area
/// at …` for a work area that existed), and held every other role request
/// meanwhile (the `machine.exec` rule, as in `deliver.rs`'s mirror).
async fn git_gate<T: Send + 'static>(
    stage: &Stage,
    state: &backlot_model::state::StudioState,
    gate: impl FnOnce(
        &dyn crate::driver::MachineDriver,
        &backlot_model::state::StudioState,
    ) -> Result<T, Fail>
    + Send
    + 'static,
) -> Result<T, Fail> {
    let client = stage.client.clone();
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let driver = crate::remote_git::driver_for(
            state.studio.as_ref(),
            crate::driver::shared_git(),
            Some(&client),
        );
        gate(&*driver, &state)
    })
    .await
    .map_err(|e| Fail::refused(format!("the git gate stopped: {e}")))?
}

#[allow(clippy::too_many_arguments)]
async fn deliver(
    stage: &Stage,
    env: &Env,
    dir: &Path,
    studio: &str,
    caller: Caller,
    commits: Option<String>,
    report: PathBuf,
    checks: Vec<Check>,
    usage: Option<Usage>,
) -> Result<String, Fail> {
    let task = caller.task.clone().unwrap_or_default();
    // The role may deliver — the same gate the local CLI checks first.
    let state = crate::cli::load(dir)?;
    backlot_model::roles::may_deliver(&state, &caller.role, &task)
        .map_err(|e| Fail::refused(e.to_string()))?;
    let t = state
        .tasks
        .get(&task)
        .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
    if t.cast.is_none() {
        return Err(Fail::refused(format!("task '{task}' has no cast")));
    }
    // The gate runs on the hub with the studio's `RemoteGit` (B4 slice 5):
    // a machine studio's range is resolved on the machine, replacing the
    // local CLI's `cli::gate_driver` fallback for a role that now goes
    // through the queue — off the runtime thread ([`git_gate`]).
    let wroot = crate::remote_git::work_base(state.studio.as_ref(), dir)
        .unwrap_or_else(|| dir.to_path_buf());
    let gate_studio = studio.to_string();
    let gate_task = task.clone();
    let resolved = if t.audit_for.is_some() {
        return Err(Fail::refused(format!(
            "task '{task}' is a supervision audit task: use 'backlot verdict --verdict pass|changes-requested --report ...' instead"
        )));
    } else if t.is_readonly_or_audit() {
        if commits.is_some() {
            return Err(Fail::refused(format!(
                "task '{task}' is readonly: omit --commits and pass --report only"
            )));
        }
        git_gate(stage, &state, move |driver, state| {
            crate::range::check_readonly_clean_with(driver, &wroot, &gate_studio, &gate_task, state)
        })
        .await?;
        Some(String::new())
    } else {
        let spec = commits.clone().ok_or_else(|| {
            Fail::usage(format!(
                "missing --commits\n\n{}",
                crate::args_usage::U_DELIVER
            ))
        })?;
        Some(
            git_gate(stage, &state, move |driver, state| {
                crate::range::check_range_with(
                    driver,
                    &wroot,
                    &gate_studio,
                    &gate_task,
                    state,
                    &spec,
                )
            })
            .await?,
        )
    };
    let built = commands::build(
        &caller,
        Cmd::Deliver {
            commits: resolved,
            report,
            checks,
            usage,
            evidence: Vec::new(),
        },
        env,
        &stage.base,
    )?;
    let event = store::append(dir, built)?;
    Ok(crate::render::confirm(&event))
}

#[allow(clippy::too_many_arguments)]
async fn cast(
    stage: &Stage,
    env: &Env,
    dir: &Path,
    caller: Caller,
    actor: String,
    reason: String,
    priority: Option<Priority>,
    readonly: bool,
) -> Result<String, Fail> {
    // The cast's dependency merge gate runs on the hub with `RemoteGit`, the
    // same as the local CLI (B4 slice 5 drops `cli::gate_driver` here).
    if backlot_model::state::actor_task(&caller.role).is_none() && caller.role != "writer" {
        let task = caller.task.clone().unwrap_or_default();
        let state = crate::cli::load(dir)?;
        let wroot = crate::remote_git::work_base(state.studio.as_ref(), dir)
            .unwrap_or_else(|| dir.to_path_buf());
        let studio = caller.studio.clone();
        git_gate(stage, &state, move |driver, state| {
            crate::range::check_dependencies_with(driver, &wroot, &studio, state, &task)
        })
        .await?;
    }
    run_build(
        stage,
        env,
        dir,
        caller,
        Cmd::Cast {
            actor,
            reason,
            priority,
            readonly,
        },
    )
}

fn common_for(caller: &Caller) -> Common {
    Common {
        studio: Some(caller.studio.clone()),
        role: Some(caller.role.clone()),
        task: None,
        session: None,
        remote: None,
        server: None,
        via: None,
    }
}
